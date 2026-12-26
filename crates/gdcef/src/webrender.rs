use adblock::request::{Request as AdblockRequest, RequestError as AdblockRequestError};
use cef::{self, rc::Rc, sys::cef_cursor_type_t, *};
use cef_app::{CursorType, PhysicalSize};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use wide::u8x16;

use crate::accelerated_osr::PlatformAcceleratedRenderHandler;
use crate::browser::{
    AudioPacket, AudioPacketQueue, AudioParamsState, AudioSampleRateState, AudioShutdownFlag,
    AudioState, ConsoleMessageEvent, DisplayEvent, DownloadRequestEvent, DownloadUpdateEvent,
    DragDataInfo, DragEvent, EventQueues, EventQueuesHandle, FindResultEvent, ImeCompositionRange,
    LoadingStateEvent,
};
use crate::utils::get_display_scale_factor;

macro_rules! impl_build_new {
    ($vis:vis $name:ident => $ret:ty; $($arg:ident : $arg_ty:ty),* $(,)?) => {
        impl $name {
            $vis fn build($($arg: $arg_ty),*) -> $ret {
                Self::new($($arg),*)
            }
        }
    };
}

fn with_event_queues<F>(event_queues: &EventQueuesHandle, f: F) -> bool
where
    F: FnOnce(&mut EventQueues),
{
    if let Ok(mut queues) = event_queues.lock() {
        f(&mut queues);
        true
    } else {
        false
    }
}

/// Bundles all the event queues and audio state used for browser-to-Godot communication.
#[derive(Clone)]
pub(crate) struct ClientQueues {
    /// Consolidated event queues (UI-thread callbacks).
    pub event_queues: EventQueuesHandle,
    pub source_drag: crate::drag::SourceDragHandle,
    /// Audio packet queue (may be called from audio thread).
    pub audio_packet_queue: AudioPacketQueue,
    /// Audio parameters state.
    pub audio_params: AudioParamsState,
    /// Audio sample rate.
    pub audio_sample_rate: AudioSampleRateState,
    /// Audio shutdown flag.
    pub audio_shutdown_flag: AudioShutdownFlag,
    /// Whether audio capture is enabled.
    pub enable_audio_capture: bool,
    pub permissions: crate::permissions::PermissionController,
    pub dialogs: crate::dialogs::DialogController,
    pub downloads: crate::downloads::DownloadController,
}

impl ClientQueues {
    pub fn new(
        sample_rate: f32,
        enable_audio_capture: bool,
        permission_policy: i32,
        dialog_policy: i32,
        node_events: bool,
    ) -> Self {
        use std::sync::atomic::AtomicBool;
        let event_queues = Arc::new(Mutex::new(EventQueues {
            node_events,
            ..EventQueues::new()
        }));
        let permissions = crate::permissions::PermissionController::new(
            event_queues.clone(),
            permission_policy,
            crate::settings::get_permission_request_timeout(),
        );
        let dialogs = crate::dialogs::DialogController::new(
            event_queues.clone(),
            dialog_policy,
            crate::settings::get_dialog_request_timeout(),
        );
        Self {
            downloads: crate::downloads::DownloadController::new(event_queues.clone(), node_events),
            event_queues,
            source_drag: Arc::new(Mutex::new(crate::drag::SourceDragState::default())),
            audio_packet_queue: Arc::new(Mutex::new(VecDeque::new())),
            audio_params: Arc::new(Mutex::new(None)),
            audio_sample_rate: Arc::new(Mutex::new(sample_rate)),
            audio_shutdown_flag: Arc::new(AtomicBool::new(false)),
            enable_audio_capture,
            permissions,
            dialogs,
        }
    }

    /// Consumes the queues and returns an `AudioState` if audio capture is enabled,
    /// or `None` otherwise. Call this after passing a clone to the client builder.
    pub fn into_audio_state(self) -> Option<AudioState> {
        if self.enable_audio_capture {
            Some(AudioState {
                packet_queue: self.audio_packet_queue,
                sample_rate: self.audio_sample_rate,
                shutdown_flag: self.audio_shutdown_flag,
            })
        } else {
            None
        }
    }
}

/// Shuffle indices for BGRA -> RGBA conversion.
/// [B,G,R,A] at indices [0,1,2,3] -> [R,G,B,A] means pick [2,1,0,3] for each pixel.
const BGRA_TO_RGBA_INDICES: u8x16 =
    u8x16::new([2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15]);

/// Converts BGRA pixel data to RGBA using SIMD operations.
/// Processes 16 bytes (4 pixels) at a time for optimal performance.
fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    let mut rgba = vec![0u8; bgra.len()];

    // Process 16 bytes (4 pixels) at a time using SIMD
    let simd_chunks = bgra.len() / 16;
    for i in 0..simd_chunks {
        let offset = i * 16;
        let mut src = [0u8; 16];
        src.copy_from_slice(&bgra[offset..offset + 16]);
        let v = u8x16::new(src);
        let shuffled = v.shuffle_zeroing(BGRA_TO_RGBA_INDICES);
        rgba[offset..offset + 16].copy_from_slice(&shuffled.to_array());
    }

    // Handle remaining pixels that don't fit in a 16-byte chunk
    let remainder_start = simd_chunks * 16;
    for (src, dst) in bgra[remainder_start..]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgba[remainder_start..].as_chunks_mut::<4>().0)
    {
        dst[0] = src[2]; // R
        dst[1] = src[1]; // G
        dst[2] = src[0]; // B
        dst[3] = src[3]; // A
    }

    rgba
}

/// Common helper for view_rect implementation.
fn compute_view_rect(size: &Arc<Mutex<PhysicalSize<f32>>>, rect: Option<&mut Rect>) {
    if let Some(rect) = rect
        && let Ok(size) = size.lock()
        && size.width > 0.0
        && size.height > 0.0
    {
        let scale = get_display_scale_factor();
        rect.width = (size.width / scale) as i32;
        rect.height = (size.height / scale) as i32;
    }
}

/// Common helper for screen_info implementation.
fn compute_screen_info(screen_info: Option<&mut ScreenInfo>) -> ::std::os::raw::c_int {
    if let Some(screen_info) = screen_info {
        screen_info.device_scale_factor = get_display_scale_factor();
        return true as _;
    }
    false as _
}

fn compute_screen_point(
    view_x: ::std::os::raw::c_int,
    view_y: ::std::os::raw::c_int,
    screen_x: Option<&mut ::std::os::raw::c_int>,
    screen_y: Option<&mut ::std::os::raw::c_int>,
) -> ::std::os::raw::c_int {
    if let Some(screen_x) = screen_x {
        *screen_x = view_x;
    }
    if let Some(screen_y) = screen_y {
        *screen_y = view_y;
    }
    true as _
}

fn handle_popup_show(popup_state: &Arc<Mutex<cef_app::PopupState>>, show: ::std::os::raw::c_int) {
    if let Ok(mut state) = popup_state.lock() {
        state.set_visible(show != 0);
    }
}

fn handle_popup_size(popup_state: &Arc<Mutex<cef_app::PopupState>>, rect: Option<&Rect>) {
    if let Some(rect) = rect
        && let Ok(mut state) = popup_state.lock()
    {
        state.set_rect(rect.x, rect.y, rect.width, rect.height);
    }
}

