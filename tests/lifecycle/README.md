# Headless browser and profile lifetimes

Run against a complete, assembled addon using Node 26 and Godot 4.6. This fixture
uses a GDScript scene, a loopback HTTP server and software OSR. It needs no npm
dependencies, GPU, or separate test GDExtension.

```sh
xvfb-run -a mise exec -- node tests/lifecycle/run.ts \
  --addon addons/godot_cef --godot "$(mise which godot)" --output target/lifecycle-tests
```

Linux needs Xvfb for CEF. On macOS and Windows, omit `xvfb-run -a` and pass the
native Godot executable, using `*_console.exe` on Windows.

The runner stages one project and a fresh profile in a unique output directory.
It records the visited pages, JavaScript checkpoints and selected profiles in
`summary.json`, with a separate Godot log for each process.

- [#106](https://github.com/dsh0416/godot-cef/issues/106) starts two controls at
  zero size. One is freed before layout and must never navigate. The other
  receives a 320 × 180 layout and loads once at that viewport size.
- One process keeps a `CefTexture` and a `CefTexture2D` alive together. Both see
  the same localStorage value. The resource responds to JavaScript after the
  node is freed. Dropping its last reference allows a new node to load in the
  same profile without a second CEF initialization.
- [#230](https://github.com/dsh0416/godot-cef/issues/230) starts another Godot
  process against that same profile. It must load in an isolated sibling
  profile, then release that slot to a replacement process. The original browser
  must still respond with its own data after both peers exit. A final launch
  must reclaim the base profile. Cross-process checks allow buffered storage
  writes to be lost at exit.
