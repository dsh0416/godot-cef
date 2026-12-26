# Methods

The `CefTexture` node provides comprehensive methods for controlling browser behavior and interacting with web content.

## CefTexture2D Input Forwarding Helpers

`CefTexture2D` stays render/runtime-focused, but it also exposes low-level input
forwarding helpers for advanced integrations:

- `forward_mouse_button_event(event, pixel_scale_factor, device_scale_factor)`
- `forward_mouse_motion_event(event, pixel_scale_factor, device_scale_factor)`
- `forward_pan_gesture_event(event, pixel_scale_factor, device_scale_factor)`
- `forward_magnify_gesture_event(event)`
- `forward_key_event(event, focus_on_editable_field)`
- `forward_screen_touch_event(event, pixel_scale_factor, device_scale_factor)`
- `forward_screen_drag_event(event, pixel_scale_factor, device_scale_factor)`
- `forward_input_event(event, pixel_scale_factor, device_scale_factor, focus_on_editable_field)`

These methods are intentionally node-agnostic: they do not transform event
coordinates from viewport/global space. Pass already-mapped local coordinates
and explicit scale factors from your scene setup.

```gdscript
# Example: manual forwarding for a Sprite2D/3D workflow
var browser_tex := CefTexture2D.new()
browser_tex.texture_size = Vector2i(1024, 1024)

func _unhandled_input(event: InputEvent) -> void:
    var pixel_scale := 1.0
    var device_scale := DisplayServer.screen_get_scale()
    browser_tex.forward_input_event(event, pixel_scale, device_scale, false)
```

## CefTexture2D Runtime Helpers

`CefTexture2D` also exposes runtime/browser control helpers that `CefTexture`
uses internally and advanced users can call directly:

- `eval(...)`
- `go_back()`, `go_forward()`, `can_go_back()`, `can_go_forward()`
- `reload()`, `reload_ignore_cache()`, `stop_loading()`, `is_loading()`
- `set_zoom_level(...)`, `get_zoom_level()`
- `set_audio_muted(...)`, `is_audio_muted()`
- `send_ipc_message(...)`, `send_ipc_binary_message(...)`, `send_ipc_data(...)`
- `find_text(...)`, `find_next()`, `find_previous()`, `stop_finding()`
- `grant_permission(...)`, `deny_permission(...)`, `is_permission_pending(...)`
- `get_permission_setting(...)`
- `continue_file_dialog(...)`, `cancel_file_dialog(...)`
- `continue_js_dialog(...)`, `cancel_js_dialog(...)`, `is_dialog_pending(...)`
- `set_browser_hidden(...)`, `get_browser_hidden()`, `is_browser_hidden()`

For API consistency, these core controls intentionally keep the same names as
their `CefTexture` counterparts (including shared properties such as `url`,
`enable_accelerated_osr`, `background_color`, and `popup_policy`).

When using `CefTexture2D` directly, you are responsible for integrating these
helpers with your scene/input flow (for example, mapping coordinates and focus
state).

## Rendering Visibility

These methods are available on `CefTexture` and `CefTexture2D`:

| Method | Description |
|--------|-------------|
| `set_browser_hidden(hidden: bool)` | Set the manual `browser_hidden` property. Can be called before browser creation or at runtime. |
| `get_browser_hidden() -> bool` | Return the manual `browser_hidden` property. |
| `is_browser_hidden() -> bool` | Return the effective rendering visibility state, including the node's automatic visibility policy. `true` means browser rendering is hidden. |

`CefTexture` additionally exposes `set_pause_rendering_when_hidden(enabled: bool)`
and `get_pause_rendering_when_hidden() -> bool` for its opt-in automatic policy.
See [Display Events and Visibility](./display-events.md) for hide/resume examples
and the distinction between rendering visibility and browser execution.

## Navigation

### `go_back()`

Navigates back in the browser history.

```gdscript
cef_texture.go_back()
```

### `go_forward()`

Navigates forward in the browser history.

```gdscript
cef_texture.go_forward()
```

### `can_go_back() -> bool`

Returns `true` if the browser can navigate back.

```gdscript
if cef_texture.can_go_back():
    cef_texture.go_back()
```

### `can_go_forward() -> bool`

Returns `true` if the browser can navigate forward.

```gdscript
if cef_texture.can_go_forward():
    cef_texture.go_forward()
```

### `reload()`

Reloads the current page.

```gdscript
cef_texture.reload()
```

### `reload_ignore_cache()`

Reloads the current page, ignoring any cached data.