/// Helper to convert DragOperationsMask to u32 in a cross-platform way.
fn drag_ops_to_u32(ops: DragOperationsMask) -> u32 {
    crate::cef_raw_to_u32!(ops.as_ref().0)
}

fn cef_resource_type_to_adblock_request_type(resource_type: ResourceType) -> &'static str {
    match resource_type {
        ResourceType::MAIN_FRAME => "main_frame",
        ResourceType::SUB_FRAME => "sub_frame",
        ResourceType::STYLESHEET => "stylesheet",
        ResourceType::SCRIPT => "script",
        ResourceType::IMAGE => "image",
        ResourceType::FONT_RESOURCE => "font",
        ResourceType::SUB_RESOURCE => "object_subrequest",
        ResourceType::OBJECT => "object",
        ResourceType::MEDIA => "media",
        ResourceType::WORKER => "script",
        ResourceType::SHARED_WORKER => "script",
        ResourceType::PREFETCH => "other",
        ResourceType::FAVICON => "image",
        ResourceType::XHR => "xhr",
        ResourceType::PING => "ping",
        ResourceType::SERVICE_WORKER => "script",
        ResourceType::CSP_REPORT => "csp_report",
        ResourceType::PLUGIN_RESOURCE => "object",
        ResourceType::NAVIGATION_PRELOAD_MAIN_FRAME => "main_frame",
        ResourceType::NAVIGATION_PRELOAD_SUB_FRAME => "sub_frame",
        ResourceType::NUM_VALUES => "other",
        _ => "other",
    }
}

fn cef_request_to_adblock_request(
    request: &cef::Request,
) -> Result<AdblockRequest, AdblockRequestError> {
    AdblockRequest::new(
        &CefStringUtf16::from(&request.url()).to_string(),
        &CefStringUtf16::from(&request.referrer_url()).to_string(),
        cef_resource_type_to_adblock_request_type(request.resource_type()),
        &CefStringUtf16::from(&request.method()).to_string(),
    )
}

/// Common helper for start_dragging implementation.
fn handle_start_dragging(
    drag_data: Option<&mut DragData>,
    allowed_ops: DragOperationsMask,
    x: ::std::os::raw::c_int,
    y: ::std::os::raw::c_int,
    event_queues: &EventQueuesHandle,
    source_drag: &crate::drag::SourceDragHandle,
) -> ::std::os::raw::c_int {
    let Some(drag_data) = drag_data else {
        return 0;
    };
    let Ok(mut state) = source_drag.lock() else {
        return 0;
    };
    let allowed_ops = drag_ops_to_u32(allowed_ops);
    let Some(session_id) = state.start((x, y), allowed_ops) else {
        return 0;
    };
    let drag_info = extract_drag_data_info(drag_data);
    if !with_event_queues(event_queues, |queues| {
        queues.notify(
            |q| &mut q.drag_events,
            DragEvent::Started {
                session_id,
                drag_data: drag_info,
                x,
                y,
                allowed_ops,
            },
        );
    }) {
        state.finish(Some(session_id));
        return 0;
    }
    1
}

/// Common helper for update_drag_cursor implementation.
fn handle_update_drag_cursor(operation: DragOperationsMask, event_queues: &EventQueuesHandle) {
    with_event_queues(event_queues, |queues| {
        queues.notify(
            |q| &mut q.drag_events,
            DragEvent::UpdateCursor {
                operation: drag_ops_to_u32(operation),
            },
        );
    });
}

macro_rules! impl_common_render_handler {
    ($struct_name:ident, handler: $handler_type:ty, $($extra_methods:tt)*) => {
        wrap_render_handler! {
            pub struct $struct_name {
                handler: $handler_type,
                event_queues: EventQueuesHandle,
                source_drag: crate::drag::SourceDragHandle,
            }

            impl RenderHandler {
                fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
                    compute_view_rect(&self.handler.size, rect);
                }

                fn screen_info(
                    &self,
                    _browser: Option<&mut Browser>,
                    screen_info: Option<&mut ScreenInfo>,
                ) -> ::std::os::raw::c_int {
                    compute_screen_info(screen_info)
                }

                fn screen_point(
                    &self,
                    _browser: Option<&mut Browser>,
                    view_x: ::std::os::raw::c_int,
                    view_y: ::std::os::raw::c_int,
                    screen_x: Option<&mut ::std::os::raw::c_int>,
                    screen_y: Option<&mut ::std::os::raw::c_int>,
                ) -> ::std::os::raw::c_int {
                    compute_screen_point(view_x, view_y, screen_x, screen_y)
                }

                fn on_popup_show(
                    &self,
                    _browser: Option<&mut Browser>,
                    show: ::std::os::raw::c_int,
                ) {
                    handle_popup_show(&self.handler.popup_state, show);
                }

                fn on_popup_size(
                    &self,
                    _browser: Option<&mut Browser>,
                    rect: Option<&Rect>,
                ) {
                    handle_popup_size(&self.handler.popup_state, rect);
                }

                fn on_ime_composition_range_changed(
                    &self,
                    _browser: Option<&mut Browser>,
                    _selected_range: Option<&Range>,
                    character_bounds: Option<&[Rect]>,
                ) {
                    if let Some(bounds) = character_bounds.and_then(|b| b.last())
                        && let Ok(mut queues) = self.event_queues.lock() {
                            queues.ime_composition_range = Some(ImeCompositionRange {
                                caret_x: bounds.x,
                                caret_y: bounds.y,
                                caret_height: bounds.height,
                            });
                        }
                }

                fn start_dragging(
                    &self,
                    _browser: Option<&mut Browser>,
                    drag_data: Option<&mut DragData>,
                    allowed_ops: DragOperationsMask,
                    x: ::std::os::raw::c_int,
                    y: ::std::os::raw::c_int,
                ) -> ::std::os::raw::c_int {
                    handle_start_dragging(drag_data, allowed_ops, x, y, &self.event_queues, &self.source_drag)
                }

                fn update_drag_cursor(
                    &self,
                    _browser: Option<&mut Browser>,
                    operation: DragOperationsMask,
                ) {
                    handle_update_drag_cursor(operation, &self.event_queues);
                }

                $($extra_methods)*
            }
        }
    };
}

impl_common_render_handler!(SoftwareOsrHandler, handler: cef_app::OsrRenderHandler,
    fn on_paint(
        &self,
        _browser: Option<&mut Browser>,
        type_: PaintElementType,
        _dirty_rects: Option<&[Rect]>,
        buffer: *const u8,
        width: ::std::os::raw::c_int,
        height: ::std::os::raw::c_int,
    ) {
        if buffer.is_null() || width <= 0 || height <= 0 {
            return;
        }

        let width = width as u32;
        let height = height as u32;
        let buffer_size = (width * height * 4) as usize;
        let bgra_data = unsafe { std::slice::from_raw_parts(buffer, buffer_size) };
        let rgba_data = bgra_to_rgba(bgra_data);

        if type_ == PaintElementType::VIEW {
            if let Ok(mut frame_buffer) = self.handler.frame_buffer.lock() {
                frame_buffer.update(rgba_data, width, height);
            }
        } else if type_ == PaintElementType::POPUP
            && let Ok(mut popup_state) = self.handler.popup_state.lock() {
                popup_state.update_buffer(rgba_data, width, height);
            }
    }
);

impl_build_new!(
    pub SoftwareOsrHandler => cef::RenderHandler;
    handler: cef_app::OsrRenderHandler,
    event_queues: EventQueuesHandle,
    source_drag: crate::drag::SourceDragHandle
);

