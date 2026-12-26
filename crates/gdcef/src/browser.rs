//! Browser state management for CEF integration.
//!
//! This module contains the core state types used by CefTexture for managing
//! the browser instance and rendering mode.

use crate::error::CefError;
use cef::ImplBrowser;
use cef_app::{CursorType, FrameBuffer, PhysicalSize, PopupState};
use godot::classes::{ImageTexture, Texture2D, Texture2Drd};
use godot::prelude::*;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI32};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::cookie::CookieEvent;

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use crate::accelerated_osr::AcceleratedRenderState;

/// Popup policy constants. These control what happens when a page tries to open a popup.
///
/// - `BLOCK` (0): Suppress all popups silently (default, backward-compatible).
/// - `REDIRECT` (1): Navigate the current browser to the popup URL instead of opening a new window.
/// - `SIGNAL_ONLY` (2): Emit the `popup_requested` signal and let GDScript decide.
pub mod popup_policy {
    pub const BLOCK: i32 = 0;
    pub const REDIRECT: i32 = 1;
    pub const SIGNAL_ONLY: i32 = 2;
}

/// Shared popup policy state, readable from the CEF IO thread.
pub type PopupPolicyFlag = Arc<AtomicI32>;

/// Default permission policy constants for handling browser permission prompts.
pub mod permission_policy {
    pub const DENY_ALL: i32 = 0;
    pub const ALLOW_ALL: i32 = 1;
    pub const SIGNAL: i32 = 2;
}

/// Browser dialog handling policies.
pub mod dialog_policy {
    pub const NATIVE: i32 = 0;
    pub const SIGNAL: i32 = 1;
    pub const CANCEL: i32 = 2;
}

#[derive(Debug, Clone)]
pub struct FileDialogRequestEvent {
    pub request_id: i64,
    pub mode: i32,
    pub title: String,
    pub default_file_path: String,
    pub accept_filters: Vec<String>,
    pub accept_extensions: Vec<String>,
    pub accept_descriptions: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct JsDialogRequestEvent {
    pub request_id: i64,
    pub kind: String,
    pub origin_url: String,
    pub message_text: String,
    pub default_prompt_text: String,
    pub is_reload: bool,
}

/// Represents a loading state event from the browser.
#[derive(Debug, Clone)]
pub enum LoadingStateEvent {
    /// Page started loading.
    Started { url: String },
    /// Page finished loading.
    Finished { url: String, http_status_code: i32 },
    /// Page load error.
    Error {
        url: String,
        error_code: i32,
        error_text: String,
    },
}

/// IME composition range info for caret positioning.
#[derive(Clone, Copy, Debug)]
pub struct ImeCompositionRange {
    /// Caret X position in view coordinates.
    pub caret_x: i32,
    /// Caret Y position in view coordinates.
    pub caret_y: i32,
    /// Caret height in pixels.
    pub caret_height: i32,
}

#[derive(Debug, Clone)]
pub struct ConsoleMessageEvent {
    pub level: u32,
    pub message: String,
    pub source: String,
    pub line: i32,
}

#[derive(Debug, Clone, Default)]
pub struct DragDataInfo {
    pub is_link: bool,
    pub is_file: bool,
    pub is_fragment: bool,
    pub link_url: String,
    pub link_title: String,
    pub fragment_text: String,
    pub fragment_html: String,
    pub file_names: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum DragEvent {
    Started {
        session_id: i64,
        drag_data: DragDataInfo,
        x: i32,
        y: i32,
        allowed_ops: u32,
    },
    UpdateCursor {
        operation: u32,
    },
    Entered {
        drag_data: DragDataInfo,
        mask: u32,
    },
}

/// Represents a popup window request from the browser.
///
/// Emitted when a page calls `window.open()` or a link has `target="_blank"`.
/// CEF's `WindowOpenDisposition` is mapped to an i32 for GDScript compatibility.
#[derive(Debug, Clone)]
pub struct PopupRequestEvent {
    /// The URL the popup wants to navigate to.
    pub target_url: String,
    /// How the browser requested the window to be opened
    /// (e.g., new foreground tab, new background tab, new popup, new window).
    /// Matches CEF's `cef_window_open_disposition_t` values.
    pub disposition: cef::WindowOpenDisposition,
    /// Whether the popup was triggered by a user gesture (click, etc.).
    pub user_gesture: bool,
}

#[derive(Debug, Clone)]
pub struct DownloadRequestEvent {
    pub id: u32,
    pub url: String,
    pub original_url: String,
    pub suggested_file_name: String,
    pub mime_type: String,
    pub total_bytes: i64,
}

#[derive(Debug, Clone)]
pub struct DownloadUpdateEvent {
    pub id: u32,
    pub url: String,
    pub full_path: String,
    pub received_bytes: i64,
    pub total_bytes: i64,
    pub current_speed: i64,
    pub percent_complete: i32,
    pub is_in_progress: bool,
    pub is_complete: bool,
    pub is_canceled: bool,
}

#[derive(Debug, Clone)]
pub struct PermissionRequestEvent {
    pub permission_type: String,
    pub url: String,
    pub request_id: i64,
}

#[derive(Debug, Clone)]
pub struct FindResultEvent {
    pub count: i32,
    pub active_index: i32,
    pub final_update: bool,
}

/// Display metadata copied from CEF callbacks, in callback order.
#[derive(Debug, Clone, PartialEq)]
pub enum DisplayEvent {
    Tooltip(String),
    Fullscreen(bool),
    LoadingProgress(f64),
    StatusMessage(String),
    FaviconUrls(Vec<String>),
}

#[derive(Debug, Clone, Copy)]
pub enum DebugIpcDirection {
    ToGodot,
    ToRenderer,
}

impl DebugIpcDirection {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ToGodot => "to_godot",
            Self::ToRenderer => "to_renderer",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum DebugIpcLane {
    Text,
    Binary,
    Data,
}

impl DebugIpcLane {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Binary => "binary",
            Self::Data => "data",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DebugIpcEvent {
    pub direction: DebugIpcDirection,
    pub lane: DebugIpcLane,
    pub body: String,
    pub timestamp_unix_ms: i64,
    pub body_size_bytes: i64,
}

impl DebugIpcEvent {
    pub fn text(direction: DebugIpcDirection, message: String) -> Self {
        let body_size_bytes = saturating_usize_to_i64(message.len());
        Self::new(direction, DebugIpcLane::Text, message, body_size_bytes)
    }

