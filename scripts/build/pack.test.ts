import assert from "node:assert/strict";
import { chmod, copyFile, mkdtemp, mkdir, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { gunzipSync } from "node:zlib";
import { helperArchive, locateArchive } from "./archive.ts";
import { root } from "./common.ts";
import { installManifest, platformDirectory, writeReceipt, type InstalledPlatform } from "./install-manifest.ts";
import { pack, validate } from "./pack.ts";
import { platforms } from "./platforms.ts";

const inspectorScenes = ["cef_ipc_inspector_ui.tscn", "cef_ipc_inspector_ui_content.tscn", "ipc_message_item.tscn"];
const assets = ["icons/webview.png", ...inspectorScenes.map(name => `inspector/${name}`)];

async function fixture(targets = ["x86_64-pc-windows-msvc", "aarch64-unknown-linux-gnu"]) {
  const directory = await mkdtemp(join(tmpdir(), "gdcef-pack-"));
  const artifacts = join(directory, "artifacts");
  const addon = join(directory, "source-addon");
  await mkdir(join(addon, "icons"), { recursive: true });
  await mkdir(join(addon, "inspector"));
  for (const path of assets) await copyFile(join(root, "addons/godot_cef", path), join(addon, path));
  await writeFile(join(addon, "icons/webview.png.import"), "local editor import metadata");
  await writeFile(join(addon, "icons/unused.svg"), "other icon");
  await writeFile(join(addon, "inspector/unused.tscn"), "other scene");
  const manifest = await installManifest();
  for (const target of targets) {
    const platform = platforms.find(item => item.target === target)!;
    const source = join(artifacts, `gdcef-${target}`);
    await mkdir(source, { recursive: true });
    const payload = join(directory, target, "payload");
    const helper = target.includes("apple") ? "Godot CEF.framework/Helpers/Godot CEF.app/Contents/MacOS/Godot CEF" : target.includes("windows") ? "gdcef_helper.exe" : "gdcef_helper";
    await mkdir(payload, { recursive: true });
    await mkdir(dirname(join(payload, helper)), { recursive: true });
    await writeFile(join(payload, helper), "compiled helper");
    const archivePath = join(directory, target, "helper.tar.gz");
    await helperArchive(payload, archivePath);
    const archive = await readFile(archivePath);
    const binary = Buffer.concat([Buffer.from("native-library"), archive, Buffer.from("signature")]);
    const versioned = platformDirectory(manifest, target);
    const record: InstalledPlatform = {
      target, directory: versioned, library: `${versioned}/${platform.library}`, bootstrap: `${versioned}/${platform.bootstrap}`,
      helper: locateArchive(binary, archive), files: [platform.library, helper, ...platform.files], dirs: [...platform.dirs],
    };
    for (const name of record.files) {
      await mkdir(dirname(join(source, name)), { recursive: true });
      await writeFile(join(source, name), "runtime content");
      if (name === "gdcef_helper" || name === "chrome-sandbox" || name.includes("/Contents/MacOS/")) await chmod(join(source, name), 0o755);
    }
    for (const name of record.dirs) await mkdir(join(source, name), { recursive: true });
    await writeFile(join(source, platform.library), binary);
    await writeFile(join(source, platform.bootstrap), "CEF-free bootstrap");
    await writeReceipt(source, manifest, record);
    await writeFile(join(source, "runtime-platform.json"), JSON.stringify({ ...manifest, platforms: [record] }));
    manifest.platforms.push(record);
  }
  return { directory, artifacts, addon, manifest };
}

test("helper archive is deterministic, executable, and discoverable in universal binaries", async t => {
  const directory = await mkdtemp(join(tmpdir(), "gdcef-tar-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const payload = join(directory, "payload");
  await mkdir(payload);
  await writeFile(join(payload, "gdcef_helper"), "helper bytes");
  const first = join(directory, "first.gz");
  const second = join(directory, "second.gz");
  assert.deepEqual(await helperArchive(payload, first), ["gdcef_helper"]);
  await helperArchive(payload, second);
  const archive = await readFile(first);
  assert.deepEqual(archive, await readFile(second));
  const tar = gunzipSync(archive);
  assert.equal(tar.subarray(0, 100).toString().replaceAll("\0", ""), "gdcef_helper");
  assert.equal(parseInt(tar.subarray(100, 108).toString(), 8), 0o755);
  assert.equal(tar.subarray(512, 524).toString(), "helper bytes");
  assert.equal(locateArchive(Buffer.concat([Buffer.alloc(21), archive, archive]), archive).offset, 21);
  assert.throws(() => locateArchive(Buffer.from("unembedded"), archive), /no matching embedded/);
});

test("Store ships both native libraries and embedded helpers, while Full remains offline", async t => {
  const item = await fixture();
  t.after(() => rm(item.directory, { recursive: true, force: true }));
  for (const variant of ["store", "full"] as const) {
    const output = join(item.directory, variant);
    await pack(item.artifacts, output, item.addon, variant, { allowPartial: true });
    await validate(output);
    assert.deepEqual(await readdir(join(output, "icons")), ["webview.png"]);
    assert.deepEqual((await readdir(join(output, "inspector"))).sort(), inspectorScenes);
    for (const path of assets) assert.deepEqual(await readFile(join(output, path)), await readFile(join(item.addon, path)));
    const names = await readdir(output);
    assert.equal(names.includes("godot_cef.gdextension"), variant === "full");
    for (const record of item.manifest.platforms) {
      const files = await readdir(join(output, record.directory));
      assert.equal(files.includes("gdcef_helper.exe") || files.includes("gdcef_helper"), variant === "full");
      assert.equal(files.includes("libcef.dll") || files.includes("libcef.so"), variant === "full");
      assert.equal(files.some(file => file.includes("bootstrap") && !file.endsWith(".exe")), true);
    }
    const metadata = JSON.parse(await readFile(join(output, "runtime-install.json"), "utf8"));
    assert.equal(metadata.platforms.some((record: InstalledPlatform) => record.target === "aarch64-unknown-linux-gnu"), true);
  }
});

test("both published variants require the icon and all IPC inspector scenes", async t => {
  const item = await fixture(platforms.map(platform => platform.target));
  t.after(() => rm(item.directory, { recursive: true, force: true }));
  for (const variant of ["store", "full"] as const) {
    const output = join(item.directory, variant);
    await pack(item.artifacts, output, item.addon, variant);
    await validate(output, variant);
    for (const path of assets) {
      const file = join(output, path);
      await rm(file);
      await assert.rejects(validate(output, variant), { code: "ENOENT", path: file });
      await copyFile(join(item.addon, path), file);
    }
    await writeFile(join(output, "icons/webview.png"), "");
    await assert.rejects(validate(output, variant), /non-empty addon asset.*webview\.png/);
  }
});

test("missing inspector source fails before replacing an existing package", async t => {
  const item = await fixture();
  t.after(() => rm(item.directory, { recursive: true, force: true }));
  const output = join(item.directory, "store");
  await mkdir(output);
  await writeFile(join(output, "keep.txt"), "existing output");
  const path = join(item.addon, "inspector/ipc_message_item.tscn");
  await rm(path);
  await assert.rejects(pack(item.artifacts, output, item.addon, "store", { allowPartial: true }), { code: "ENOENT", path });
  assert.equal(await readFile(join(output, "keep.txt"), "utf8"), "existing output");
});

test("Store validation rejects leaked standalone files and corrupt embedded helpers", async t => {
  const item = await fixture(["x86_64-pc-windows-msvc"]);
  t.after(() => rm(item.directory, { recursive: true, force: true }));
  const output = join(item.directory, "store");
  await pack(item.artifacts, output, item.addon, "store", { allowPartial: true });
  for (const path of ["unexpected.exe", "icons/unused.svg", "inspector/unused.tscn", "icons/webview.png.import"]) {
    const leaked = join(output, path);
    await writeFile(leaked, "unexpected");
    await assert.rejects(validate(output), /Unexpected Store file/);
    await rm(leaked);
  }
  const record = item.manifest.platforms[0];
  const libraryPath = join(output, record.library);
  const binary = await readFile(libraryPath);
  binary[record.helper.offset] ^= 1;
  await writeFile(libraryPath, binary);
  await assert.rejects(validate(output), /Embedded helper archive does not match/);
});

test("macOS Store preserves the core framework shell without nested executable apps or CEF", async t => {
  const item = await fixture(["universal-apple-darwin"]);
  t.after(() => rm(item.directory, { recursive: true, force: true }));
  const output = join(item.directory, "store");
  await pack(item.artifacts, output, item.addon, "store", { allowPartial: true });
  await validate(output);
  const record = item.manifest.platforms[0];
  assert.deepEqual((await readdir(join(output, record.directory))).sort(), ["Godot CEF.framework", "libgdcef_bootstrap.dylib"]);
  assert.deepEqual((await readdir(join(output, record.directory, "Godot CEF.framework"))).sort(), ["Resources", "libgdcef.dylib"]);
  const descriptor = await readFile(join(output, "godot_cef.gdextension.in"), "utf8");
  assert.match(descriptor, /macos = "bin\/universal-apple-darwin\/[^\n]+\/Godot CEF\.framework"/);
});

test("artifact version/path failures preserve an existing output", async t => {
  const item = await fixture(["x86_64-pc-windows-msvc"]);
  t.after(() => rm(item.directory, { recursive: true, force: true }));
  const output = join(item.directory, "store");
  await mkdir(output);
  await writeFile(join(output, "keep.txt"), "existing output");
  const metadataPath = join(item.artifacts, "gdcef-x86_64-pc-windows-msvc/runtime-platform.json");
  const metadata = JSON.parse(await readFile(metadataPath, "utf8"));
  metadata.cef_version = "0.0.0";
  await writeFile(metadataPath, JSON.stringify(metadata));
  await assert.rejects(pack(item.artifacts, output, item.addon, "store", { allowPartial: true }), /Artifact version mismatch/);
  metadata.cef_version = item.manifest.cef_version;
  metadata.platforms[0].files.push("../../escape.exe");
  await writeFile(metadataPath, JSON.stringify(metadata));
  await assert.rejects(pack(item.artifacts, output, item.addon, "store", { allowPartial: true }), /Unsafe runtime path/);
  assert.equal(await readFile(join(output, "keep.txt"), "utf8"), "existing output");
});

test("offline packaging rejects a helper whose executable mode was lost", { skip: process.platform === "win32" }, async t => {
  const item = await fixture(["x86_64-unknown-linux-gnu"]);
  t.after(() => rm(item.directory, { recursive: true, force: true }));
  await chmod(join(item.artifacts, "gdcef-x86_64-unknown-linux-gnu/gdcef_helper"), 0o644);
  await assert.rejects(pack(item.artifacts, join(item.directory, "full"), item.addon, "full", { allowPartial: true }), /lost its execute permission/);
});

test("platform manifests must declare required runtime files and directories even for Store", async t => {
  const target = "x86_64-pc-windows-msvc";
  const item = await fixture([target]);
  t.after(() => rm(item.directory, { recursive: true, force: true }));
  const output = join(item.directory, "store");
  const artifact = join(item.artifacts, `gdcef-${target}`, "runtime-platform.json");
  await pack(item.artifacts, output, item.addon, "store", { allowPartial: true });
  for (const [field, name] of [["files", "libcef.dll"], ["dirs", "locales"]] as const) {
    const metadata = structuredClone(item.manifest);
    const record = metadata.platforms[0];
    record[field] = record[field].filter(path => path !== name);
    await writeFile(artifact, JSON.stringify(metadata));
    await assert.rejects(pack(item.artifacts, output, item.addon, "full", { allowPartial: true }), /Missing required .* in .* manifest/);
    await writeFile(join(output, "runtime-install.json"), JSON.stringify(metadata));
    await assert.rejects(validate(output), /Missing required .* in .* manifest/);
  }
});

test("published Store manifest includes every download target regardless of the packaging host", async t => {
  const item = await fixture(platforms.map(platform => platform.target));
  t.after(() => rm(item.directory, { recursive: true, force: true }));
  const output = join(item.directory, "store");
  await pack(item.artifacts, output, item.addon, "store");
  await validate(output, "store");
  const metadata = JSON.parse(await readFile(join(output, "runtime-install.json"), "utf8"));
  assert.deepEqual(metadata.platforms.map((record: InstalledPlatform) => record.target), platforms.map(platform => platform.target));
  for (const filename of ["godot_cef_bootstrap.gdextension", "godot_cef.gdextension.in"]) {
    const descriptor = await readFile(join(output, filename), "utf8");
    for (const platform of platforms) assert(descriptor.includes(`${platform.feature} = `), `${filename} must include ${platform.target}`);
  }
});

test("incomplete publish inputs fail before replacing output; partial bundles require an explicit opt-in", async t => {
  const item = await fixture(["x86_64-pc-windows-msvc"]);
  t.after(() => rm(item.directory, { recursive: true, force: true }));
  for (const variant of ["store", "full"] as const) {
    const output = join(item.directory, variant);
    await mkdir(output);
    await writeFile(join(output, "keep.txt"), "previous package");
    await assert.rejects(pack(item.artifacts, output, item.addon, variant), /require all five platforms.*universal-apple-darwin.*aarch64-pc-windows-msvc/);
    assert.equal(await readFile(join(output, "keep.txt"), "utf8"), "previous package");
    await pack(item.artifacts, output, item.addon, variant, { allowPartial: true });
    await validate(output);
    await assert.rejects(validate(output, variant), /Missing or duplicate platform artifacts/);
  }
});