impl_common_render_handler!(AcceleratedOsrHandler, handler: PlatformAcceleratedRenderHandler,
    fn on_accelerated_paint(
        &self,
        _browser: Option<&mut Browser>,
        type_: PaintElementType,
        _dirty_rects: Option<&[Rect]>,
        info: Option<&AcceleratedPaintInfo>,
    ) {
        self.handler.on_accelerated_paint(type_, info);
    }

    fn on_paint(
        &self,
        _browser: Option<&mut Browser>,
        type_: PaintElementType,
        _dirty_rects: Option<&[Rect]>,
        buffer: *const u8,
        width: ::std::os::raw::c_int,
        height: ::std::os::raw::c_int,
    ) {
        if type_ == PaintElementType::POPUP
            && !buffer.is_null()
            && width > 0
            && height > 0
        {
            let width = width as u32;
            let height = height as u32;
            let buffer_size = (width * height * 4) as usize;
            let bgra_data = unsafe { std::slice::from_raw_parts(buffer, buffer_size) };
            let rgba_data = bgra_to_rgba(bgra_data);

            if let Ok(mut popup_state) = self.handler.popup_state.lock() {
                popup_state.update_buffer(rgba_data, width, height);
            }
        }
    }
);

impl_build_new!(
    pub AcceleratedOsrHandler => cef::RenderHandler;
    handler: PlatformAcceleratedRenderHandler,
    event_queues: EventQueuesHandle,
    source_drag: crate::drag::SourceDragHandle
);

fn cef_cursor_to_cursor_type(cef_type: cef::sys::cef_cursor_type_t) -> CursorType {
    match cef_type {
        cef_cursor_type_t::CT_POINTER => CursorType::Arrow,
        cef_cursor_type_t::CT_IBEAM => CursorType::IBeam,
        cef_cursor_type_t::CT_HAND => CursorType::Hand,
        cef_cursor_type_t::CT_CROSS => CursorType::Cross,
        cef_cursor_type_t::CT_WAIT => CursorType::Wait,
        cef_cursor_type_t::CT_HELP => CursorType::Help,
        cef_cursor_type_t::CT_MOVE => CursorType::Move,
        cef_cursor_type_t::CT_NORTHRESIZE
        | cef_cursor_type_t::CT_SOUTHRESIZE
        | cef_cursor_type_t::CT_NORTHSOUTHRESIZE => CursorType::ResizeNS,
        cef_cursor_type_t::CT_EASTRESIZE
        | cef_cursor_type_t::CT_WESTRESIZE
        | cef_cursor_type_t::CT_EASTWESTRESIZE => CursorType::ResizeEW,
        cef_cursor_type_t::CT_NORTHEASTRESIZE
        | cef_cursor_type_t::CT_SOUTHWESTRESIZE
        | cef_cursor_type_t::CT_NORTHEASTSOUTHWESTRESIZE => CursorType::ResizeNESW,
        cef_cursor_type_t::CT_NORTHWESTRESIZE
        | cef_cursor_type_t::CT_SOUTHEASTRESIZE
        | cef_cursor_type_t::CT_NORTHWESTSOUTHEASTRESIZE => CursorType::ResizeNWSE,
        cef_cursor_type_t::CT_NOTALLOWED => CursorType::NotAllowed,
        cef_cursor_type_t::CT_PROGRESS => CursorType::Progress,
        _ => CursorType::Arrow,
    }
}

macro_rules! handle_cursor_change {
    ($self:expr, $type_:expr) => {{
        let cursor = cef_cursor_to_cursor_type($type_.into());
        if let Ok(mut ct) = $self.cursor_type.lock() {
            *ct = cursor;
        }
        false as i32
    }};
}

fn extract_drag_data_info(drag_data: &impl ImplDragData) -> DragDataInfo {
    let is_link = drag_data.is_link() != 0;
    let is_file = drag_data.is_file() != 0;
    let is_fragment = drag_data.is_fragment() != 0;

    let link_url = if is_link {
        let s = drag_data.link_url();
        CefStringUtf16::from(&s).to_string()
    } else {
        String::new()
    };

    let link_title = if is_link {
        let s = drag_data.link_title();
        CefStringUtf16::from(&s).to_string()
    } else {
        String::new()
    };

    let fragment_text = if is_fragment {
        let s = drag_data.fragment_text();
        CefStringUtf16::from(&s).to_string()
    } else {
        String::new()
    };

    let fragment_html = if is_fragment {
        let s = drag_data.fragment_html();
        CefStringUtf16::from(&s).to_string()
    } else {
        String::new()
    };

    let file_names = if is_file {
        let name = drag_data.file_name();
        let name_str = CefStringUtf16::from(&name).to_string();
        if name_str.is_empty() {
            Vec::new()
        } else {
            vec![name_str]
        }
    } else {
        Vec::new()
    };

    DragDataInfo {
        is_link,
        is_file,
        is_fragment,
        link_url,
        link_title,
        fragment_text,
        fragment_html,
        file_names,
    }
}

wrap_drag_handler! {
    pub(crate) struct DragHandlerImpl {
        event_queues: EventQueuesHandle,
    }

    impl DragHandler {
        fn on_drag_enter(
            &self,
            _browser: Option<&mut Browser>,
            drag_data: Option<&mut DragData>,
            mask: DragOperationsMask,
        ) -> ::std::os::raw::c_int {
            if let Some(drag_data) = drag_data {
                let drag_info = extract_drag_data_info(drag_data);
                if let Ok(mut queues) = self.event_queues.lock() {
                    let mask: u32 = crate::cef_raw_to_u32!(mask.as_ref().0);

                    queues.notify(|q| &mut q.drag_events, DragEvent::Entered {
                        drag_data: drag_info,
                        mask,
                    });
                }
            }
            0
        }
    }
}

impl_build_new!(pub DragHandlerImpl => cef::DragHandler; event_queues: EventQueuesHandle);