    pub fn binary(direction: DebugIpcDirection, bytes: &[u8]) -> Self {
        let body = binary_preview(bytes);
        let body_size_bytes = saturating_usize_to_i64(bytes.len());
        Self::new(direction, DebugIpcLane::Binary, body, body_size_bytes)
    }

    pub fn data_from_variant(
        direction: DebugIpcDirection,
        data: &Variant,
        body_size_bytes: usize,
    ) -> Self {
        let body = data.stringify().to_string();
        Self::new(
            direction,
            DebugIpcLane::Data,
            body,
            saturating_usize_to_i64(body_size_bytes),
        )
    }

    pub fn data_from_cbor(direction: DebugIpcDirection, bytes: &[u8]) -> Self {
        let body = match crate::ipc_data::decode_cbor_bytes_to_variant(bytes) {
            Ok(data) => data.stringify().to_string(),
            Err(err) => format!("<invalid cbor: {}>", err),
        };
        let body_size_bytes = saturating_usize_to_i64(bytes.len());
        Self::new(direction, DebugIpcLane::Data, body, body_size_bytes)
    }

    fn new(
        direction: DebugIpcDirection,
        lane: DebugIpcLane,
        body: String,
        body_size_bytes: i64,
    ) -> Self {
        Self {
            direction,
            lane,
            body,
            timestamp_unix_ms: unix_timestamp_ms(),
            body_size_bytes,
        }
    }
}

fn unix_timestamp_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|duration| duration.as_millis().try_into().ok())
        .unwrap_or(0)
}

fn saturating_usize_to_i64(value: usize) -> i64 {
    value.try_into().unwrap_or(i64::MAX)
}

fn binary_preview(bytes: &[u8]) -> String {
    const MAX_PREVIEW_BYTES: usize = 32;
    if bytes.is_empty() {
        return String::from("<empty binary payload>");
    }

    let preview_len = bytes.len().min(MAX_PREVIEW_BYTES);
    let mut hex = String::with_capacity(preview_len * 3);
    for (idx, byte) in bytes[..preview_len].iter().enumerate() {
        if idx > 0 {
            hex.push(' ');
        }
        hex.push_str(&format!("{:02X}", byte));
    }

    if bytes.len() > MAX_PREVIEW_BYTES {
        format!("{} ...", hex)
    } else {
        hex
    }
}

#[cfg(test)]
mod ipc_debug_tests {
    use super::*;

