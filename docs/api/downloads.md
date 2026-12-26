# Downloads

`CefTexture` emits `download_requested` when a page asks to save a file.
Your application chooses whether to accept the request and which file to write.
A standalone `CefTexture2D` declines downloads because it has no download signals.

## Answer a request

Use `info.id` on the same browser that emitted the signal. The first valid
decision consumes the request. Later answers return `false`.

| Method | Result |
| --- | --- |
| `continue_download(id: int, absolute_path: String) -> bool` | Passes the full native file path, including the filename, to CEF. A return value of `true` acknowledges the decision. Check `download_updated` for the transfer result. |
| `cancel_download(id: int) -> bool` | Declines a pending request. This method cannot stop an accepted transfer. |
| `is_download_pending(id: int) -> bool` | Reports whether the request can still be answered. |

An empty or relative path returns `false` and leaves a pending request available
for correction. Convert a Godot path with `ProjectSettings.globalize_path()`
before passing it to CEF. The application must choose a writable destination
and handle overwrite confirmation. Treat the server's suggested name as a label.

Each browser can hold up to 16 pending requests. Additional requests are
declined. A request is canceled if there is no signal listener at dispatch,
the browser closes, or 60 seconds pass without a decision. The shared CEF pump
checks deadlines even when the node is paused. CEF may report progress before
the request arrives, so use `is_download_pending()` to check a delayed answer.

## Basic Usage

This example logs and declines each request. To save a file, use the confirmation dialog below.

```gdscript
extends Control

@onready var cef_texture: CefTexture = $CefTexture

func _ready():
    cef_texture.download_requested.connect(_on_download_requested)
    cef_texture.download_updated.connect(_on_download_updated)

func _on_download_requested(info: DownloadRequestInfo):
    print("Download requested:")
    print("  File: ", info.suggested_file_name)
    print("  URL: ", info.url)
    print("  Type: ", info.mime_type)
    print("  Size: ", _format_bytes(info.total_bytes))
    cef_texture.cancel_download(info.id)

func _on_download_updated(info: DownloadUpdateInfo):
    if info.is_complete:
        print("✓ Download complete: ", info.full_path)
    elif info.is_canceled:
        print("✗ Download canceled")
    else:
        print("Downloading: %d%%" % info.percent_complete)

func _format_bytes(bytes: int) -> String:
    if bytes < 0:
        return "Unknown size"
    elif bytes < 1024:
        return "%d B" % bytes
    elif bytes < 1024 * 1024:
        return "%.1f KB" % (bytes / 1024.0)
    else:
        return "%.1f MB" % (bytes / (1024.0 * 1024.0))
```

## Signals

### `download_requested(download_info: DownloadRequestInfo)`

Emitted when a download is initiated. This happens when:
- A user clicks a download link
- JavaScript triggers a file download
- A page redirects to a downloadable resource
- The server responds with `Content-Disposition: attachment`

**DownloadRequestInfo Properties:**

| Property | Type | Description |
|----------|------|-------------|
| `id` | `int` | Unique identifier for this download |
| `url` | `String` | The URL being downloaded |
| `original_url` | `String` | Original URL before redirects |
| `suggested_file_name` | `String` | Suggested filename from server |
| `mime_type` | `String` | MIME type (e.g., `application/pdf`) |
| `total_bytes` | `int` | File size in bytes, or -1 if unknown |

### `download_updated(download_info: DownloadUpdateInfo)`

Emitted periodically during download progress and when the download completes or is canceled.

**DownloadUpdateInfo Properties:**

| Property | Type | Description |
|----------|------|-------------|
| `id` | `int` | Unique identifier (matches `download_requested`) |
| `url` | `String` | The URL being downloaded |
| `full_path` | `String` | Full path where file is being saved |
| `received_bytes` | `int` | Bytes downloaded so far |
| `total_bytes` | `int` | Total file size, or -1 if unknown |
| `current_speed` | `int` | Current speed in bytes per second |
| `percent_complete` | `int` | Progress (0-100), or -1 if unknown |
| `is_in_progress` | `bool` | `true` if still downloading |
| `is_complete` | `bool` | `true` if successfully completed |
| `is_canceled` | `bool` | `true` if CEF reported cancellation |

## Common Use Cases

### Download Confirmation Dialog

Add a `CefTexture` and a `FileDialog` as children of a `Control`. This example
asks for a path and declines additional requests while the dialog is open.