wrap_display_handler! {
    pub(crate) struct DisplayHandlerImpl {
        cursor_type: Arc<Mutex<CursorType>>,
        event_queues: EventQueuesHandle,
    }

    impl DisplayHandler {
        #[cfg(target_os = "windows")]
        fn on_cursor_change(
            &self,
            _browser: Option<&mut Browser>,
            _cursor: *mut cef::sys::HICON__,
            type_: cef::CursorType,
            _custom_cursor_info: Option<&CursorInfo>,
        ) -> i32 {
            handle_cursor_change!(self, type_)
        }

        #[cfg(target_os = "macos")]
        fn on_cursor_change(
            &self,
            _browser: Option<&mut Browser>,
            _cursor: *mut u8,
            type_: cef::CursorType,
            _custom_cursor_info: Option<&CursorInfo>,
        ) -> i32 {
            handle_cursor_change!(self, type_)
        }

        #[cfg(target_os = "linux")]
        fn on_cursor_change(
            &self,
            _browser: Option<&mut Browser>,
            _cursor: u64,
            type_: cef::CursorType,
            _custom_cursor_info: Option<&CursorInfo>,
        ) -> i32 {
            handle_cursor_change!(self, type_)
        }

        fn on_address_change(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            if let Some(url) = url {
                let url_str = url.to_string();
                with_event_queues(&self.event_queues, |queues| {
                    queues.notify(|q| &mut q.url_changes, url_str);
                });
            }
        }

        fn on_title_change(
            &self,
            _browser: Option<&mut Browser>,
            title: Option<&CefString>,
        ) {
            if let Some(title) = title {
                let title_str = title.to_string();
                with_event_queues(&self.event_queues, |queues| {
                    queues.notify(|q| &mut q.title_changes, title_str);
                });
            }
        }

        fn on_console_message(
            &self,
            _browser: Option<&mut Browser>,
            level: cef::LogSeverity,
            message: Option<&CefString>,
            source: Option<&CefString>,
            line: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            let message_str = message.map(|m| m.to_string()).unwrap_or_default();
            let source_str = source.map(|s| s.to_string()).unwrap_or_default();
            let level: u32 = crate::cef_raw_to_u32!(level.get_raw());

            with_event_queues(&self.event_queues, |queues| {
                queues.notify(|q| &mut q.console_messages, ConsoleMessageEvent {
                    level,
                    message: message_str,
                    source: source_str,
                    line,
                });
            });

            // Return false to allow default console output
            false as _
        }

        fn on_tooltip(
            &self,
            _browser: Option<&mut Browser>,
            text: Option<&mut CefString>,
        ) -> i32 {
            let text = text.map(|text| text.to_string()).unwrap_or_default();
            with_event_queues(&self.event_queues, |queues| {
                queues.display(DisplayEvent::Tooltip(text));
            });
            // Godot decides how to display tooltips for an off-screen browser.
            true as _
        }

        fn on_fullscreen_mode_change(
            &self,
            _browser: Option<&mut Browser>,
            fullscreen: i32,
        ) {
            with_event_queues(&self.event_queues, |queues| {
                queues.display(DisplayEvent::Fullscreen(fullscreen != 0));
            });
        }

        fn on_loading_progress_change(
            &self,
            _browser: Option<&mut Browser>,
            progress: f64,
        ) {
            with_event_queues(&self.event_queues, |queues| {
                queues.display(DisplayEvent::LoadingProgress(progress));
            });
        }

        fn on_status_message(
            &self,
            _browser: Option<&mut Browser>,
            value: Option<&CefString>,
        ) {
            let message = value.map(|value| value.to_string()).unwrap_or_default();
            with_event_queues(&self.event_queues, |queues| {
                queues.display(DisplayEvent::StatusMessage(message));
            });
        }

        fn on_favicon_urlchange(
            &self,
            _browser: Option<&mut Browser>,
            icon_urls: Option<&mut CefStringList>,
        ) {
            let urls = copy_dialog_strings(icon_urls);
            with_event_queues(&self.event_queues, |queues| {
                queues.display(DisplayEvent::FaviconUrls(urls));
            });
        }
    }
}

impl_build_new!(
    pub DisplayHandlerImpl => cef::DisplayHandler;
    cursor_type: Arc<Mutex<CursorType>>,
    event_queues: EventQueuesHandle
);

wrap_context_menu_handler! {
    pub(crate) struct ContextMenuHandlerImpl {}

    impl ContextMenuHandler {
        fn on_before_context_menu(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            if let Some(model) = model {
                model.clear();
            }
        }
    }
}

impl_build_new!(pub ContextMenuHandlerImpl => cef::ContextMenuHandler;);

fn copy_dialog_strings(list: Option<&mut CefStringList>) -> Vec<String> {
    list.map(|list| {
        // cef-rs iterates through a mutable raw view; a const wrapper cannot
        // produce that view and would silently yield an empty iterator.
        let raw: *mut cef::sys::_cef_string_list_t = list.into();
        CefStringList::from(raw).into_iter().collect()
    })
    .unwrap_or_default()
}

wrap_dialog_handler! {
    pub(crate) struct DialogHandlerImpl {
        dialogs: crate::dialogs::DialogController,
    }

    impl DialogHandler {
        fn on_file_dialog(
            &self,
            _browser: Option<&mut Browser>,
            mode: FileDialogMode,
            title: Option<&CefString>,
            default_file_path: Option<&CefString>,
            accept_filters: Option<&mut CefStringList>,
            accept_extensions: Option<&mut CefStringList>,
            accept_descriptions: Option<&mut CefStringList>,
            callback: Option<&mut FileDialogCallback>,
        ) -> i32 {
            let Some(callback) = callback else { return 0; };
            let event = crate::browser::FileDialogRequestEvent {
                request_id: 0,
                mode: crate::cef_raw_to_i32!(mode.get_raw()),
                title: title.map(|value| value.to_string()).unwrap_or_default(),
                default_file_path: default_file_path.map(|value| value.to_string()).unwrap_or_default(),
                accept_filters: copy_dialog_strings(accept_filters),
                accept_extensions: copy_dialog_strings(accept_extensions),
                accept_descriptions: copy_dialog_strings(accept_descriptions),
            };
            (self.dialogs.request_file(callback.clone(), event) != crate::dialogs::DialogDisposition::Native) as i32
        }
    }
}

impl_build_new!(pub DialogHandlerImpl => cef::DialogHandler; dialogs: crate::dialogs::DialogController);

wrap_jsdialog_handler! {
    pub(crate) struct JsDialogHandlerImpl {
        dialogs: crate::dialogs::DialogController,
    }

    impl JsdialogHandler {
        fn on_jsdialog(
            &self,
            _browser: Option<&mut Browser>,
            origin_url: Option<&CefString>,
            dialog_type: JsdialogType,
            message_text: Option<&CefString>,
            default_prompt_text: Option<&CefString>,
            callback: Option<&mut JsdialogCallback>,
            suppress_message: Option<&mut i32>,
        ) -> i32 {
            let Some(callback) = callback else { return 0; };
            let kind = match dialog_type {
                JsdialogType::ALERT => "alert",
                JsdialogType::CONFIRM => "confirm",
                JsdialogType::PROMPT => "prompt",
                _ => {
                    if let Some(suppress) = suppress_message { *suppress = 1; }
                    return 0;
                }
            };
            let event = crate::browser::JsDialogRequestEvent {
                request_id: 0,
                kind: kind.into(),
                origin_url: origin_url.map(|value| value.to_string()).unwrap_or_default(),
                message_text: message_text.map(|value| value.to_string()).unwrap_or_default(),
                default_prompt_text: default_prompt_text.map(|value| value.to_string()).unwrap_or_default(),
                is_reload: false,
            };
            let disposition = self.dialogs.request_js(callback.clone(), event);
            if let Some(suppress) = suppress_message {
                *suppress = (disposition == crate::dialogs::DialogDisposition::Suppress) as i32;
            }
            (disposition == crate::dialogs::DialogDisposition::Handled) as i32
        }

        fn on_before_unload_dialog(
            &self,
            browser: Option<&mut Browser>,
            message_text: Option<&CefString>,
            is_reload: i32,
            callback: Option<&mut JsdialogCallback>,
        ) -> i32 {
            let Some(callback) = callback else { return 0; };
            let origin_url = browser.and_then(|browser| browser.main_frame())
                .map(|frame| CefStringUtf16::from(&frame.url()).to_string()).unwrap_or_default();
            let event = crate::browser::JsDialogRequestEvent {
                request_id: 0,
                kind: "before_unload".into(),
                origin_url,
                message_text: message_text.map(|value| value.to_string()).unwrap_or_default(),
                default_prompt_text: String::new(),
                is_reload: is_reload != 0,
            };
            (self.dialogs.request_js(callback.clone(), event) == crate::dialogs::DialogDisposition::Handled) as i32
        }

        fn on_reset_dialog_state(&self, _browser: Option<&mut Browser>) {
            self.dialogs.reset_js("reset");
        }

        fn on_dialog_closed(&self, _browser: Option<&mut Browser>) {
            self.dialogs.reset_js("dialog_closed");
        }
    }
}