    #[test]
    fn binary_preview_empty_payload() {
        let result = binary_preview(&[]);
        assert_eq!(result, "<empty binary payload>");
    }

    #[test]
    fn binary_preview_truncates_long_payload() {
        // 40 bytes > MAX_PREVIEW_BYTES (32), so output should be truncated.
        let bytes: Vec<u8> = (0u8..40u8).collect();
        let result = binary_preview(&bytes);

        // Expected hex for the first 32 bytes, uppercase, space-separated.
        let expected_hex = bytes[..32]
            .iter()
            .map(|b| format!("{:02X}", b))
            .collect::<Vec<_>>()
            .join(" ");
        let expected = format!("{} ...", expected_hex);

        assert_eq!(result, expected);
    }

    #[test]
    fn saturating_usize_to_i64_behaviour() {
        // Normal small value converts exactly.
        assert_eq!(saturating_usize_to_i64(42), 42i64);

        // On platforms where usize is wider than 63 bits (e.g., 64-bit),
        // very large values should saturate to i64::MAX.
        if usize::BITS > 63 {
            let large = usize::MAX;
            assert_eq!(saturating_usize_to_i64(large), i64::MAX);
        }
    }
}
/// Renderer editability notification with the identity of its sending frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImeEnableEvent {
    pub enabled: bool,
    pub requires_key_event_commit: bool,
    pub focused_node: bool,
    pub frame_id: String,
}

/// Consolidated event queues for browser-to-Godot communication.
///
/// All UI-thread callbacks write to this single structure, which is then
/// drained once per frame in `on_process`. This reduces lock overhead
/// compared to having separate `Arc<Mutex<...>>` for each queue.
#[derive(Default)]
pub struct EventQueues {
    /// IPC messages from the browser (string).
    pub messages: VecDeque<String>,
    /// Binary IPC messages from the browser.
    pub binary_messages: VecDeque<Vec<u8>>,
    /// Typed IPC data messages from the browser encoded as CBOR bytes.
    pub data_messages: VecDeque<Vec<u8>>,
    /// Unified debug events for IPC traffic in both directions.
    pub debug_ipc_events: VecDeque<DebugIpcEvent>,

