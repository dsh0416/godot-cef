import { spawn, spawnSync } from "node:child_process";
import { cp, mkdir, open, readFile, writeFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";

// These fixtures start with an installed addon. Preload both extensions before
// renderer startup, just as the Rust integration runner does. Store installation
// and cold discovery have their own suite.
export async function stageProject({ addon, fixture, output }: {
  addon: string; fixture: string; output: string;
}): Promise<string> {
  const project = resolve(output, "project");
  const copy = { recursive: true, verbatimSymlinks: true };
  await cp(fixture, project, copy);
  await cp(addon, join(project, "addons/godot_cef"), copy);
  await mkdir(join(project, ".godot"), { recursive: true });
  await writeFile(join(project, ".godot/extension_list.cfg"),
    "res://addons/godot_cef/godot_cef_bootstrap.gdextension\n" +
    "res://addons/godot_cef/godot_cef.gdextension\n");
  return project;
}

export async function runGodot({ godot, project, log, args = [], env = {}, timeoutMs = 90_000, marker, exported = false }: {
  godot: string; project: string; log: string;
  args?: string[]; env?: Record<string, string>; timeoutMs?: number; marker?: string; exported?: boolean;
}): Promise<string> {
  await mkdir(dirname(log), { recursive: true });
  const childEnv = { ...process.env, ...env };
  delete childEnv.CEF_PATH;
  delete childEnv.CEF_PATH_ARM64;
  delete childEnv.CEF_PATH_X64;
  // CEF helpers can outlive their parent and inherit both output streams.
  // Redirect to a file so the completion signal tracks Godot's own exit.
  const file = await open(log, "w");
  let timedOut = false;
  let timer: NodeJS.Timeout | undefined;
  try {
    // Official release templates reject --path and locate the PCK beside the executable.
    const projectArgs = exported ? [] : ["--path", project];
    const child = spawn(resolve(godot), ["--headless", ...projectArgs, ...args], {
      cwd: project, env: childEnv, windowsHide: true, detached: process.platform !== "win32",
      stdio: ["ignore", file.fd, file.fd],
    });
    timer = setTimeout(() => {
      timedOut = true;
      if (!child.pid) return;
      if (process.platform === "win32") {
        // Include the console launcher's GUI child.
        const result = spawnSync("taskkill", ["/PID", String(child.pid), "/T", "/F"], { windowsHide: true, timeout: 5000 });
        if (result.status !== 0) child.kill("SIGKILL");
      } else {
        try { process.kill(-child.pid, "SIGKILL"); } catch { child.kill("SIGKILL"); }
      }
    }, timeoutMs);
    const status = await new Promise<number | null>((done, reject) => {
      child.once("error", reject);
      child.once("close", done);
    });
    if (timedOut) throw new Error(`Godot exceeded ${timeoutMs}ms. See ${log}`);
    if (status !== 0) throw new Error(`Godot exited with ${status}. See ${log}`);
  } finally {
    clearTimeout(timer);
    await file.close();
  }
  const text = await readFile(log, "utf8");
  if (/^(?:SCRIPT ERROR:|ERROR:)|panicked at|entry point .* not found|WARNING:.*RIDs?\b.*leaked/mi.test(text)) {
    throw new Error(`Godot reported an engine error. See ${log}`);
  }
  if (marker && !text.includes(marker)) throw new Error(`Missing ${marker}. See ${log}`);
  return text;
}
