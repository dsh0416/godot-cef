# Godot headless integration tests

This suite loads the production addon and a separate Rust test GDExtension into
an official Godot 4.6 runtime. The test addon starts from the engine main loop
only when `GDCEF_ITEST=1`; the project contains an empty scene and no GDScript
test logic. Production classes are exercised through their registered Godot
API, without linking another copy of `gdcef` into the test addon.
The Rust `xtask` runner stages the project, serves the loopback browser fixtures,
supervises Godot processes, and writes the test reports. Browser-page JavaScript
is test input executed by CEF; the harness itself runs entirely in Rust.

Linux and Windows x64 run this suite after building the native release bundle.
Windows uses the default suite without clipboard writes.
An integration failure therefore fails the existing Build and Gate checks. The
job reuses that bundle, builds only `gdcef_itest`, and installs Godot through
mise using the version in `mise.toml` and generated checksums in `mise.lock`.
Xvfb supplies CEF's X11 environment; Godot runs with `--headless` and its dummy
renderer. CEF acceleration is disabled per browser and with `disable-gpu`.

## Run

Build the complete addon first, then build and run the test addon:

```sh
mise install godot
mise run bundle --release --target x86_64-unknown-linux-gnu
xvfb-run -a cargo xtask integration --release --target x86_64-unknown-linux-gnu \
  --godot "$(mise which godot)"
```

Linux requires the normal CEF runtime dependencies plus `xvfb` and `xauth`. The
bundle must include its helper and matching CEF runtime; an extension SO alone
is insufficient. Integration testing does not require Node or an npm install.

For a local Windows run, use the console executable from the mise installation:

```powershell
mise install godot
$godot = (Get-ChildItem (mise where godot) -Filter '*_console.exe').FullName
mise run bundle
cargo xtask integration --godot $godot
```

The GitHub backend avoids a Godot filename bug in mise 2026.10.0's Aqua
backend. Windows keeps the original executable names because the console
launcher needs its matching GUI executable. To change the engine version,
update `tools.godot.version` in `mise.toml`, run the following command, and
commit both files:

```sh
mise lock godot --platform 'linux-x64,linux-arm64,macos-x64,macos-arm64,windows-x64,windows-arm64'
```

`--addon <directory>` selects a complete production addon, `--output <directory>`
chooses the evidence directory, and `--case CefTexture2D:permission_navigation`
runs one case. `--target` must match the host because the built test addon is
loaded into that host's Godot process. CI currently executes Linux x64 only;
other platforms are not validated by this integration gate.

To reuse a test addon that has already been built:

```sh
cargo xtask integration --godot /absolute/path/to/godot \
  --test-addon target/x86_64-unknown-linux-gnu/release/libgdcef_itest.so
```

`--test-addon` skips building `gdcef_itest`. The runner stages exactly the supplied
test library and generates its host descriptor. It never discovers a test DLL/SO
from a production package. The test addon and fixtures are not included in
distributed addons.

## Cases and assertions

Shared browser cases run separately for `CefTexture` and `CefTexture2D`. Window
focus, native IME proxy and source drag cases run only for `CefTexture`.
`--allow-clipboard-writes` enables two additional clipboard cases.