    /// URL change notifications.
    pub url_changes: VecDeque<String>,
    /// Title change notifications.
    pub title_changes: VecDeque<String>,
    /// Browser display metadata notifications, including empty clear values.
    pub display_events: VecDeque<DisplayEvent>,
    /// Loading state events.
    pub loading_states: VecDeque<LoadingStateEvent>,
    /// IME enable/disable requests.
    pub ime_enables: VecDeque<ImeEnableEvent>,
    /// IME composition range (latest value wins).
    pub ime_composition_range: Option<ImeCompositionRange>,
    /// Console messages.
    pub console_messages: VecDeque<ConsoleMessageEvent>,
    /// Drag events.
    pub drag_events: VecDeque<DragEvent>,
    /// Popup window request events.
    pub popup_requests: VecDeque<PopupRequestEvent>,
    /// Download request events.
    pub download_requests: VecDeque<DownloadRequestEvent>,
    /// Download update events.
    pub download_updates: VecDeque<DownloadUpdateEvent>,
    /// Permission request events.
    pub permission_requests: VecDeque<PermissionRequestEvent>,
    /// Final results for every public id belonging to a completed permission request.
    pub permission_request_finished: VecDeque<(i64, String)>,
    /// Custom file chooser and JavaScript dialog requests.
    pub file_dialog_requests: VecDeque<FileDialogRequestEvent>,
    pub js_dialog_requests: VecDeque<JsDialogRequestEvent>,
    pub dialog_request_finished: VecDeque<(i64, String)>,
    /// Find-in-page result events.
    pub find_results: VecDeque<FindResultEvent>,
    /// Cookie operation results.
    pub cookie_events: VecDeque<CookieEvent>,
    /// Render process terminated event.
    pub render_process_terminated: VecDeque<(String, cef::TerminationStatus)>, // (reason, status)
}

impl EventQueues {
    pub fn new() -> Self {
        Self::default()
    }
}

/// Shared handle to consolidated event queues.
pub type EventQueuesHandle = Arc<Mutex<EventQueues>>;

/// Audio parameters from CEF audio stream.
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct AudioParameters {
    pub channels: i32,
    pub sample_rate: i32,
    pub frames_per_buffer: i32,
}

/// Audio packet containing interleaved stereo f32 PCM data from CEF.
#[derive(Clone)]
#[allow(dead_code)]
pub struct AudioPacket {
    pub data: Vec<f32>,
    pub frames: i32,
    pub pts: i64,
}

/// Queue for audio packets from the browser to Godot.
/// Kept separate because audio callbacks may run on different threads.
pub type AudioPacketQueue = Arc<Mutex<VecDeque<AudioPacket>>>;

/// Shared audio parameters from CEF.
pub type AudioParamsState = Arc<Mutex<Option<AudioParameters>>>;

/// Shared sample rate for audio capture.
pub type AudioSampleRateState = Arc<Mutex<f32>>;

/// Shutdown flag for audio handler to suppress errors during cleanup.
pub type AudioShutdownFlag = Arc<AtomicBool>;

#[derive(Debug, Clone, Default)]
pub struct DragState {
    pub is_drag_over: bool,
    pub allowed_ops: u32,
}

/// Rendering mode for the CEF browser.
///
/// Determines whether the browser uses software (CPU) rendering or
/// GPU-accelerated shared texture rendering.
pub enum RenderMode {
    /// Software rendering using a CPU frame buffer.
    Software {
        /// Shared frame buffer containing RGBA pixel data.
        frame_buffer: Arc<Mutex<FrameBuffer>>,
        /// Godot ImageTexture for display.
        texture: Gd<ImageTexture>,
    },
    /// GPU-accelerated rendering using platform-specific shared textures.
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    Accelerated {
        /// Shared render state containing importer and pending copy tracking.
        /// This is shared with the render handler for immediate GPU copy in on_accelerated_paint.
        render_state: Arc<Mutex<AcceleratedRenderState>>,
        /// The Texture2DRD wrapper for display in TextureRect.
        texture_2d_rd: Gd<Texture2Drd>,
    },
}

impl RenderMode {
    pub fn texture_2d(&self) -> Gd<Texture2D> {
        match self {
            Self::Software { texture, .. } => texture.clone().upcast(),
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            Self::Accelerated { texture_2d_rd, .. } => texture_2d_rd.clone().upcast(),
        }
    }
}

/// Shared popup state for <select> dropdowns and other browser popups.
pub type PopupStateQueue = Arc<Mutex<PopupState>>;

/// Audio capture state for a browser instance.
///
/// Groups the audio-related shared resources that are always created and
/// destroyed together when audio capture is enabled.
pub struct AudioState {
    /// Queue for audio packets from the browser.
    pub packet_queue: AudioPacketQueue,
    /// Shared sample rate configuration (from Godot's AudioServer).
    pub sample_rate: AudioSampleRateState,
    /// Shutdown flag for audio handler to suppress errors during cleanup.
    pub shutdown_flag: AudioShutdownFlag,
}

/// Active browser state containing the browser handle and shared resources.
///
/// All fields are non-optional because they are always created together
/// when a browser is initialized and destroyed together on cleanup.
pub struct BrowserState {
    /// The CEF browser instance.
    pub browser: cef::Browser,
    /// Current rendering mode (software or accelerated).
    pub render_mode: RenderMode,
    /// Shared render size in physical pixels.
    pub render_size: Arc<Mutex<PhysicalSize<f32>>>,
    /// Shared device scale factor for DPI awareness.
    pub device_scale_factor: Arc<Mutex<f32>>,
    /// Shared cursor type from CEF.
    pub cursor_type: Arc<Mutex<CursorType>>,
    /// Shared popup state for <select> dropdowns.
    pub popup_state: PopupStateQueue,
    /// Consolidated event queues for browser-to-Godot communication.
    pub event_queues: EventQueuesHandle,
    pub(crate) source_drag: crate::drag::SourceDragHandle,
    /// Audio capture state (present when audio capture is enabled).
    pub audio: Option<AudioState>,
    /// Shared popup policy flag, readable from CEF's IO thread.
    pub popup_policy: PopupPolicyFlag,
    /// Shared permission policy and pending callback ownership.
    pub permissions: crate::permissions::PermissionController,
    pub dialogs: crate::dialogs::DialogController,
    pub downloads: crate::downloads::DownloadController,
}

/// CEF browser state and shared resources.
///
/// Contains an optional browser state (present when browser is active)
/// and drag state that persists across browser lifecycle.
/// Local Godot state (change detection, IME widgets) lives on CefTexture directly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LifecycleState {
    #[default]
    Uninitialized,
    Retained,
    Creating,
    Running,
    Closing,
    Closed,
}

