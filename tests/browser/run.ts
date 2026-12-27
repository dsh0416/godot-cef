/** Exercise the production GDScript API against isolated, local browser pages. */
import { createServer } from "node:http";
import { mkdir, mkdtemp, readFile, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { stageProject, runGodot } from "../support/godot.ts";

const { values } = parseArgs({ options: {
  addon: { type: "string", default: "addons/godot_cef" },
  godot: { type: "string" }, output: { type: "string", default: "target/browser-tests" },
} });
if (!values.godot) throw new Error("--godot <executable> is required");
const godot = resolve(values.godot);
await mkdir(values.output, { recursive: true });
const output = await mkdtemp(join(resolve(values.output), "run-"));
const fixture = join(import.meta.dirname, "fixture");
const project = await stageProject({ addon: resolve(values.addon), fixture, output });
const settings = await readFile(join(project, "project.godot"), "utf8");
const server = createServer((req, res) => {
  const path = req.url;
  if (path === "/a" || path === "/b") {
    res.writeHead(200, { "Content-Type": "text/html", "Cache-Control": "no-store" });
    res.end(`<!doctype html><title>${path}</title><p>Needle needle Needle</p>
      <script>onpageshow = () => alert(location.pathname)</script>`);
  } else if (path === "/stall") {
    // Keep the main resource open until stop_loading() cancels it.
    res.writeHead(200, { "Content-Type": "text/html" });
    res.write("<!doctype html><title>Loading</title>");
  } else if (path === "/accept" || path === "/decline") {
    res.writeHead(200, {
      "Content-Type": "application/octet-stream",
      "Content-Disposition": 'attachment; filename="fixture.bin"',
    });
    res.end(Buffer.from([0, 255, 32, 65, 0, 127]));
  } else {
    res.writeHead(404).end();
  }
});
await new Promise<void>((ready, reject) => server.once("error", reject).listen(0, "127.0.0.1", ready));
const address = server.address();
if (!address || typeof address === "string") throw new Error("Missing fixture address");
const origin = `http://127.0.0.1:${address.port}`;
console.log(`Browser test evidence: ${output}`);
try {
  for (const name of ["CefTexture", "CefTexture2D"]) {
    const profile = join(output, name).replaceAll("\\", "/");
    await writeFile(join(project, "project.godot"), settings + `storage/data_path=${JSON.stringify(profile)}\n`);
    await runGodot({
      godot, project, log: join(output, `${name}.log`), timeoutMs: 120_000, marker: "GDCEF_PASS",
      env: { GDCEF_ORIGIN: origin, GDCEF_CLASS: name, GDCEF_OUTPUT: output },
    });
    console.log(`${name} passed`);
  }
} finally {
  server.close();
  server.closeAllConnections();
}