impl_build_new!(pub JsDialogHandlerImpl => cef::JsdialogHandler; dialogs: crate::dialogs::DialogController);

wrap_life_span_handler! {
    pub(crate) struct LifeSpanHandlerImpl {
        event_queues: EventQueuesHandle,
        popup_policy: crate::browser::PopupPolicyFlag,
        permissions: crate::permissions::PermissionController,
        dialogs: crate::dialogs::DialogController,
        downloads: crate::downloads::DownloadController,
    }

    impl LifeSpanHandler {
        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            self.permissions.invalidate("browser_closed");
            self.dialogs.close("browser_closed");
            self.downloads.close();
        }

        fn on_before_popup(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: ::std::os::raw::c_int,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            user_gesture: ::std::os::raw::c_int,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            use crate::browser::{popup_policy, PopupRequestEvent};
            use std::sync::atomic::Ordering;

            let policy = self.popup_policy.load(Ordering::Relaxed);
            let url = target_url
                .map(|u| u.to_string())
                .unwrap_or_default();

            match policy {
                popup_policy::REDIRECT => {
                    // Navigate the current browser to the popup URL
                    if let Some(browser) = browser
                        && let Some(frame) = browser.main_frame()
                        && !url.is_empty()
                    {
                        let url_cef = CefStringUtf16::from(url.as_str());
                        frame.load_url(Some(&url_cef));
                    }
                    // Return true to cancel the popup (we handled it via navigation)
                    true as _
                }
                popup_policy::SIGNAL_ONLY => {
                    // Queue the event for GDScript to handle
                    with_event_queues(&self.event_queues, |queues| {
                        queues.notify(|q| &mut q.popup_requests, PopupRequestEvent {
                            target_url: url,
                            disposition: target_disposition,
                            user_gesture: user_gesture != 0,
                        });
                    });
                    // Return true to cancel the popup (GDScript decides what to do)
                    true as _
                }
                _ => {
                    // BLOCK (default): suppress silently
                    true as _
                }
            }
        }
    }
}

impl_build_new!(
    pub LifeSpanHandlerImpl => cef::LifeSpanHandler;
    event_queues: EventQueuesHandle,
    popup_policy: crate::browser::PopupPolicyFlag,
    permissions: crate::permissions::PermissionController,
    dialogs: crate::dialogs::DialogController,
    downloads: crate::downloads::DownloadController
);

wrap_load_handler! {
    pub(crate) struct LoadHandlerImpl {
        event_queues: EventQueuesHandle,
        permissions: crate::permissions::PermissionController,
    }

    impl LoadHandler {
        fn on_load_start(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _transition_type: TransitionType,
        ) {
            if let Some(frame) = frame.as_ref() {
                if frame.is_main() != 0 {
                    self.permissions.cancel_all("navigation");
                } else {
                    self.permissions.cancel_frame(&CefStringUtf16::from(&frame.identifier()).to_string());
                }
            }
            if let Some(frame) = frame
                && frame.is_main() != 0
            {
                let url = CefStringUtf16::from(&frame.url()).to_string();
                with_event_queues(&self.event_queues, |queues| {
                    queues.notify(|q| &mut q.loading_states, LoadingStateEvent::Started { url });
                });
            }
        }

        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            http_status_code: ::std::os::raw::c_int,
        ) {
            if let Some(frame) = frame
                && frame.is_main() != 0
            {
                let url = CefStringUtf16::from(&frame.url()).to_string();
                with_event_queues(&self.event_queues, |queues| {
                    queues.notify(|q| &mut q.loading_states, LoadingStateEvent::Finished {
                        url,
                        http_status_code,
                    });
                });
            }
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_string: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            if let Some(frame) = frame
                && frame.is_main() != 0
            {
                let url = failed_url
                    .map(|u| u.to_string())
                    .unwrap_or_default();
                let error_text = error_string
                    .map(|e| e.to_string())
                    .unwrap_or_default();
                // Use the get_raw() method to safely convert Errorcode to i32
                let error_code_i32: i32 = error_code.get_raw();
                with_event_queues(&self.event_queues, |queues| {
                    queues.notify(|q| &mut q.loading_states, LoadingStateEvent::Error {
                        url,
                        error_code: error_code_i32,
                        error_text,
                    });
                });
            }
        }
    }
}

impl_build_new!(pub LoadHandlerImpl => cef::LoadHandler;
    event_queues: EventQueuesHandle,
    permissions: crate::permissions::PermissionController
);

wrap_find_handler! {
    pub(crate) struct FindHandlerImpl {
        event_queues: EventQueuesHandle,
    }

    impl FindHandler {
        fn on_find_result(
            &self,
            _browser: Option<&mut Browser>,
            _identifier: ::std::os::raw::c_int,
            count: ::std::os::raw::c_int,
            _selection_rect: Option<&Rect>,
            active_match_ordinal: ::std::os::raw::c_int,
            final_update: ::std::os::raw::c_int,
        ) {
            with_event_queues(&self.event_queues, |queues| {
                queues.notify(|q| &mut q.find_results, FindResultEvent {
                    count,
                    active_index: active_match_ordinal,
                    final_update: final_update != 0,
                });
            });
        }
    }
}

impl_build_new!(pub FindHandlerImpl => cef::FindHandler; event_queues: EventQueuesHandle);

