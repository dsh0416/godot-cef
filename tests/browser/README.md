# Headless browser contracts

Run against a complete, installed native addon with Godot 4.6. Use the console
executable on Windows. On Linux, supply a display for Chromium with Xvfb.

```sh
xvfb-run -a mise exec -- node tests/browser/run.ts --godot "$(mise which godot)"
```

Pass `--addon <directory>` to use a separate native build. Each invocation
stages a disposable project under `--output` (default `target/browser-tests`),
runs each adapter in its own process and retains profiles and engine logs.
Godot runs headless and the only HTTP server is bound to an ephemeral loopback
port. A timeout, engine error, abnormal exit or missing success marker fails
the test.

Both browser classes navigate two local pages, traverse history, reload with
and without cache, change zoom, cancel a stalled response and navigate again.
The page reports its own path through a handled JS dialog. CefTexture also
checks case-sensitive search count and selection movement, CookieManager
callbacks including HttpOnly filtering and empty results, and real binary
attachments. Rejecting and accepting a download both invalidate its decision
ID. Only the accepted download should complete, with the original bytes.

The bridge cases register two IPC listeners, add a duplicate, remove one during
dispatch and repeat after reload. They also check a live notification setting,
invalid queries and JavaScript denial. Chromium can suppress a prompt before
CEF receives it, so the Rust tests exercise callback decisions separately.
A local page uses XMLHttpRequest from its own origin to read a ten-byte file
through each of `res://` and `user://`, checking 200, 206 and 416 with exact
bodies. The runner creates and removes a unique user-data subdirectory.

A second process per adapter requests accelerated OSR with the dummy renderer.
The log must explicitly confirm software fallback. The audio page plays two
separate Web Audio bursts, with the second triggered by Godot after silence.
For each burst the player must accept at least 100 ms of fresh frames and the
isolated 3D audio bus must capture at least 50 ms of audible samples followed by
350 ms of silence. The resource is also bound to a 3D mesh before startup.
The audio project uses 44.1 kHz and allows autoplay for the local fixture.