| Case | Required behavior |
| --- | --- |
| `permission_grant_all` | A combined camera/microphone request has two unique ids. The first grant does not complete the group; the second resolves JavaScript with both synthetic tracks. |
| `permission_deny_one` | One denial rejects the entire group and both ids finish as denied; the sibling cannot subsequently be granted. |
| `permission_timeout` | With no decisions, the one-second permission deadline rejects JavaScript and finishes both ids as timed out. |
| `permission_navigation` | Navigation cancels pending decisions; stale ids cannot be granted or denied. |
| `permission_unhandled_then_listen` | An absent listener dismisses the first request. Adding a listener permits a fresh request in the same browser/origin without a cached permanent denial. |
| `js_ipc` | Preload runs before the page script. Eval returns an observable result. HTTP reports verify that Unicode text, binary bytes and structured data arrive intact in JavaScript on both browser types. `CefTexture` pauses signal processing while the page echoes all three payloads in one JS turn. After resuming, it must emit data, text and binary in that order exactly once. A trusted click with `popup_policy = 2` (SignalOnly) must emit one `popup_requested` with the target URL, disposition and user gesture on both browser types. |
| `lifecycle` | Each of three generations loads one page, resizes the DOM viewport, and executes JavaScript. After loading, each `CefTexture` calls `request_ready()`, leaves the tree, and rejoins it with the original single IME proxy. The same page must then handle resize and eval without reloading. Destruction invalidates the old Godot instance before the next browser is created. `CefTexture2D` also checks shutdown before deferred startup, retaining a shutdown resource across process frames without restarting its browser, and dropping a resource without explicit shutdown. |
| `dialog_js` | Real `alert`, accepted/rejected `confirm`, and `prompt` with Unicode, accepted empty text, and explicit cancellation return their exact JavaScript values. DTO fields, wrong-kind decisions, duplicate/stale decisions, and exactly-once completion are checked. |
| `dialog_file` | Browser mouse activation opens an actual HTML file input. Single and multiple selections populate `FileList`; page `FileReader` reads retained UTF-8 fixture files with a Unicode filename. Explicit cancellation and an empty selection both produce the DOM cancellation event. |
| `dialog_timeout` | Undecided JS and file dialogs finish as `timed_out` under the one-second test deadline, unblocking JavaScript/file input and rejecting stale decisions. |
| `dialog_unhandled` | Signal policy without request listeners cancels JS and file requests as `unhandled`. Connecting listeners afterward allows a new request with a fresh ID in the same browser. |
| `dialog_navigation` | Navigating with a pending JS dialog cancels its request; the new page loads, stale responses fail, and CEF reset notifications cannot complete the ID twice. |
| `dialog_policy` | Changing Signal to Cancel cancels a pending prompt. A subsequent confirm returns false without opening native UI or emitting a decision request; restoring Signal permits a new prompt. |
| `dialog_lifecycle` | Destroying a Node or explicitly shutting down a retained Resource with a pending prompt releases it. A recreated browser rejects previous IDs and successfully selects/reads a real file. A retained Resource must report `browser_closed`; callbacks cannot leak into the next generation. |
| `dialog_before_unload` | Browser mouse events provide trusted activation, then a link triggers `before_unload`. Rejecting the first decision keeps the document active; accepting a second decision completes navigation. |
| `dialog_reentrant` | A callback immediately invokes the same instance's public JS continuation method during request signal dispatch, and the Unicode response reaches JavaScript without a recursive binding failure. |
| `display_events` | Real page loading reports bounded progress and completion; replacing `rel=icon` delivers an updated favicon URL list. Browser mouse motion produces the exact Unicode tooltip and link URL, then clears both when leaving the link. A trusted mouse click enters DOM fullscreen and `exitFullscreen()` exits it, with matching CEF signals. |
| `browser_hidden` | An initially hidden browser loads and reports progress while its animation frames remain paused. Manual hide/show stops/resumes real CEF animation frames while timers and eval continue. `CefTexture` also checks the default automatic-visibility opt-out, opt-in Node hide/show, parent hide/show, removal from and reentry into the SceneTree without recreating the page, and explicit hiding while automatic control is disabled. |
| `keyboard_release` | Real DOM events pair every keydown with a matching keyup for letters, digits, Space, all navigation keys, F1, Shift and Enter, both on an ordinary target and an editable input. Every synthetic Godot release has zero Unicode, and the page checks trusted events from the public input paths. |
| `keyboard_editing` | Enter and keypad Enter with zero Unicode insert exactly one newline in a textarea. Platform select-all preserves trusted DOM key events and produces actual selection effects. Editor `keydown` handlers can override select-all and prevent paste. This case performs no clipboard writes. |
| `keyboard_clipboard` | Opt-in only: platform copy/paste shortcuts preserve trusted DOM key events and copy/paste known fixture text. An editor's `keydown` handler can prevent paste. Requires a disposable clipboard and `--allow-clipboard-writes`. |
| `inactive_pointer` | `CefTexture` in an unfocusable embedded Window receives trusted mouse motion, vertical/horizontal wheel scrolling and pan gestures. Hover survives multiple Godot process frames; clicks, touches and keys remain blocked and the Window remains unfocused. |
| `iframe_ime` | `CefTexture` inserts ordinary typed ASCII and committed CJK/supplementary Unicode exactly once in root, same-site, cross-site and sandboxed frames, including refocus and return to the root. Arrow and Backspace editing remain functional. Typing continues without refocusing after the root editor handles ArrowDown and Enter. Moving from an editable root into plain cross-site content releases the IME proxy. |
| `iframe_scroll` | Same-site and cross-site iframe scrollers retain native wheel scrolling after repeated hide/show. A cancelled wheel event must leave the scroller unchanged. |
| `drag_selection` | With no `drag_started` listener, two trusted browser drags leave no pending session on `CefTexture`. Two consecutive mouse selections in the same Godot frame must each select the expected text, and a subsequent click must reach the page. |
| `drag_session` | With a `drag_started` listener, `CefTexture` must cancel the first drag on mouse release and the second when regular processing stops while the button is held. A late first-session reply cannot finish the second drag. Both cancellations must produce trusted DOM `dragend` events with no drop, and the next click must work. |