```gdscript
cef_texture.reload_ignore_cache()
```

### `stop_loading()`

Stops loading the current page.

```gdscript
cef_texture.stop_loading()
```

### `is_loading() -> bool`

Returns `true` if the browser is currently loading a page.

```gdscript
if cef_texture.is_loading():
    print("Page is still loading...")
```

## Find in Page

### `find_text(query: String, forward: bool, match_case: bool)`

Starts a find-in-page search for `query`.

- `forward`: Search direction (`true` = next, `false` = previous)
- `match_case`: Case-sensitive search when `true`

```gdscript
cef_texture.find_text("player", true, false)
```

### `find_next()`

Finds the next match for the most recent `find_text()` query.

```gdscript
cef_texture.find_next()
```

### `find_previous()`

Finds the previous match for the most recent `find_text()` query.

```gdscript
cef_texture.find_previous()
```

### `stop_finding()`

Stops active find-in-page highlighting and clears the current selection.

```gdscript
cef_texture.stop_finding()
```

## JavaScript Execution

### `eval(code: String)`

Executes JavaScript code in the browser's main frame.

For JavaScript that must be available before the page document loads, use the
`preload_script` or `preload_script_path` properties instead of calling `eval`
after navigation.

```gdscript
# Execute JavaScript
cef_texture.eval("document.body.style.backgroundColor = 'red'")

# Call a JavaScript function
cef_texture.eval("updateScore(100)")

# Interact with the DOM
cef_texture.eval("document.getElementById('player-name').innerText = 'Player1'")
```

## IPC (Inter-Process Communication)

### `send_ipc_message(message: String)`

Sends a message from Godot to JavaScript. The message will be delivered via `window.onIpcMessage(msg)` callback if it is registered.

```gdscript
# Send a simple string message
cef_texture.send_ipc_message("Hello from Godot!")

# Send structured data as JSON using a Dictionary
var payload := {"action": "update", "value": 42}
cef_texture.send_ipc_message(JSON.stringify(payload))
```

In your JavaScript (running in the CEF browser):

```javascript
// Register the callback to receive messages from Godot
window.onIpcMessage = function(msg) {
    console.log("Received from Godot:", msg);
    var data = JSON.parse(msg);
    // Handle the message...
};
```

### `send_ipc_binary_message(data: PackedByteArray)`

Sends binary data from Godot to JavaScript. The data will be delivered as an `ArrayBuffer` via `window.onIpcBinaryMessage(arrayBuffer)` callback if it is registered.

Uses native CEF process messaging with zero encoding overhead for efficient binary data transfer (images, audio, protocol buffers, etc.).

```gdscript
# Send raw binary data
var data := PackedByteArray([0x01, 0x02, 0x03, 0x04])
cef_texture.send_ipc_binary_message(data)

# Send an image as binary
var image := Image.load_from_file("res://icon.png")
var png_data := image.save_png_to_buffer()
cef_texture.send_ipc_binary_message(png_data)

# Send a file's contents
var file := FileAccess.open("res://data.bin", FileAccess.READ)
var file_data := file.get_buffer(file.get_length())
cef_texture.send_ipc_binary_message(file_data)
```

In your JavaScript (running in the CEF browser):

```javascript
// Register the callback to receive binary data from Godot
window.onIpcBinaryMessage = function(arrayBuffer) {
    console.log("Received binary data:", arrayBuffer.byteLength, "bytes");
    
    // Example: Process as an image
    const blob = new Blob([arrayBuffer], { type: 'image/png' });
    const url = URL.createObjectURL(blob);
    document.getElementById('image').src = url;
    
    // Example: Process as typed array
    const view = new Uint8Array(arrayBuffer);
    console.log("First byte:", view[0]);
};
```

### `send_ipc_data(data: Variant)`

Sends typed data from Godot to JavaScript through the CBOR IPC lane. This is useful when you want structured payloads without manual JSON serialization.

Supported payloads include:
- `null`, `bool`, `int`, `float`, `String`
- `Array` of the above primitive types
- `PackedByteArray` (as binary data)

> Note: While `Dictionary` values can be sent, they are not yet mapped to plain JavaScript objects. For structured key/value data, prefer sending a JSON-serialized `String` and parsing it on the JavaScript side.

```gdscript
# Send structured data as JSON (recommended for key/value payloads)
var payload := {
    "type": "player_state",
    "hp": 88,
    "tags": ["tank", "boss"]
}
var payload_json := JSON.stringify(payload)
cef_texture.send_ipc_data(payload_json)

# Send raw bytes through typed lane
var bytes := PackedByteArray([0xCA, 0xFE, 0xBA, 0xBE])
cef_texture.send_ipc_data(bytes)
```

