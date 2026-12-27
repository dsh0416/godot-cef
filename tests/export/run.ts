/** Exercise the native exporter and launch a relocated game from both final distributions. */
import assert from "node:assert/strict";
import { constants, existsSync } from "node:fs";
import { access, cp, lstat, mkdir, mkdtemp, readFile, rename, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { linuxAssets } from "../../scripts/build/platforms.ts";
import { runGodot, stageProject } from "../support/godot.ts";

const { values } = parseArgs({ options: {
  full: { type: "string" }, store: { type: "string" }, "cef-source": { type: "string" },
  godot: { type: "string" }, template: { type: "string" },
  output: { type: "string", default: "target/export-tests" },
} });
if (!values.full || !values.store || !values["cef-source"] || !values.godot || !values.template) {
  throw new Error("Required: --full <addon> --store <addon> --cef-source <CEF directory> --godot <editor> --template <linux_release.x86_64>");
}
assert(process.platform === "linux" && process.arch === "x64", "The exported game requires Linux x86_64");
const fixture = join(import.meta.dirname, "fixture");
const godot = resolve(values.godot);
const template = resolve(values.template);
const source = resolve(values["cef-source"]);
await access(template, constants.R_OK);
await mkdir(resolve(values.output), { recursive: true });
const output = await mkdtemp(join(resolve(values.output), "run-"));
console.log(`Linux export evidence: ${output}`);
const passed: string[] = [];
const files = [
  "game.x86_64", "game.pck", "libgdcef.so", "libgdcef_bootstrap.so", "gdcef_helper",
  ...linuxAssets, "locales/en-US.pak",
];

async function testExport(variant: "full" | "store", addon: string) {
  const work = join(output, variant);
  const project = join(work, "project");
  const stagedAddon = join(project, "addons/godot_cef");
  const log = (step: string) => join(output, `${variant}-${step}.log`);
  const invoke = async (step: string, args: string[], marker?: string) => {
    await runGodot({ godot, project, log: log(step), args, marker, timeoutMs: 180_000 });
    passed.push(`${variant}-${step}`);
  };

  if (variant === "full") {
    await stageProject({ addon, fixture, output: work });
  } else {
    // Cold Store projects must discover only the bootstrap. The installer
    // publishes the browser extension on editor exit.
    await cp(fixture, project, { recursive: true });
    await cp(addon, stagedAddon, { recursive: true, verbatimSymlinks: true });
  }
  const descriptor = join(stagedAddon, "godot_cef.gdextension");
  assert.equal(existsSync(descriptor), variant === "full", `${variant}: unexpected initial browser activation`);
  const preset = join(project, "export_presets.cfg");
  const config = await readFile(preset, "utf8");
  await writeFile(preset, config.replace('"@TEMPLATE@"', () => JSON.stringify(template)));
  if (variant === "store") {
    await invoke("discover", ["--editor", "--quit-after", "20"]);
    await invoke("install", [
      "--editor", "--", "--godot-cef-install=host", `--godot-cef-source=${source}`,
    ], "GODOT_CEF_INSTALL_OK");
    assert(existsSync(descriptor), "Store installation did not activate the browser on shutdown");
  }

  await invoke("import", ["--editor", "--import", "--quit"]);
  await invoke("preflight", ["--editor", "--", "--godot-cef-check=x86_64-unknown-linux-gnu"], "GODOT_CEF_CHECK_OK");
  const build = join(work, "build");
  await mkdir(build);
  await invoke("export", ["--export-release", "Linux", join(build, "game.x86_64")]);

  // Make absolute references into the editor project and original export fail.
  // Check the helper before startup, since the core can restore a missing one.
  const game = join(output, `${variant} relocated`);
  await rename(build, game);
  await rm(project, { recursive: true });
  assert((await lstat(join(game, "locales"))).isDirectory(), "locales must be an exported directory");
  for (const file of files) {
    const metadata = await lstat(join(game, file));
    assert(metadata.isFile() && metadata.size > 0, `${variant}: invalid exported ${file}`);
  }
  const executable = join(game, "game.x86_64");
  await access(executable, constants.X_OK);
  passed.push(`${variant}-files`);
  await runGodot({
    godot: executable, project: game, exported: true, log: log("game"), marker: "GDCEF_EXPORT_OK release",
    env: { LD_LIBRARY_PATH: "", LD_PRELOAD: "", GDCEF_EXPORT_PROFILE: join(work, "profile") },
  });
  passed.push(`${variant}-game`);
}

let success = false;
try {
  await testExport("full", resolve(values.full));
  await testExport("store", resolve(values.store));
  success = true;
  console.log("Full and Store Linux release games passed");
} finally {
  await writeFile(join(output, "summary.json"), JSON.stringify({ success, passed, files }, null, 2));
}