Permission cases use per-instance SIGNAL policy over project DENY_ALL and check
pending, duplicate, stale-id, and exactly-once completion behavior. Only fake
camera/microphone devices are enabled; `use-fake-ui-for-media-stream` is not set
because it would bypass the callbacks under test. Returned tracks are stopped
immediately. The fixture binds to `127.0.0.1` on an ephemeral port, serves its own
pages, and isolates event history by a random run id. There is no external web
dependency during the tests.

Dialog cases verify the default Native policy before opting into Signal (1);
the policy-change case also exercises Cancel (2). Native desktop dialog UI is
not opened by the headless suite. The test addon sets
`godot_cef/dialogs/request_timeout_seconds` to one second before CEF startup.
Most request callbacks only enqueue DTOs, and replies run on a later main-loop
frame; `dialog_reentrant` deliberately exercises an immediate reply separately.
The dialog fixture is served from `xtask/src/integration/dialogs.html`. The runner
creates two real text files under the retained run's `dialog-files/` directory
and supplies their absolute paths to Godot. Files are never selected by page
JavaScript or an OS UI automation fallback. For `CefTexture`, input travels
through a test-owned embedded Window's viewport; this acquires logical focus
because the headless root Window cannot acquire OS focus. It creates no native
desktop window or render frames. `CefTexture2D` uses its public input-forwarding
API. The page waits for loading and two CEF animation frames before reporting
input readiness, with control geometry and device pixel ratio retained in the
report. This prevents native browser mouse events from racing the first layout.

The display fixture is served from `xtask/src/integration/display.html`. Its
favicon SVG is served by the same loopback fixture, and fullscreen and hover
use the same real public browser input paths as the dialog cases. Visibility
checks allow 500 ms for in-flight frames to drain, then sample a 1.5-second
interval: JavaScript timers must advance while `requestAnimationFrame` stays
unchanged. A subsequent animation-frame report proves that showing the
browser resumes rendering. These checks exercise CEF scheduling and DOM
visibility; they do not inspect Godot texture pixels or GPU publication.

The keyboard fixture is served from `xtask/src/integration/keyboard.html`.
It records actual browser events rather than dispatching JavaScript keyboard
events. This checks the Godot-to-CEF bridge with synthetic Godot input; physical
macOS key delivery and native IME composition still require a macOS runtime test.

The editing fixture is served from `xtask/src/integration/keyboard_editing.html`.
It checks resulting textarea contents and selection, allowing the browser's
normal default actions except when explicitly exercising an editor's shortcut
handler. Default runs exclude `keyboard_clipboard`, and explicitly selecting it
without `--allow-clipboard-writes` fails before building or launching Godot.
The test addon also requires `GDCEF_ITEST_ALLOW_CLIPBOARD_WRITES=1` for that case;
the runner sets this from the CLI flag, overriding inherited environment values.

The opt-in clipboard case **overwrites the clipboard and does not restore its
previous contents**. Browser clipboard events cannot snapshot every native
format, and a failed or timed-out browser cannot reliably restore them. Run it
only with an isolated/disposable clipboard. Both Linux CI runs opt in inside
their fresh Xvfb servers to cover the clipboard cases. For example:

