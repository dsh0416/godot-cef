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