wrap_audio_handler! {
    pub(crate) struct AudioHandlerImpl {
        audio_params: AudioParamsState,
        audio_packet_queue: AudioPacketQueue,
        audio_sample_rate: AudioSampleRateState,
        audio_shutdown_flag: AudioShutdownFlag,
    }

    impl AudioHandler {
        fn audio_parameters(
            &self,
            _browser: Option<&mut Browser>,
            params: Option<&mut cef::AudioParameters>,
        ) -> ::std::os::raw::c_int {
            if let Some(params) = params {
                let sample_rate = self.audio_sample_rate
                    .lock()
                    .map(|sr| *sr)
                    .unwrap_or(48000.0);

                params.channel_layout = ChannelLayout::LAYOUT_STEREO;
                params.sample_rate = sample_rate as i32;
                params.frames_per_buffer = 256;
            }
            true as _
        }

        fn on_audio_stream_started(
            &self,
            _browser: Option<&mut Browser>,
            params: Option<&cef::AudioParameters>,
            channels: ::std::os::raw::c_int,
        ) {
            if let Some(params) = params
                && let Ok(mut audio_params) = self.audio_params.lock()
            {
                *audio_params = Some(crate::browser::AudioParameters {
                    channels,
                    sample_rate: params.sample_rate,
                    frames_per_buffer: params.frames_per_buffer,
                });
            }
        }

        fn on_audio_stream_packet(
            &self,
            _browser: Option<&mut Browser>,
            data: *mut *const f32,
            frames: ::std::os::raw::c_int,
            pts: i64,
        ) {
            if data.is_null() || frames <= 0 {
                return;
            }

            let channels = self.audio_params
                .lock()
                .ok()
                .and_then(|p| p.as_ref().map(|a| a.channels))
                .unwrap_or(2);

            if channels != 2 {
                godot::global::godot_error!(
                    "[CefAudioHandler] Expected 2 audio channels (stereo), but got {}. Dropping audio packet.",
                    channels
                );
                return;
            }
            let mut interleaved = Vec::with_capacity((frames * channels) as usize);

            unsafe {
                for frame_idx in 0..frames as isize {
                    for ch in 0..channels as isize {
                        let channel_ptr = *data.offset(ch);
                        if !channel_ptr.is_null() {
                            interleaved.push(*channel_ptr.offset(frame_idx));
                        } else {
                            interleaved.push(0.0);
                        }
                    }
                }
            }

            if let Ok(mut queue) = self.audio_packet_queue.lock() {
                const MAX_QUEUE_SIZE: usize = 100;
                while queue.len() >= MAX_QUEUE_SIZE {
                    queue.pop_front();
                }
                queue.push_back(AudioPacket {
                    data: interleaved,
                    frames,
                    pts,
                });
            }
        }

        fn on_audio_stream_stopped(&self, _browser: Option<&mut Browser>) {
            if let Ok(mut queue) = self.audio_packet_queue.lock() {
                queue.clear();
            }
            if let Ok(mut params) = self.audio_params.lock() {
                *params = None;
            }
        }

        fn on_audio_stream_error(
            &self,
            _browser: Option<&mut Browser>,
            message: Option<&CefString>,
        ) {
            use std::sync::atomic::Ordering;
            if self.audio_shutdown_flag.load(Ordering::Relaxed) {
                return;
            }
            if let Some(msg) = message {
                let msg_str = msg.to_string();
                godot::global::godot_error!("[CefAudioHandler] Audio stream error: {}", msg_str);
            }
        }
    }
}

impl_build_new!(
    pub AudioHandlerImpl => cef::AudioHandler;
    audio_params: AudioParamsState,
    audio_packet_queue: AudioPacketQueue,
    audio_sample_rate: AudioSampleRateState,
    audio_shutdown_flag: AudioShutdownFlag
);

wrap_download_handler! {
    pub(crate) struct DownloadHandlerImpl {
        event_queues: EventQueuesHandle,
        downloads: crate::downloads::DownloadController,
    }

    impl DownloadHandler {
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _url: Option<&CefString>,
            _request_method: Option<&CefString>,
        ) -> ::std::os::raw::c_int {
            self.downloads.enabled() as _
        }

        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut cef::DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut cef::BeforeDownloadCallback>,
        ) -> ::std::os::raw::c_int {
            // Return handled even when declining. Returning false delegates
            // to CEF's style-dependent default download behavior.
            if let (Some(item), Some(callback)) = (download_item, callback) {
                let event = DownloadRequestEvent {
                    id: item.id(),
                    url: CefStringUtf16::from(&item.url()).to_string(),
                    original_url: CefStringUtf16::from(&item.original_url()).to_string(),
                    suggested_file_name: suggested_name.map(|s| s.to_string()).unwrap_or_default(),
                    mime_type: CefStringUtf16::from(&item.mime_type()).to_string(),
                    total_bytes: item.total_bytes(),
                };
                let callback = callback.clone();
                self.downloads.request(event, move |path| {
                    callback.cont(Some(&CefStringUtf16::from(path)), 0);
                });
            }
            true as _
        }

        fn on_download_updated(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut cef::DownloadItem>,
            _callback: Option<&mut cef::DownloadItemCallback>,
        ) {
            if self.downloads.enabled() && let Some(item) = download_item {
                let id = item.id();
                let url = CefStringUtf16::from(&item.url()).to_string();
                let full_path = CefStringUtf16::from(&item.full_path()).to_string();
                let received_bytes = item.received_bytes();
                let total_bytes = item.total_bytes();
                let current_speed = item.current_speed();
                let percent_complete = item.percent_complete();
                let is_in_progress = item.is_in_progress() != 0;
                let is_complete = item.is_complete() != 0;
                let is_canceled = item.is_canceled() != 0;
                if is_complete || is_canceled || item.is_interrupted() != 0 {
                    self.downloads.cancel(id);
                }

                with_event_queues(&self.event_queues, |queues| {
                    if is_in_progress && let Some(last) = queues.download_updates.back()
                        && last.id == id && last.is_in_progress {
                        queues.download_updates.pop_back();
                    }
                    queues.notify(|q| &mut q.download_updates, DownloadUpdateEvent {
                        id,
                        url,
                        full_path,
                        received_bytes,
                        total_bytes,
                        current_speed,
                        percent_complete,
                        is_in_progress,
                        is_complete,
                        is_canceled,
                    });
                });
            }
        }
    }
}

impl_build_new!(pub DownloadHandlerImpl => cef::DownloadHandler;
    event_queues: EventQueuesHandle,
    downloads: crate::downloads::DownloadController
);

wrap_request_handler! {
    pub(crate) struct RequestHandlerImpl {
        event_queues: EventQueuesHandle,
        permissions: crate::permissions::PermissionController,
        dialogs: crate::dialogs::DialogController,
    }

    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _user_gesture: ::std::os::raw::c_int,
            _is_redirect: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            if let Some(frame) = frame {
                if frame.is_main() != 0 {
                    self.permissions.cancel_all("navigation");
                    self.dialogs.cancel_all("navigation");
                } else {
                    self.permissions.cancel_frame(&CefStringUtf16::from(&frame.identifier()).to_string());
                }
            }
            false as _
        }

        fn on_render_process_terminated(
            &self,
            _browser: Option<&mut Browser>,
            status: cef::TerminationStatus,
            _error_code: i32,
            _error_string: Option<&cef::CefStringUtf16>,
        ) {
            self.permissions.invalidate("renderer_terminated");
            self.dialogs.cancel_all("renderer_terminated");
            let reason = match status {
                cef::TerminationStatus::ABNORMAL_TERMINATION => "Abnormal Termination",
                cef::TerminationStatus::PROCESS_WAS_KILLED => "Process Was Killed",
                cef::TerminationStatus::PROCESS_CRASHED => "Process Crashed",
                cef::TerminationStatus::PROCESS_OOM => "Process OOM",
                _ => "Unknown",
            };

            with_event_queues(&self.event_queues, |queues| {
                queues.notify(|q| &mut q.render_process_terminated, (reason.to_string(), status));
            });
        }
    }
}

impl_build_new!(pub RequestHandlerImpl => cef::RequestHandler;
    event_queues: EventQueuesHandle,
    permissions: crate::permissions::PermissionController,
    dialogs: crate::dialogs::DialogController
);

wrap_permission_handler! {
    pub(crate) struct PermissionHandlerImpl {
        permissions: crate::permissions::PermissionController,
    }

    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(callback) = callback else {
                return false as _;
            };
            self.permissions.request_media(
                callback.clone(),
                requested_permissions,
                requesting_origin.map(|origin| origin.to_string()).unwrap_or_default(),
                frame.map(|frame| CefStringUtf16::from(&frame.identifier()).to_string()).unwrap_or_default(),
            );
            true as _
        }

        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            prompt_id: u64,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(callback) = callback else {
                return false as _;
            };
            self.permissions.request_prompt(
                callback.clone(), prompt_id, requested_permissions,
                requesting_origin.map(|origin| origin.to_string()).unwrap_or_default(),
            );
            true as _
        }

        fn on_dismiss_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            prompt_id: u64,
            result: PermissionRequestResult,
        ) {
            self.permissions.dismiss(prompt_id, result);
        }
    }
}