```sh
xvfb-run -a cargo xtask integration --godot "$(mise which godot)" \
  --case CefTexture:keyboard_clipboard --allow-clipboard-writes
```

The default editing case prevents unexpected clipboard events without reading
their contents. Clipboard assertions report only known fixture values; unexpected
pasted text remains redacted.
The headless runner currently supports Linux and Windows, so macOS shortcut
behavior still requires a native runtime test.

The iframe fixtures use `127.0.0.1` and `localhost` on the loopback fixture's
port for different sites, retaining CEF's default site isolation. The IME case
also embeds an `allow-scripts` sandbox with an opaque origin. Ordinary ASCII
travels through Godot's key and hidden LineEdit handling; composed Unicode is
delivered through the proxy's real `text_changed` signal. This validates CEF
commit routing and DOM results, but does not simulate an OS candidate window
or validate native composition presentation. The inactive-pointer case uses
synthetic Godot input and logical Window focus, not native Windows messages.

Before the IME case clicks plain cross-site content, it separately asserts that
the root DOM editor and document remain focused and that the native LineEdit
proxy still owns focus. The trusted child click must then release the proxy;
fixture preparation does not blur the root on the test's behalf.

The default suite includes the scrolling regression for both browser types.
Run either case separately with
`--case CefTexture:iframe_scroll` or `--case CefTexture2D:iframe_scroll`.
The [#286 investigation](iframe-scroll-investigation.md) records the original
CEF 156 failure and the comparison with CEF 158.

Startup waits for a successful loopback HTTP health handshake before launching
Godot, with a two-second deadline. Only connection refusal/timeouts are retried;
an invalid health response fails immediately.

## Failure and evidence contract

The runner first imports the project and checks extension-only startup/exit
with the test opt-in explicitly disabled. Each case then gets a fresh Godot
process and CEF profile. The Rust addon has a 30-second case deadline; the outer
runner has a separate 60-second process deadline that kills the Godot/CEF
process tree. Unix uses a dedicated process group; Windows starts Godot suspended,
assigns it to a kill-on-close Job Object, then resumes it so descendants inherit
the job. Cleanup also terminates remaining descendants after a normal parent exit.

Exit code zero requires all selected cases to produce exactly one matching
`GDCEF_ITEST_RESULT` JSON report with positive checks, `passed: true`, no failures,
and a clean process exit. A success report followed by a crash, missing or
duplicate reports, panic/script/load errors, or either timeout fails the run.
Unknown/empty case selections fail before execution.

Under `target/integration/<run>/`, the runner retains `summary.json`, `junit.xml`,
and each case's `result.json` and `godot.log`, including failures. The local run
also retains staged binaries and isolated profiles. CI always uploads JSON,
JUnit and logs as `integration-linux-x64`; it does not upload profiles/binaries.

The test protocol is `GDCEF_ITEST=1` plus `GDCEF_ITEST_CLASS`, `GDCEF_ITEST_CASE`,
`GDCEF_ITEST_ORIGIN`, `GDCEF_ITEST_RUN`, `GDCEF_ITEST_PROFILE`,
`GDCEF_ITEST_DIALOG_FILE`, and `GDCEF_ITEST_DIALOG_FILE_SECOND`. The Rust runner
supplies these and `GDCEF_ITEST_ALLOW_CLIPBOARD_WRITES`; manual environment
configuration is normally unnecessary.

Run the harness's own failure-path checks with:

```sh
cargo test --locked -p xtask integration::
```

These guards deliberately exercise unsuccessful process exits, hung descendant
processes, missing/duplicate/invalid reports, and isolation of HTTP reports.
They run without Godot or CEF. Linux x64 CI runs them before bundling the addon;
the workspace test jobs also include them on native targets.

## Coverage boundary

Strict Godot headless execution validates real GDExtension registration, CEF
process startup, API calls, callbacks, IPC and cleanup. It does **not** validate
GPU shared textures, Godot texture uploads/readback, viewport pixels, native
window input, IME, screen/DPI behavior or desktop capture. CEF software rendering
being enabled is not evidence that Godot rendered a frame. GPU and visible
rendering behavior still require their own platform/rendering tests.

The permission scenarios were migrated from `tests/permissions`; that older
GDScript runner is retired to avoid maintaining two implementations.