In your JavaScript (running in the CEF browser):

```javascript
// Legacy callback style (still supported)
window.onIpcDataMessage = function(data) {
    console.log("Typed payload:", data);
};

// Listener API (Rust-managed, supports multiple subscribers)
window.ipcDataMessage.addListener((data) => {
    console.log("Listener got typed payload:", data);
});
```

The `data` argument here will be one of the CBOR types currently supported by the renderer-side encoder/decoder:
primitive values (numbers, strings, booleans, etc.) and raw bytes (for example, `Uint8Array`/`ArrayBuffer` when you send a `PackedByteArray` from Godot).
CBOR maps / Godot `Dictionary` values are **not yet** mapped to JavaScript objects, so sending a `Dictionary` with `send_ipc_data` will not produce a decoded JS object on the renderer side.
For structured data, encode it yourself into a supported form (for example, a JSON string or a binary representation) before sending.
## JavaScript IPC APIs

Godot CEF exposes three send functions in the renderer:
- `window.sendIpcMessage(string)`
- `window.sendIpcBinaryMessage(arrayBuffer)`
- `window.sendIpcData(anySupportedValue)`

For receiving messages in JavaScript, both styles are supported:
- Legacy callbacks: `window.onIpcMessage`, `window.onIpcBinaryMessage`, `window.onIpcDataMessage`
- Listener objects:
  - `window.ipcMessage.{addListener,removeListener,hasListener}`
  - `window.ipcBinaryMessage.{addListener,removeListener,hasListener}`
  - `window.ipcDataMessage.{addListener,removeListener,hasListener}`

## Zoom Control

### `set_zoom_level(level: float)`

Sets the zoom level for the browser. A value of `0.0` is the default (100%). Positive values zoom in, negative values zoom out.

```gdscript
cef_texture.set_zoom_level(1.0)   # Zoom in
cef_texture.set_zoom_level(-1.0)  # Zoom out
cef_texture.set_zoom_level(0.0)   # Reset to default
```

### `get_zoom_level() -> float`

Returns the current zoom level.

```gdscript
var zoom = cef_texture.get_zoom_level()
print("Current zoom: ", zoom)
```

## Audio Control

### `set_audio_muted(muted: bool)`

Mutes or unmutes the browser audio.

```gdscript
cef_texture.set_audio_muted(true)   # Mute
cef_texture.set_audio_muted(false)  # Unmute
```

### `is_audio_muted() -> bool`

Returns `true` if the browser audio is muted.

```gdscript
if cef_texture.is_audio_muted():
    print("Audio is muted")
```

## Audio Capture

These methods enable routing browser audio through Godot's audio system. For comprehensive documentation, see the [Audio Capture](./audio-capture.md) page.

::: tip
Audio capture must be enabled in Project Settings (`godot_cef/audio/enable_audio_capture`) before browsers are created.
:::

### `is_audio_capture_enabled() -> bool`

Returns `true` if audio capture mode is enabled in project settings.

```gdscript
if cef_texture.is_audio_capture_enabled():
    print("Audio capture is enabled")
```

### `create_audio_stream() -> AudioStreamGenerator`

Creates and returns an `AudioStreamGenerator` configured with the correct sample rate.

```gdscript
var audio_stream = cef_texture.create_audio_stream()
audio_player.stream = audio_stream
audio_player.play()
```

### `push_audio_to_playback(playback: AudioStreamGeneratorPlayback) -> int`

Pushes buffered audio data from CEF to the given playback. Returns the number of frames pushed. Call this every frame in `_process()`.

```gdscript
func _process(_delta):
    var playback = audio_player.get_stream_playback()
    if playback:
        cef_texture.push_audio_to_playback(playback)
```

### `has_audio_data() -> bool`

Returns `true` if there is audio data available in the buffer.

```gdscript
if cef_texture.has_audio_data():
    print("Audio data available")
```

### `get_audio_buffer_size() -> int`

Returns the number of audio packets currently buffered.

```gdscript
var buffer_size = cef_texture.get_audio_buffer_size()
```

## Drag and Drop

These methods enable drag-and-drop operations between Godot and the CEF browser. For comprehensive documentation, see the [Drag and Drop](./drag-and-drop.md) page.

### `drag_enter(file_paths: Array[String], position: Vector2, allowed_ops: int)`

Notifies CEF that a drag operation has entered the browser area. Call this when handling Godot's `_can_drop_data()`.