impl_build_new!(
    pub PermissionHandlerImpl => cef::PermissionHandler;
    permissions: crate::permissions::PermissionController
);

#[derive(Clone)]
pub(crate) struct ClientHandlers {
    pub render_handler: cef::RenderHandler,
    #[cfg(target_os = "macos")]
    pub keyboard_handler: cef::KeyboardHandler,
    pub display_handler: cef::DisplayHandler,
    pub context_menu_handler: cef::ContextMenuHandler,
    pub dialog_handler: cef::DialogHandler,
    pub jsdialog_handler: cef::JsdialogHandler,
    pub life_span_handler: cef::LifeSpanHandler,
    pub load_handler: cef::LoadHandler,
    pub find_handler: cef::FindHandler,
    pub drag_handler: cef::DragHandler,
    pub audio_handler: Option<cef::AudioHandler>,
    pub download_handler: cef::DownloadHandler,
    pub request_handler: cef::RequestHandler,
    pub permission_handler: cef::PermissionHandler,
}

#[derive(Clone)]
pub(crate) struct ClientIpcQueues {
    pub event_queues: EventQueuesHandle,
}

fn build_ipc_queues(queues: &ClientQueues) -> ClientIpcQueues {
    ClientIpcQueues {
        event_queues: queues.event_queues.clone(),
    }
}

wrap_client! {
    pub(crate) struct CefClientImpl {
        handlers: ClientHandlers,
        ipc: ClientIpcQueues,
    }

    impl Client {
        fn render_handler(&self) -> Option<cef::RenderHandler> {
            Some(self.handlers.render_handler.clone())
        }

        #[cfg(target_os = "macos")]
        fn keyboard_handler(&self) -> Option<cef::KeyboardHandler> {
            Some(self.handlers.keyboard_handler.clone())
        }

        fn display_handler(&self) -> Option<cef::DisplayHandler> {
            Some(self.handlers.display_handler.clone())
        }

        fn context_menu_handler(&self) -> Option<cef::ContextMenuHandler> {
            Some(self.handlers.context_menu_handler.clone())
        }

        fn dialog_handler(&self) -> Option<cef::DialogHandler> {
            Some(self.handlers.dialog_handler.clone())
        }

        fn jsdialog_handler(&self) -> Option<cef::JsdialogHandler> {
            Some(self.handlers.jsdialog_handler.clone())
        }

        fn life_span_handler(&self) -> Option<cef::LifeSpanHandler> {
            Some(self.handlers.life_span_handler.clone())
        }

        fn load_handler(&self) -> Option<cef::LoadHandler> {
            Some(self.handlers.load_handler.clone())
        }

        fn find_handler(&self) -> Option<cef::FindHandler> {
            Some(self.handlers.find_handler.clone())
        }

        fn drag_handler(&self) -> Option<cef::DragHandler> {
            Some(self.handlers.drag_handler.clone())
        }

        fn audio_handler(&self) -> Option<cef::AudioHandler> {
            self.handlers.audio_handler.clone()
        }

        fn download_handler(&self) -> Option<cef::DownloadHandler> {
            Some(self.handlers.download_handler.clone())
        }

        fn request_handler(&self) -> Option<cef::RequestHandler> {
            Some(self.handlers.request_handler.clone())
        }

        fn permission_handler(&self) -> Option<cef::PermissionHandler> {
            Some(self.handlers.permission_handler.clone())
        }

        fn on_process_message_received(
            &self,
            _browser: Option<&mut cef::Browser>,
            frame: Option<&mut cef::Frame>,
            _source_process: ProcessId,
            message: Option<&mut ProcessMessage>,
        ) -> i32 {
            crate::webrender_ipc::on_process_message_received(frame, message, &self.ipc)
        }
    }
}

fn build_client_handlers(
    render_handler: cef::RenderHandler,
    cursor_type: Arc<Mutex<CursorType>>,
    queues: &ClientQueues,
    popup_policy: crate::browser::PopupPolicyFlag,
) -> ClientHandlers {
    let audio_handler = if queues.enable_audio_capture {
        Some(AudioHandlerImpl::build(
            queues.audio_params.clone(),
            queues.audio_packet_queue.clone(),
            queues.audio_sample_rate.clone(),
            queues.audio_shutdown_flag.clone(),
        ))
    } else {
        None
    };

    ClientHandlers {
        render_handler,
        #[cfg(target_os = "macos")]
        keyboard_handler: crate::keyboard_handler::MacKeyboardHandler::new(),
        display_handler: DisplayHandlerImpl::build(cursor_type, queues.event_queues.clone()),
        context_menu_handler: ContextMenuHandlerImpl::build(),
        dialog_handler: DialogHandlerImpl::build(queues.dialogs.clone()),
        jsdialog_handler: JsDialogHandlerImpl::build(queues.dialogs.clone()),
        life_span_handler: LifeSpanHandlerImpl::build(
            queues.event_queues.clone(),
            popup_policy,
            queues.permissions.clone(),
            queues.dialogs.clone(),
            queues.downloads.clone(),
        ),
        load_handler: LoadHandlerImpl::build(
            queues.event_queues.clone(),
            queues.permissions.clone(),
        ),
        find_handler: FindHandlerImpl::build(queues.event_queues.clone()),
        drag_handler: DragHandlerImpl::build(queues.event_queues.clone()),
        audio_handler,
        download_handler: DownloadHandlerImpl::build(
            queues.event_queues.clone(),
            queues.downloads.clone(),
        ),
        request_handler: RequestHandlerImpl::build(
            queues.event_queues.clone(),
            queues.permissions.clone(),
            queues.dialogs.clone(),
        ),
        permission_handler: PermissionHandlerImpl::build(queues.permissions.clone()),
    }
}

impl CefClientImpl {
    /// Builds a CEF client from a pre-built render handler and shared queues.
    ///
    /// Both software and accelerated rendering paths use this single entry point;
    /// only the `render_handler` differs.
    pub(crate) fn build(
        render_handler: cef::RenderHandler,
        cursor_type: Arc<Mutex<CursorType>>,
        queues: ClientQueues,
        popup_policy: crate::browser::PopupPolicyFlag,
    ) -> cef::Client {
        let ipc = build_ipc_queues(&queues);
        let handlers = build_client_handlers(render_handler, cursor_type, &queues, popup_policy);
        Self::new(handlers, ipc)
    }
}

type AdblockEngineHandle = std::rc::Rc<adblock::Engine>;

#[derive(Clone)]
pub struct OsrRequestContextHandler {
    pub adblock_engine: Option<AdblockEngineHandle>,
}

impl OsrRequestContextHandler {
    pub fn new(adblock_engine: Option<AdblockEngineHandle>) -> Self {
        Self { adblock_engine }
    }
}

#[derive(Clone)]
pub struct OsrResourceRequestHandler {
    adblock_engine: Option<AdblockEngineHandle>,
}