/// A conflict requires an edit. IO and device failures may recover on their own.
#[derive(Default)]
enum CreationRetry {
    #[default]
    Ready,
    WaitForConfig,
    Backoff {
        until: Instant,
        delay: Duration,
    },
}

impl CreationRetry {
    fn ready(&self, now: Instant) -> bool {
        match self {
            Self::Ready => true,
            Self::WaitForConfig => false,
            Self::Backoff { until, .. } => now >= *until,
        }
    }

    fn failed(&mut self, error: &CefError, now: Instant) {
        *self = match error {
            CefError::ConflictingPreload => Self::WaitForConfig,
            CefError::InvalidSize { .. } => Self::Ready,
            _ => {
                let delay = match self {
                    Self::Backoff { delay, .. } => (*delay * 2).min(Duration::from_secs(30)),
                    _ => Duration::from_secs(1),
                };
                Self::Backoff {
                    until: now + delay,
                    delay,
                }
            }
        }
    }
}

#[derive(Default)]
pub struct App {
    retry: CreationRetry,
    /// Active browser state, present when a browser instance is running.
    pub state: Option<BrowserState>,
    /// Current drag state for this browser.
    pub drag_state: DragState,
    /// Tracks whether this instance currently holds one `cef_retain()` reference.
    pub cef_retained: bool,
    /// Desired OSR visibility, retained even before browser creation.
    pub browser_hidden: bool,
    /// Tracks browser lifecycle transitions for invariant checks.
    lifecycle_state: LifecycleState,
}

impl App {
    /// Returns a reference to the active browser, if any.
    pub fn browser(&self) -> Option<&cef::Browser> {
        self.state.as_ref().map(|s| &s.browser)
    }

    /// Returns a mutable reference to the active browser, if any.
    pub fn browser_mut(&mut self) -> Option<&mut cef::Browser> {
        self.state.as_mut().map(|s| &mut s.browser)
    }

    /// Returns the browser host, if a browser is active.
    pub fn host(&self) -> Option<cef::BrowserHost> {
        self.state.as_ref().and_then(|s| s.browser.host())
    }

    pub fn lifecycle_state(&self) -> LifecycleState {
        self.lifecycle_state
    }

    /// Clears per-instance runtime state. This is used during `CefTexture` cleanup
    /// and can be reused by tests as a deterministic reset point.
    pub fn clear_runtime_state(&mut self) {
        self.state = None;
        self.drag_state = Default::default();
        if self.cef_retained {
            self.lifecycle_state = LifecycleState::Retained;
        } else {
            self.lifecycle_state = LifecycleState::Closed;
        }
    }