```gdscript
func _can_drop_data(at_position: Vector2, data) -> bool:
    if data is Array:
        cef_texture.drag_enter(data, at_position, DragOperation.COPY)
        return true
    return false
```

### `drag_over(position: Vector2, allowed_ops: int)`

Updates the drag position as it moves over the browser. Call this repeatedly during drag operations.

```gdscript
cef_texture.drag_over(mouse_position, DragOperation.COPY)
```

### `drag_leave()`

Notifies CEF that a drag has left the browser area without dropping.

```gdscript
cef_texture.drag_leave()
```

### `drag_drop(position: Vector2)`

Completes the drag operation and drops the data at the specified position.

```gdscript
func _drop_data(at_position: Vector2, data):
    cef_texture.drag_drop(at_position)
```

### `drag_source_ended(position: Vector2, operation: int)`

Notifies CEF that a browser-initiated drag ended with a drop result. This completes the browser drag operation, so do not call `drag_source_system_ended()` afterward.

```gdscript
cef_texture.drag_source_ended(drop_position, DragOperation.COPY)
```

### `drag_source_system_ended()`

Notifies CEF that a browser-initiated drag was cancelled or ended without a drop result. This completes the browser drag operation with `DragOperation.NONE`.

```gdscript
cef_texture.drag_source_system_ended()
```

### `is_dragging_from_browser() -> bool`

Returns `true` if a drag operation initiated from the browser is currently active.

```gdscript
if cef_texture.is_dragging_from_browser():
    print("Browser drag in progress")
```

### `is_drag_over() -> bool`

Returns `true` if a drag operation is currently over the CefTexture.

```gdscript
if cef_texture.is_drag_over():
    print("Drag is over browser area")
```

## Permission Handling

These methods are available on `CefTexture` and `CefTexture2D`. Answer methods
handle `permission_requested` when the browser's effective `permission_policy`
is `SIGNAL`; the profile query is available under any policy.
See [Permissions](./permissions.md) for policies, timeouts, and UI cleanup.

### `grant_permission(request_id: int) -> bool`

Records an allow answer for this ID. If CEF grouped several permissions together,
all IDs must be granted before CEF receives an allow decision.

Returns `true` if the answer was accepted, not necessarily if the whole group was
granted. Returns `false` for expired, unknown, invalidated, or already answered IDs.
Unknown permission types cannot be granted and end the group as `denied`.

```gdscript
func _on_permission_requested(permission_type: String, url: String, request_id: int):
    if permission_type == "geolocation" and url == "https://maps.example/":
        cef_texture.grant_permission(request_id)
    else:
        cef_texture.deny_permission(request_id)
```

### `deny_permission(request_id: int) -> bool`

Denies this request and all permissions in its CEF group immediately.

Returns `true` if the answer was accepted, `false` for expired, unknown,
invalidated, or already answered IDs.

### `is_permission_pending(request_id: int) -> bool`

Returns whether this ID still accepts an answer. An individual ID becomes
unanswerable after its allow choice is recorded, even while its group waits for
other answers. Use `permission_request_finished` to observe the group's final
result and clear pending dialogs.

### `get_permission_setting(permission_type: String, requesting_url: String, top_level_url: String) -> String`

Synchronously reads a supported permission's content setting from the browser's
shared request context. Call on Godot's main thread after the browser is ready,
with explicit absolute HTTP(S) URLs for the requesting and top-level pages.
Empty URLs and URLs containing credentials are rejected.

Returns `allow`, `block`, `ask`, `default`, `session_only`, or `unknown` for a
CEF value; `unsupported`, `unavailable`, or `invalid_url` when the query cannot
be performed. `default` does not imply `ask`.