wrap_resource_request_handler! {
    pub(crate) struct ResourceRequestHandlerImpl {
        handler: OsrResourceRequestHandler,
    }

    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut cef::Browser>,
            _frame: Option<&mut cef::Frame>,
            request: Option<&mut cef::Request>,
            _callback: Option<&mut cef::Callback>,
        ) -> ReturnValue {
            if let Some(adblock_engine) = &self.handler.adblock_engine
                && let Some(request) = request
            {
                match cef_request_to_adblock_request(request) {
                    Ok(adblock_request) => {
                        if adblock_engine
                            .check_network_request(&adblock_request)
                            .should_block()
                        {
                            return ReturnValue::CANCEL;
                        }
                    }
                    Err(err) => {
                        godot::global::godot_warn!(
                            "[OsrResourceRequestHandler] Failed to convert CEF request to adblock request: {:?}",
                            err
                        );
                    }
                }
            }

            ReturnValue::CONTINUE
        }




    }
}

impl_build_new!(
    pub(crate) ResourceRequestHandlerImpl => cef::ResourceRequestHandler;
    handler: OsrResourceRequestHandler
);

wrap_request_context_handler! {
    pub(crate) struct RequestContextHandlerImpl {
        handler: OsrRequestContextHandler,
    }

    impl RequestContextHandler {
        fn resource_request_handler(
            &self,
            _browser: Option<&mut cef::Browser>,
            _frame: Option<&mut cef::Frame>,
            _request: Option<&mut cef::Request>,
            _is_navigation: ::std::os::raw::c_int,
            _is_download: ::std::os::raw::c_int,
            _request_initiator: Option<&cef::CefString>,
            _disable_default_handling: Option<&mut ::std::os::raw::c_int>,
        ) -> Option<cef::ResourceRequestHandler> {
            Some(ResourceRequestHandlerImpl::build(OsrResourceRequestHandler {
                adblock_engine: self.handler.adblock_engine.clone(),
            }))
        }
    }
}

impl_build_new!(
    pub(crate) RequestContextHandlerImpl => cef::RequestContextHandler;
    handler: OsrRequestContextHandler
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_callbacks_preserve_metadata_order_and_clear_values() -> Result<(), String> {
        crate::dialogs::ensure_cef_exports_for_tests();
        let queues = Arc::new(Mutex::new(EventQueues::new()));
        let handler =
            DisplayHandlerImpl::build(Arc::new(Mutex::new(CursorType::Arrow)), queues.clone());
        let mut tooltip = CefString::from("提示😀");
        let link = CefString::from("https://example.test/链接");
        let mut icons = CefStringList::new();
        for icon in [
            "https://example.test/图标.png",
            "https://example.test/icon.svg",
        ] {
            assert!(icons.append(icon));
        }

        assert_eq!(handler.on_tooltip(None, Some(&mut tooltip)), 1);
        handler.on_fullscreen_mode_change(None, 1);
        handler.on_loading_progress_change(None, 0.375);
        handler.on_status_message(None, Some(&link));
        handler.on_favicon_urlchange(None, Some(&mut icons));
        // Reading the URLs must leave the CEF-owned list usable.
        assert!(icons.append("https://example.test/extra.ico"));
        assert_eq!(handler.on_tooltip(None, None), 1);
        handler.on_fullscreen_mode_change(None, 0);
        handler.on_loading_progress_change(None, 1.0);
        handler.on_status_message(None, Some(&CefString::from("")));
        handler.on_favicon_urlchange(None, Some(&mut CefStringList::new()));

        let queues = queues.lock().map_err(|error| error.to_string())?;
        assert_eq!(
            queues.display_events,
            VecDeque::from([
                DisplayEvent::Tooltip("提示😀".into()),
                DisplayEvent::Fullscreen(true),
                DisplayEvent::LoadingProgress(0.375),
                DisplayEvent::StatusMessage("https://example.test/链接".into()),
                DisplayEvent::FaviconUrls(vec![
                    "https://example.test/图标.png".into(),
                    "https://example.test/icon.svg".into(),
                ]),
                DisplayEvent::Tooltip(String::new()),
                DisplayEvent::Fullscreen(false),
                DisplayEvent::LoadingProgress(1.0),
                DisplayEvent::StatusMessage(String::new()),
                DisplayEvent::FaviconUrls(Vec::new()),
            ])
        );
        Ok(())
    }

    #[test]
    fn file_dialog_lists_preserve_values_without_taking_the_cef_list() {
        crate::dialogs::ensure_cef_exports_for_tests();
        let mut list = CefStringList::new();
        for value in ["image/*", "", "图片😀"] {
            assert!(list.append(value));
        }
        assert_eq!(
            copy_dialog_strings(Some(&mut list)),
            ["image/*", "", "图片😀"]
        );
        // CEF owns the passed list. Reading it must neither free nor consume it.
        assert!(list.append(".png;.jpg"));
        assert_eq!(
            copy_dialog_strings(Some(&mut list)),
            ["image/*", "", "图片😀", ".png;.jpg"]
        );
        assert!(copy_dialog_strings(None).is_empty());
    }

    #[test]
    fn test_bgra_to_rgba_single_pixel() {
        // BGRA: B=10, G=20, R=30, A=255 → RGBA: R=30, G=20, B=10, A=255
        let bgra = vec![10, 20, 30, 255];
        let rgba = bgra_to_rgba(&bgra);
        assert_eq!(rgba, vec![30, 20, 10, 255]);
    }

    #[test]
    fn test_bgra_to_rgba_four_pixels_simd_path() {
        // Exactly 16 bytes (4 pixels) → triggers the SIMD path
        let bgra = vec![
            10, 20, 30, 255, // pixel 0: B=10, G=20, R=30
            0, 128, 255, 200, // pixel 1: B=0, G=128, R=255
            50, 50, 50, 128, // pixel 2: B=50, G=50, R=50
            255, 0, 0, 0, // pixel 3: B=255, G=0, R=0
        ];
        let rgba = bgra_to_rgba(&bgra);
        assert_eq!(
            rgba,
            vec![
                30, 20, 10, 255, // pixel 0: R=30, G=20, B=10
                255, 128, 0, 200, // pixel 1: R=255, G=128, B=0
                50, 50, 50, 128, // pixel 2: R=50, G=50, B=50
                0, 0, 255, 0, // pixel 3: R=0, G=0, B=255
            ]
        );
    }

    #[test]
    fn test_bgra_to_rgba_mixed_simd_and_remainder() {
        // 20 bytes = 4 pixels (SIMD) + 1 pixel (remainder)
        let bgra = vec![
            10, 20, 30, 255, 0, 128, 255, 200, 50, 50, 50, 128, 255, 0, 0, 0,
            // remainder pixel:
            100, 150, 200, 250,
        ];
        let rgba = bgra_to_rgba(&bgra);
        assert_eq!(rgba.len(), 20);
        // Check remainder pixel: BGRA(100,150,200,250) → RGBA(200,150,100,250)
        assert_eq!(&rgba[16..20], &[200, 150, 100, 250]);
    }

    #[test]
    fn test_bgra_to_rgba_empty() {
        let rgba = bgra_to_rgba(&[]);
        assert!(rgba.is_empty());
    }

    #[test]
    fn test_bgra_to_rgba_roundtrip() {
        // Converting BGRA→RGBA and then treating the result as BGRA and converting again
        // should yield the original data (since swapping R↔B is its own inverse).
        let original = vec![10, 20, 30, 255, 40, 50, 60, 128];
        let converted = bgra_to_rgba(&original);
        let roundtrip = bgra_to_rgba(&converted);
        assert_eq!(roundtrip, original);
    }
}