    /// Marks that this instance has successfully called `cef_retain()`.
    pub fn mark_cef_retained(&mut self) {
        self.cef_retained = true;
        self.lifecycle_state = LifecycleState::Retained;
    }

    /// Returns whether this instance can start browser creation.
    pub fn can_create_browser(&self) -> bool {
        self.retry.ready(Instant::now())
            && !matches!(
                self.lifecycle_state,
                LifecycleState::Creating | LifecycleState::Running
            )
    }

    pub fn creation_failed(&mut self, error: &CefError) {
        self.mark_browser_closed();
        self.retry.failed(error, Instant::now());
    }

    pub fn reset_creation_retry(&mut self) {
        self.retry = CreationRetry::Ready;
    }

    /// Marks transition into browser creation.
    pub fn begin_browser_create(&mut self) -> bool {
        if !self.can_create_browser() {
            return false;
        }
        self.lifecycle_state = LifecycleState::Creating;
        true
    }

    pub fn mark_browser_running(&mut self) {
        self.reset_creation_retry();
        self.lifecycle_state = LifecycleState::Running;
    }

    pub fn mark_browser_closing(&mut self) {
        self.lifecycle_state = LifecycleState::Closing;
    }

    pub fn mark_browser_closed(&mut self) {
        self.lifecycle_state = if self.cef_retained {
            LifecycleState::Retained
        } else {
            LifecycleState::Closed
        };
    }

    /// Releases CEF only when this instance currently owns a retain reference.
    pub fn release_cef_if_retained(&mut self) {
        if self.cef_retained {
            crate::cef_init::cef_release();
            self.cef_retained = false;
            if self.state.is_none() {
                self.lifecycle_state = LifecycleState::Closed;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_runtime_state_reset_is_deterministic() {
        let mut app = App::default();
        for _ in 0..1000 {
            app.drag_state.is_drag_over = true;
            app.drag_state.allowed_ops = u32::MAX;

            app.clear_runtime_state();

            assert!(app.state.is_none());
            assert!(!app.drag_state.is_drag_over);
            assert_eq!(app.drag_state.allowed_ops, 0);
        }
    }

    #[test]
    fn conflicting_preload_waits_for_an_edit() {
        let mut app = App::default();
        assert!(app.begin_browser_create());
        app.creation_failed(&CefError::ConflictingPreload);
        for _ in 0..120 {
            assert!(!app.begin_browser_create());
        }
        app.reset_creation_retry();
        assert!(app.begin_browser_create());
    }

    #[test]
    fn transient_creation_failures_retry_with_capped_backoff() {
        let mut retry = CreationRetry::default();
        let mut now = Instant::now();
        for seconds in [1, 2, 4, 8, 16, 30, 30] {
            retry.failed(&CefError::BrowserCreationFailed(String::new()), now);
            now += Duration::from_secs(seconds);
            assert!(!retry.ready(now - Duration::from_millis(1)));
            assert!(retry.ready(now));
        }
    }

    #[test]
    fn lifecycle_state_transitions_are_explicit() {
        let mut app = App::default();
        assert_eq!(app.lifecycle_state(), LifecycleState::Uninitialized);

        app.mark_cef_retained();
        assert_eq!(app.lifecycle_state(), LifecycleState::Retained);
        assert!(app.can_create_browser());

        assert!(app.begin_browser_create());
        assert_eq!(app.lifecycle_state(), LifecycleState::Creating);
        assert!(!app.can_create_browser());

        app.mark_browser_closed();
        assert!(app.can_create_browser());
        assert!(app.begin_browser_create());
        assert_eq!(app.lifecycle_state(), LifecycleState::Creating);

        app.mark_browser_running();
        assert_eq!(app.lifecycle_state(), LifecycleState::Running);
        assert!(!app.can_create_browser());

        app.mark_browser_closing();
        assert_eq!(app.lifecycle_state(), LifecycleState::Closing);

        app.mark_browser_closed();
        assert_eq!(app.lifecycle_state(), LifecycleState::Retained);

        app.release_cef_if_retained();
        assert_eq!(app.lifecycle_state(), LifecycleState::Closed);
    }
}
