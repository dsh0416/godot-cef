/** Exercise deferred creation, last-browser recreation and per-process profiles. */
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { mkdir, mkdtemp, readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { runGodot, stageProject } from "../support/godot.ts";

const { values } = parseArgs({ options: {
  godot: { type: "string" },
  addon: { type: "string", default: "addons/godot_cef" },
  output: { type: "string", default: "target/lifecycle-tests" },
} });
if (!values.godot) throw new Error("Pass --godot <Godot executable>; use *_console.exe on Windows");
const godot = resolve(values.godot);
await mkdir(resolve(values.output), { recursive: true });
const output = await mkdtemp(join(resolve(values.output), "run-"));
console.log(`Lifecycle evidence: ${output}`);
const project = await stageProject({ addon: values.addon, fixture: join(import.meta.dirname, "fixture"), output });
const page = await readFile(join(import.meta.dirname, "page.html"));
const visits: string[] = [];
const probes: Record<string, string>[] = [];
const expected = [
  "first-ready", "second-ready", "first-both", "second-survived", "rebuilt-ready",
  "peer-ready", "peer-alive", "replacement-ready", "replacement-alive", "rebuilt-survived",
  "restart-ready", "restart-alive",
];
const server = createServer((req, res) => {
  const { pathname, searchParams } = new URL(req.url ?? "/", "http://127.0.0.1");
  if (pathname === "/probe") {
    const probe = Object.fromEntries(searchParams);
    probes.push(probe);
    // Only acknowledge known milestones in this unique run directory.
    if (expected.includes(probe.event)) writeFileSync(join(output, probe.event), "");
    res.writeHead(204).end();
  } else if (pathname === "/favicon.ico") {
    res.writeHead(204).end();
  } else {
    visits.push(pathname);
    res.writeHead(200, { "Content-Type": "text/html", "Cache-Control": "no-store" }).end(page);
  }
});
await new Promise<void>((done, reject) => {
  server.once("error", reject);
  server.listen(0, "127.0.0.1", done);
});
const address = server.address();
assert(address && typeof address !== "string");
const origin = `http://127.0.0.1:${address.port}`;
const profiles: Record<string, string> = {};

async function run(role: string) {
  const text = await runGodot({
    godot, project, log: join(output, `${role}.log`), marker: `GDCEF_LIFECYCLE_OK ${role}`,
    timeoutMs: role === "owner" ? 180_000 : 90_000,
    env: { GDCEF_LIFECYCLE_ROLE: role, GDCEF_LIFECYCLE_OUTPUT: output, GDCEF_LIFECYCLE_ORIGIN: origin },
  });
  const profile = join(output, "profile").replaceAll("\\", "/");
  const primary = role === "owner" || role === "restart";
  const lines = text.replaceAll("\\", "/").split(/\r?\n/).filter(line =>
    line.includes("[CefInit]") && line.includes(profile));
  assert.equal(lines.length, 1, `${role} must initialize CEF exactly once`);
  const selected = primary ? profile : `${profile}-instance-1`;
  if (primary) assert(lines[0].endsWith(`CEF profile: ${selected}`), lines[0]);
  else assert(lines[0].includes(`${selected}.`), lines[0]);
  profiles[role] = selected;
}

async function runPeers() {
  try {
    // Each peer waits for the owner's browser to be live. The second peer must
    // reclaim the first sibling slot while the owner still holds the base.
    await run("peer");
    await run("replacement");
  } finally {
    await writeFile(join(output, "peers-exited"), "");
  }
}

let passed = false;
try {
  const results = await Promise.allSettled([run("owner"), runPeers()]);
  for (const result of results) if (result.status === "rejected") throw result.reason;
  await run("restart");
  assert.deepEqual(visits, ["/first", "/second", "/rebuilt", "/peer", "/replacement", "/restart"]);
  assert.deepEqual(probes.map(p => p.event), expected);
  for (const p of probes) {
    assert.deepEqual([p.width, p.height], ["320", "180"], p.event);
    if (p.event === "first-ready" || p.event === "peer-ready") assert.equal(p.before, "empty", p.event);
    if (/^(first|second|rebuilt)-/.test(p.event)) assert.equal(p.after, "first", p.event);
    if (p.event.startsWith("peer-")) assert.equal(p.after, "peer", p.event);
    // Disk writes may still be buffered at shutdown. Require isolation without
    // depending on localStorage persistence across different OS processes.
    if (p.event.startsWith("replacement-")) assert.notEqual(p.after, "first", p.event);
    if (p.event.startsWith("restart-")) assert.notEqual(p.after, "peer", p.event);
  }
  passed = true;
  console.log("Lifecycle tests passed");
} finally {
  server.close();
  await writeFile(join(output, "summary.json"), JSON.stringify({ passed, profiles, visits, probes }, null, 2));
}