```gdscript
extends Control

@onready var browser: CefTexture = $CefTexture
@onready var picker: FileDialog = $FileDialog
var pending_id := -1

func _ready():
    picker.access = FileDialog.ACCESS_FILESYSTEM
    picker.file_mode = FileDialog.FILE_MODE_SAVE_FILE
    picker.file_selected.connect(_save)
    picker.canceled.connect(_decline)
    browser.download_requested.connect(_on_download_requested)
    browser.download_updated.connect(_on_download_updated)

func _on_download_requested(info: DownloadRequestInfo):
    if picker.visible:
        browser.cancel_download(info.id)
        return
    pending_id = info.id
    picker.current_file = "download.bin"
    picker.popup_centered_ratio()

func _save(path: String):
    var id := pending_id
    pending_id = -1
    if not browser.continue_download(id, path):
        browser.cancel_download(id)

func _decline():
    if pending_id >= 0:
        browser.cancel_download(pending_id)
        pending_id = -1

func _on_download_updated(info: DownloadUpdateInfo):
    if info.is_complete:
        print("Download complete: ", info.full_path)
    elif info.is_canceled:
        print("Download canceled: ", info.id)
```

### Download Progress UI

This snippet tracks progress. Combine it with the decision handler above.

```gdscript
extends Control

@onready var cef_texture: CefTexture = $CefTexture
@onready var progress_bar: ProgressBar = $DownloadProgress
@onready var speed_label: Label = $SpeedLabel
@onready var status_label: Label = $StatusLabel

var active_downloads: Dictionary = {}

func _ready():
    cef_texture.download_requested.connect(_on_download_requested)
    cef_texture.download_updated.connect(_on_download_updated)
    progress_bar.visible = false

func _on_download_requested(info: DownloadRequestInfo):
    active_downloads[info.id] = {
        "name": info.suggested_file_name,
        "total": info.total_bytes
    }
    progress_bar.visible = true
    progress_bar.value = 0
    status_label.text = "Starting: " + info.suggested_file_name

func _on_download_updated(info: DownloadUpdateInfo):
    if not active_downloads.has(info.id):
        return
    
    if info.is_complete:
        status_label.text = "✓ Complete: " + active_downloads[info.id].name
        progress_bar.value = 100
        active_downloads.erase(info.id)
        # Hide after delay
        await get_tree().create_timer(2.0).timeout
        if active_downloads.is_empty():
            progress_bar.visible = false
    
    elif info.is_canceled:
        status_label.text = "✗ Canceled"
        active_downloads.erase(info.id)
        if active_downloads.is_empty():
            progress_bar.visible = false
    
    else:
        progress_bar.value = info.percent_complete if info.percent_complete >= 0 else 0
        var speed_kb = info.current_speed / 1024.0
        speed_label.text = "%.1f KB/s" % speed_kb
        status_label.text = "Downloading: %s (%d%%)" % [
            active_downloads[info.id].name,
            info.percent_complete
        ]
```

### Filter Downloads by Type

In the confirmation dialog example, replace `if picker.visible:` with `if picker.visible or not _allow_type(info):`.

```gdscript
const ALLOWED_MIME_TYPES = [
    "application/pdf",
    "image/png",
    "image/jpeg",
    "application/zip"
]

const BLOCKED_EXTENSIONS = [".exe", ".bat", ".cmd", ".msi", ".scr"]

func _allow_type(info: DownloadRequestInfo) -> bool:
    # Check MIME type
    if info.mime_type not in ALLOWED_MIME_TYPES:
        print("Blocked download - MIME type not allowed: ", info.mime_type)
        return false
    
    # Check file extension
    var filename = info.suggested_file_name.to_lower()
    for ext in BLOCKED_EXTENSIONS:
        if filename.ends_with(ext):
            print("Blocked download - dangerous extension: ", ext)
            return false
    
    return true
```

### Track Multiple Simultaneous Downloads

This manager records status. A separate listener must still answer each download request.