This is a profile lookup, not a check of effective application, browser, and OS
authorization. It does not modify policy or answer pending requests. See
[Querying profile settings](./permissions.md#querying-profile-settings) for
supported labels, URL scope, and the camera/microphone limitation.

## File and JavaScript Dialogs

These methods are available on `CefTexture` and `CefTexture2D`. Connect the
request signals and set `dialog_policy = 1` to answer requests with your own
Godot UI. See [Dialogs](./dialogs.md) for request metadata, policy, completion
results, and `FileDialog` / JavaScript dialog examples.

| Method | Meaning |
|--------|---------|
| `continue_file_dialog(request_id: int, file_paths: PackedStringArray) -> bool` | Return absolute filesystem paths; an empty array cancels |
| `cancel_file_dialog(request_id: int) -> bool` | Cancel a file chooser |
| `continue_js_dialog(request_id: int, accepted: bool, user_input: String) -> bool` | Answer alert/confirm/prompt/before-unload; input is used for prompt |
| `cancel_js_dialog(request_id: int) -> bool` | Cancel/reject a JavaScript dialog |
| `is_dialog_pending(request_id: int) -> bool` | Whether the request still accepts an answer |

Answer methods return `false` for stale, expired, completed, unknown, or
wrong-type IDs. An invalid file path selection returns `false` and leaves the
request pending. Resolve application-provided `res://` or `user://` paths with
`ProjectSettings.globalize_path()` before passing them to CEF.

## Download decisions

On `CefTexture`, answer `download_requested` with `continue_download(id, absolute_path)`
or `cancel_download(id)`. Use `is_download_pending(id)` to check a delayed decision.
All three return `bool`. See [Downloads](./downloads.md) for path requirements and deadlines.

## Cookie & Session Management

These methods allow you to inspect, set, and delete cookies, as well as flush the cookie store to disk. All operations are asynchronous — results are delivered via signals (see [Signals](./signals.md#cookies_receivedcookies-arraycookieinfo)).

### `get_all_cookies() -> bool`

Initiates retrieval of all cookies. When complete, the `cookies_received` signal is emitted with an array of `CookieInfo` objects.

Returns `true` if the request was initiated, `false` if the browser is not ready.

```gdscript
func _ready():
    cef_texture.cookies_received.connect(_on_cookies_received)
    cef_texture.get_all_cookies()

func _on_cookies_received(cookies):
    for cookie in cookies:
        print(cookie.name, " = ", cookie.value)
```

### `get_cookies(url: String, include_http_only: bool) -> bool`

Retrieves cookies matching the given URL. When complete, the `cookies_received` signal is emitted.

**Parameters:**
- `url`: The URL to match cookies against
- `include_http_only`: Whether to include HTTP-only cookies (not accessible via JavaScript)

Returns `true` if the request was initiated, `false` if the browser is not ready.

```gdscript
# Get all cookies for a domain (including HTTP-only)
cef_texture.get_cookies("https://example.com", true)

# Get only non-HTTP-only cookies
cef_texture.get_cookies("https://example.com", false)
```

### `set_cookie(url: String, name: String, value: String, domain: String, path: String, secure: bool, httponly: bool) -> bool`

Sets a cookie. When complete, the `cookie_set` signal is emitted with a `bool` indicating success.

**Parameters:**
- `url`: The URL the cookie is associated with
- `name`: Cookie name
- `value`: Cookie value
- `domain`: Cookie domain (e.g., `.example.com`)
- `path`: Cookie path (e.g., `/`)
- `secure`: Whether the cookie should only be sent over HTTPS
- `httponly`: Whether the cookie should be HTTP-only (not accessible via JavaScript)

Returns `true` if the request was initiated, `false` if the browser is not ready.

```gdscript
# Set a session cookie
cef_texture.set_cookie(
    "https://example.com",
    "session_id", "abc123",
    ".example.com", "/",
    true,   # secure
    true    # httponly
)

# Set a simple preference cookie
cef_texture.set_cookie(
    "https://example.com",
    "theme", "dark",
    ".example.com", "/",
    false, false
)
```

### `delete_cookies(url: String, cookie_name: String) -> bool`

Deletes cookies matching the given URL and/or name. When complete, the `cookies_deleted` signal is emitted with the number of cookies deleted.

**Parameters:**
- `url`: URL filter. Pass an empty string `""` to match all URLs.
- `cookie_name`: Name filter. Pass an empty string `""` to match all cookie names for the URL.

Returns `true` if the request was initiated, `false` if the browser is not ready.

```gdscript
# Delete a specific cookie
cef_texture.delete_cookies("https://example.com", "session_id")

# Delete all cookies for a domain
cef_texture.delete_cookies("https://example.com", "")

# Delete all cookies (equivalent to clear_cookies())
cef_texture.delete_cookies("", "")
```

### `clear_cookies() -> bool`

Convenience method that deletes all cookies. Equivalent to `delete_cookies("", "")`.

When complete, the `cookies_deleted` signal is emitted.

```gdscript
cef_texture.clear_cookies()
```

### `flush_cookies() -> bool`

Flushes the cookie store to disk. When complete, the `cookies_flushed` signal is emitted.

Returns `true` if the request was initiated, `false` if the browser is not ready.

```gdscript
# Ensure cookies are persisted before closing
cef_texture.flush_cookies()
```
