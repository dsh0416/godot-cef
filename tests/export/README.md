# Linux release export regression

Run on Linux x86_64 with Godot 4.6, its matching release template, Node 26,
Xvfb and the usual CEF libraries. Pass the addon directories from both
validated release ZIPs and the matching extracted Linux CEF runtime, including
its `archive.json`.

```sh
xvfb-run -a mise exec -- node tests/export/run.ts \
  --full staging/full/dist/addons/godot_cef \
  --store staging/store/dist/addons/godot_cef \
  --cef-source "$CEF_PATH" --godot "$(mise which godot)" \
  --template /path/to/linux_release.x86_64 --output target/export-tests
```

The runner copies each distribution into a temporary project. Store goes
through native offline installation and a fresh editor process. Both variants
run the explicit runtime preflight and Godot's Linux release exporter.

The runner relocates each build and removes its temporary editor project.
Before launch it checks the executable, PCK, both extensions, helper and CEF
assets including ICU and locales. The exported game uses software OSR to load
a page from the PCK, formats a number with JavaScript's German locale and
returns the result through IPC. Setup metadata must stay out of the PCK.

Each run writes `summary.json` and per-step logs under a unique directory
inside the output path. The games remain there for diagnosis.