```gdscript
class_name DownloadManager
extends Node

signal all_downloads_complete

var downloads: Dictionary = {}

func _on_download_requested(info: DownloadRequestInfo):
    downloads[info.id] = {
        "name": info.suggested_file_name,
        "url": info.url,
        "total_bytes": info.total_bytes,
        "received_bytes": 0,
        "status": "pending"
    }
    print("New download #%d: %s" % [info.id, info.suggested_file_name])

func _on_download_updated(info: DownloadUpdateInfo):
    if not downloads.has(info.id):
        return
    
    var download = downloads[info.id]
    download.received_bytes = info.received_bytes
    
    if info.is_complete:
        download.status = "complete"
        download.path = info.full_path
        print("Download #%d complete" % info.id)
        _check_all_complete()
    
    elif info.is_canceled:
        download.status = "canceled"
        print("Download #%d canceled" % info.id)
        _check_all_complete()
    
    else:
        download.status = "downloading"

func _check_all_complete():
    for id in downloads:
        var status = downloads[id].status
        if status == "pending" or status == "downloading":
            return
    emit_signal("all_downloads_complete")

func get_active_count() -> int:
    var count = 0
    for id in downloads:
        if downloads[id].status == "downloading":
            count += 1
    return count

func get_total_progress() -> float:
    var total_bytes = 0
    var received_bytes = 0
    for id in downloads:
        var d = downloads[id]
        if d.total_bytes > 0:
            total_bytes += d.total_bytes
            received_bytes += d.received_bytes
    if total_bytes == 0:
        return 0.0
    return float(received_bytes) / float(total_bytes) * 100.0
```

## Security Considerations

::: danger
Always validate downloads before allowing them. Malicious websites can attempt to download harmful files.
:::

### Best Practices

1. **Whitelist allowed MIME types** - Only allow file types your application needs
2. **Block dangerous extensions** - Never allow `.exe`, `.bat`, `.cmd`, `.msi`, `.scr`, etc.
3. **Validate file size** - Reject suspiciously large downloads
4. **Verify URL origin** - Only allow downloads from trusted domains
5. **Show user confirmation** - Let users approve each download
6. **Sandbox downloaded files** - Store downloads in isolated directories

```gdscript
const MAX_DOWNLOAD_SIZE = 100 * 1024 * 1024  # 100 MB
const TRUSTED_DOMAINS = ["example.com", "cdn.example.com"]

func _is_domain_trusted(url: String) -> bool:
    # Extract hostname from URL (e.g. "https://example.com/path" -> "example.com")
    var start := url.find("://")
    if start == -1:
        start = 0
    else:
        start += 3
    var end := url.find("/", start)
    var host := ""
    if end == -1:
        host = url.substr(start)
    else:
        host = url.substr(start, end - start)

    # Compare hostname against trusted domains, allowing subdomains
    for domain in TRUSTED_DOMAINS:
        if host == domain or host.ends_with("." + domain):
            return true
    return false

func is_download_safe(info: DownloadRequestInfo) -> bool:
    # Check file size
    if info.total_bytes > MAX_DOWNLOAD_SIZE:
        push_warning("Download too large: %d bytes" % info.total_bytes)
        return false
    
    # Check domain using hostname, not substring of full URL
    var url = info.url
    var domain_allowed = _is_domain_trusted(url)
    
    if not domain_allowed:
        push_warning("Download from untrusted domain: %s" % url)
        return false
    
    return true
```

## Troubleshooting

### Downloads Not Triggering

- Verify your signal connections are set up before loading pages
- Check that the download link is not being blocked by browser security
- Some downloads require user interaction (click) to trigger

### Download Progress Not Updating

- The `download_updated` signal only fires when CEF reports progress
- Very fast downloads may complete before progress updates are sent
- Small files may download instantly without intermediate progress

### Missing File Information

- `total_bytes` may be -1 if the server doesn't send `Content-Length`
- `suggested_file_name` may be empty for some download types
- `mime_type` depends on server response headers

## API Summary

### Signals

| Signal | Description |
|--------|-------------|
| `download_requested(DownloadRequestInfo)` | Emitted when download is initiated |
| `download_updated(DownloadUpdateInfo)` | Emitted during progress and completion |

### DownloadRequestInfo

| Property | Type | Description |
|----------|------|-------------|
| `id` | `int` | Unique download identifier |
| `url` | `String` | Download URL |
| `original_url` | `String` | URL before redirects |
| `suggested_file_name` | `String` | Suggested filename |
| `mime_type` | `String` | MIME type |
| `total_bytes` | `int` | File size (-1 if unknown) |

### DownloadUpdateInfo

| Property | Type | Description |
|----------|------|-------------|
| `id` | `int` | Unique download identifier |
| `url` | `String` | Download URL |
| `full_path` | `String` | Save location |
| `received_bytes` | `int` | Bytes received |
| `total_bytes` | `int` | Total size (-1 if unknown) |
| `current_speed` | `int` | Speed in bytes/sec |
| `percent_complete` | `int` | Progress 0-100 (-1 if unknown) |
| `is_in_progress` | `bool` | Currently downloading |
| `is_complete` | `bool` | Successfully completed |
| `is_canceled` | `bool` | Canceled |

