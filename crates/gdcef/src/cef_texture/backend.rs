use adblock::lists::{FilterSet, ParseOptions};
use cef::{
    BrowserSettings, CefStringUtf16, ImplBrowser, ImplBrowserHost, ImplDictionaryValue, WindowInfo,
};
use cef_app::PhysicalSize;
use cef_app::ipc_contract::EXTRA_INFO_PRELOAD_SCRIPT;
use godot::classes::FileAccess;
use godot::classes::Image;
use godot::classes::file_access::ModeFlags;
use godot::classes::image::Format as ImageFormat;
use godot::classes::{AudioServer, DisplayServer, Engine, ImageTexture, Texture2Drd};
use godot::prelude::*;
use software_render::{DestBuffer, PopupBuffer, composite_popup};
use std::fs;
use std::rc::Rc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

use crate::accelerated_osr::{
    self, AcceleratedInitializationError, AcceleratedRenderState, PlatformAcceleratedRenderHandler,
};
use crate::browser::{App, BrowserState, PopupPolicyFlag, PopupStateQueue, RenderMode};
use crate::error::CefError;
use crate::utils::get_display_scale_factor;
use crate::{godot_protocol, webrender};

static SHARED_REQUEST_CONTEXT: Mutex<Option<cef::RequestContext>> = Mutex::new(None);

/// Shared browser creation inputs used by both `CefTexture` and `CefTexture2D`.
pub(crate) struct BackendCreateParams {
    pub logical_size: Vector2,
    pub dpi: f32,
    pub max_fps: i32,
    pub url: String,
    pub enable_accelerated_osr: bool,
    pub background_color: Color,
    pub popup_policy: i32,
    pub permission_policy: i32,
    pub dialog_policy: i32,
    pub download_signals: bool,
    pub preload_script: String,
    pub preload_script_path: String,
    pub software_target_texture: Option<Gd<ImageTexture>>,
    pub log_prefix: &'static str,
}

/// Bundles the pixel-level parameters shared by browser creation paths.
struct BrowserCreateParams {
    dpi: f32,
    pixel_width: i32,
    pixel_height: i32,
    url: String,
    preload_script: Option<String>,
    popup_policy: PopupPolicyFlag,
    permission_policy: i32,
    dialog_policy: i32,
    download_signals: bool,
}

fn color_to_cef_color(color: Color) -> u32 {
    let f = |c: f32| (c.clamp(0.0, 1.0) * 255.0) as u8;
    u32::from_be_bytes([f(color.a), f(color.r), f(color.g), f(color.b)])
}

fn build_adblock_engine(log_prefix: &str) -> Option<Rc<adblock::Engine>> {
    if !crate::settings::is_adblock_enabled() {
        return None;
    }

    let Some(rules_path) = crate::settings::get_adblock_rules_path() else {
        godot::global::godot_warn!(
            "[{}] Adblock is enabled, but adblock rules path setting is empty. Request filtering will be disabled.",
            log_prefix
        );
        return None;
    };

    let rules = match fs::read_to_string(&rules_path) {
        Ok(content) => content,
        Err(error) => {
            godot::global::godot_warn!(
                "[{}] Failed to read adblock rules file '{}': {}. Request filtering will be disabled.",
                log_prefix,
                rules_path.display().to_string(),
                error
            );
            return None;
        }
    };

    let mut filter_set = FilterSet::new(true);
    let _metadata = filter_set.add_filter_list(rules, ParseOptions::default());
    godot::global::godot_print!("[{}] Adblock filter list loaded.", log_prefix);
    Some(Rc::new(adblock::Engine::new_with_filter_set(filter_set)))
}

fn shared_request_context(log_prefix: &str) -> Result<cef::RequestContext, CefError> {
    let mut shared = match SHARED_REQUEST_CONTEXT.lock() {
        Ok(context) => context,
        Err(poisoned) => {
            godot::global::godot_warn!(
                "[{}] Shared request context mutex was poisoned; continuing with recovered state",
                log_prefix
            );
            poisoned.into_inner()
        }
    };

    if let Some(context) = shared.as_ref() {
        return Ok(context.clone());
    }

    let mut handler = webrender::RequestContextHandlerImpl::build(
        webrender::OsrRequestContextHandler::new(build_adblock_engine(log_prefix)),
    );
    let mut global_context = cef::request_context_get_global_context().ok_or_else(|| {
        CefError::BrowserCreationFailed("failed to get global request context".to_string())
    })?;
    // Share the global CefBrowserContext itself. Recreating a context from the
    // same cache path can produce a separate wrapper whose scheme handlers are
    // not used by requests associated with the global Chromium Profile.
    let mut context = cef::request_context_cef_create_context_shared(
        Some(&mut global_context),
        Some(&mut handler),
    )
    .ok_or_else(|| {
        CefError::BrowserCreationFailed("failed to create shared request context".to_string())
    })?;

    godot_protocol::register_res_scheme_handler_on_context(&mut context);
    godot_protocol::register_user_scheme_handler_on_context(&mut context);
    *shared = Some(context.clone());
    Ok(context)
}

pub(crate) fn should_use_accelerated_osr(enable_accelerated_osr: bool, log_prefix: &str) -> bool {
    if !enable_accelerated_osr {
        godot::global::godot_print!(
            "[{}] Accelerated OSR disabled by `enable_accelerated_osr = false`; using software rendering",
            log_prefix
        );
        return false;
    }

    let (supported, reason) = accelerated_osr::accelerated_osr_support_diagnostic();
    if !supported {
        godot::global::godot_warn!(
            "[{}] Accelerated OSR unavailable: {}. Falling back to software rendering.",
            log_prefix,
            reason
        );
    }
    supported
}

fn resolve_preload_script(script: &str, path: &str) -> Result<Option<String>, CefError> {
    if !script.is_empty() && !path.is_empty() {
        return Err(CefError::ConflictingPreload);
    }

    if !script.is_empty() {
        return Ok(Some(script.to_string()));
    }

    if path.is_empty() {
        return Ok(None);
    }

    let gstring_path = GString::from(path);
    let Some(mut file) = FileAccess::open(&gstring_path, ModeFlags::READ) else {
        return Err(CefError::BrowserCreationFailed(format!(
            "failed to open preload_script_path '{}'",
            path
        )));
    };

    let file_size = file.get_length();
    if file_size > i64::MAX as u64 {
        return Err(CefError::BrowserCreationFailed(format!(
            "preload_script_path '{}' is too large",
            path
        )));
    }

    let bytes = file.get_buffer(file_size as i64);
    String::from_utf8(bytes.to_vec()).map(Some).map_err(|err| {
        CefError::BrowserCreationFailed(format!(
            "preload_script_path '{}' is not valid UTF-8: {}",
            path, err
        ))
    })
}

fn build_browser_extra_info(
    preload_script: Option<&str>,
) -> Result<cef::DictionaryValue, CefError> {
    let Some(extra_info) = cef::dictionary_value_create() else {
        return Err(CefError::BrowserCreationFailed(
            "failed to create preload extra_info dictionary".into(),
        ));
    };

    let key: CefStringUtf16 = EXTRA_INFO_PRELOAD_SCRIPT.into();
    let value: CefStringUtf16 = preload_script.unwrap_or("").into();
    if extra_info.set_string(Some(&key), Some(&value)) == 0 {
        return Err(CefError::BrowserCreationFailed(
            "failed to write preload script to extra_info".into(),
        ));
    }

    Ok(extra_info)
}

pub(crate) fn get_max_fps() -> i32 {
    let setting_fps = crate::settings::get_max_frame_rate();
    if setting_fps > 0 {
        return setting_fps;
    }

    let engine_cap_fps = Engine::singleton().get_max_fps();
    let screen_cap_fps = DisplayServer::singleton().screen_get_refresh_rate().round() as i32;
    if engine_cap_fps > 0 {
        engine_cap_fps
    } else if screen_cap_fps > 0 {
        screen_cap_fps
    } else {
        60
    }
}

pub(crate) fn handle_max_fps_change(app: &App, last_max_fps: &mut i32, max_fps: i32) {
    if max_fps == *last_max_fps {
        return;
    }
    *last_max_fps = max_fps;
    if let Some(host) = app.host() {
        host.set_windowless_frame_rate(max_fps);
    }
}

pub(crate) fn handle_size_change(
    app: &App,
    last_size: &mut Vector2,
    last_dpi: &mut f32,
    logical_size: Vector2,
    current_dpi: f32,
) -> bool {
    if logical_size.x <= 0.0 || logical_size.y <= 0.0 {
        return false;
    }

    let size_diff = (logical_size - *last_size).abs();
    let dpi_diff = (current_dpi - *last_dpi).abs();
    if size_diff.x < 1e-6 && size_diff.y < 1e-6 && dpi_diff < 1e-6 {
        return false;
    }

    let pixel_width = logical_size.x * current_dpi;
    let pixel_height = logical_size.y * current_dpi;

    if let Some(state) = app.state.as_ref() {
        if let Ok(mut size) = state.render_size.lock() {
            size.width = pixel_width;
            size.height = pixel_height;
        }

        if let Ok(mut dpi) = state.device_scale_factor.lock() {
            *dpi = current_dpi;
        }
    }

    if let Some(host) = app.host() {
        host.notify_screen_info_changed();
        host.was_resized();
    }

    *last_size = logical_size;
    *last_dpi = current_dpi;
    true
}

pub(crate) fn set_browser_hidden(app: &mut App, hidden: bool) {
    if app.browser_hidden == hidden {
        return;
    }
    app.browser_hidden = hidden;
    if let Some(host) = app.host() {
        host.was_hidden(hidden as _);
        if !hidden {
            host.invalidate(cef::PaintElementType::VIEW);
        }
    }
}

pub(crate) fn request_external_begin_frame(app: &App) {
    if !app.browser_hidden
        && let Some(host) = app.host()
    {
        host.send_external_begin_frame();
    }
}

/// Called from pre-draw only after all main-thread Texture2DRD bindings have
/// been updated. This orders display replacement before old-pool retirement.
pub(crate) fn queue_texture_publication(app: &App) {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    if let Some(state) = &app.state
        && let RenderMode::Accelerated { render_state, .. } = &state.render_mode
    {
        AcceleratedRenderState::queue_frame(render_state);
        let pending = render_state
            .lock()
            .map(|state| state.pending_repaints())
            .unwrap_or(0);
        // Calling CEF can cause another paint. Release render state first, and
        // keep requests pending across bootstrap/exhaustion until capture wins.
        if !app.browser_hidden
            && pending != 0
            && let Some(host) = state.browser.host()
        {
            if pending & accelerated_osr::REPAINT_VIEW != 0 {
                host.invalidate(cef::PaintElementType::VIEW);
            }
            if pending & accelerated_osr::REPAINT_POPUP != 0 {
                host.invalidate(cef::PaintElementType::POPUP);
            }
        }
    }
}

pub(crate) fn apply_popup_policy(app: &App, policy: i32) {
    if let Some(state) = app.state.as_ref() {
        state.popup_policy.store(policy, Ordering::Relaxed);
    }
}

/// Updates the primary browser texture for both software and accelerated modes.
///
/// Returns a replacement accelerated texture when a resize occurs. `CefTexture`
/// uses this to update its `TextureRect` texture binding immediately.
pub(crate) fn update_primary_texture(
    state: &mut BrowserState,
    _log_prefix: &str,
) -> Option<Gd<Texture2Drd>> {
    if let RenderMode::Software {
        frame_buffer,
        texture,
    } = &mut state.render_mode
    {
        let Ok(mut fb) = frame_buffer.lock() else {
            return None;
        };

        let popup_metadata = state.popup_state.lock().ok().and_then(|popup| {
            if popup.visible && !popup.buffer.is_empty() {
                Some((
                    popup.width,
                    popup.height,
                    popup.rect.x,
                    popup.rect.y,
                    popup.dirty,
                ))
            } else {
                None
            }
        });

        let popup_dirty = popup_metadata
            .as_ref()
            .is_some_and(|(_, _, _, _, dirty)| *dirty);

        if !fb.dirty && !popup_dirty {
            return None;
        }

        if fb.data.is_empty() {
            return None;
        }

        let width = fb.width as i32;
        let height = fb.height as i32;
        let display_scale = get_display_scale_factor();

        let final_data =
            if let Some((popup_width, popup_height, popup_x, popup_y, _)) = popup_metadata {
                let popup_buffer = state
                    .popup_state
                    .lock()
                    .ok()
                    .map(|popup| popup.buffer.clone());

                if let Some(popup_buffer) = popup_buffer {
                    let mut composited = fb.data.clone();
                    let scaled_x = (popup_x as f32 * display_scale) as i32;
                    let scaled_y = (popup_y as f32 * display_scale) as i32;
                    composite_popup(
                        &mut DestBuffer {
                            data: &mut composited,
                            width: fb.width,
                            height: fb.height,
                        },
                        &PopupBuffer {
                            data: &popup_buffer,
                            width: popup_width,
                            height: popup_height,
                            x: scaled_x,
                            y: scaled_y,
                        },
                    );
                    if let Ok(mut popup) = state.popup_state.lock() {
                        popup.mark_clean();
                    }
                    composited
                } else {
                    fb.data.clone()
                }
            } else {
                fb.data.clone()
            };

        let byte_array = PackedByteArray::from(final_data.as_slice());
        let image: Option<Gd<Image>> =
            Image::create_from_data(width, height, false, ImageFormat::RGBA8, &byte_array);
        if let Some(image) = image {
            texture.set_image(&image);
        }

        fb.mark_clean();
        return None;
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    if let RenderMode::Accelerated {
        render_state,
        texture_2d_rd,
    } = &mut state.render_mode
    {
        let rid = match render_state.lock() {
            Ok(state) => state.dst_rd_rid,
            Err(_) => return None,
        };
        let replacement = if rid.is_valid() && texture_2d_rd.get_texture_rd_rid() != rid {
            // All retained references must leave the old RD resource before its
            // publication generation can retire. Keep the wrapper stable across
            // resizes, just as the standalone CefTexture2D resource does.
            texture_2d_rd.set_texture_rd_rid(rid);
            Some(texture_2d_rd.clone())
        } else {
            None
        };
        if let Ok(mut state) = render_state.lock() {
            state.acknowledge_view(rid);
        }
        return replacement;
    }

    None
}

pub(crate) fn try_create_browser(
    app: &mut App,
    params: &BackendCreateParams,
) -> Result<(), CefError> {
    if app.state.is_some() {
        return Ok(());
    }

    if params.logical_size.x <= 0.0 || params.logical_size.y <= 0.0 {
        return Err(CefError::InvalidSize {
            width: params.logical_size.x,
            height: params.logical_size.y,
        });
    }

    let pixel_width = (params.logical_size.x * params.dpi) as i32;
    let pixel_height = (params.logical_size.y * params.dpi) as i32;
    let use_accelerated =
        should_use_accelerated_osr(params.enable_accelerated_osr, params.log_prefix);

    let popup_policy: PopupPolicyFlag = Arc::new(AtomicI32::new(params.popup_policy));
    let permission_policy = crate::settings::resolve_permission_policy(params.permission_policy);

    let window_info = WindowInfo {
        bounds: cef::Rect {
            x: 0,
            y: 0,
            width: pixel_width,
            height: pixel_height,
        },
        windowless_rendering_enabled: true as _,
        shared_texture_enabled: use_accelerated as _,
        external_begin_frame_enabled: true as _,
        ..Default::default()
    };

    let browser_settings = BrowserSettings {
        windowless_frame_rate: params.max_fps,
        background_color: color_to_cef_color(params.background_color),
        ..Default::default()
    };

    let preload_script =
        resolve_preload_script(&params.preload_script, &params.preload_script_path)?;
    let mut context = Some(shared_request_context(params.log_prefix)?);
    let create_params = BrowserCreateParams {
        dpi: params.dpi,
        pixel_width,
        pixel_height,
        url: params.url.clone(),
        preload_script,
        popup_policy,
        permission_policy,
        dialog_policy: params.dialog_policy,
        download_signals: params.download_signals,
    };

    if use_accelerated {
        create_accelerated_browser(
            app,
            &window_info,
            &browser_settings,
            context.as_mut(),
            create_params,
            params.software_target_texture.clone(),
            params.log_prefix,
        )?;
    } else {
        create_software_browser(
            app,
            &browser_settings,
            context.as_mut(),
            create_params,
            params.software_target_texture.clone(),
            params.log_prefix,
        )?;
    }

    // Set initial visibility after creation, including browsers whose owner
    // was hidden before its first main-loop tick. The CEF pump remains active.
    if app.browser_hidden
        && let Some(host) = app.host()
    {
        host.was_hidden(true as _);
    }
    Ok(())
}

pub(crate) fn cleanup_runtime(app: &mut App, popup_texture_2d_rd: Option<&mut Gd<Texture2Drd>>) {
    if app.state.is_none() {
        app.mark_browser_closed();
        app.release_cef_if_retained();
        return;
    }
    app.mark_browser_closing();
    if let Some(state) = &app.state {
        if let Ok(mut drag) = state.source_drag.lock() {
            drag.enabled = false;
        }
        state.finish_source_drag(None, None, 0);
    }

    if let Some(state) = &app.state {
        state.permissions.close("browser_closed");
        state.dialogs.close("browser_closed");
        state.downloads.close();
    }

    if let Some(state) = &app.state
        && let Some(audio) = &state.audio
    {
        audio.shutdown_flag.store(true, Ordering::Relaxed);
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    if let Some(state) = &mut app.state
        && let RenderMode::Accelerated {
            render_state,
            texture_2d_rd,
        } = &mut state.render_mode
    {
        texture_2d_rd.set_texture_rd_rid(Rid::Invalid);
        if let Some(popup_texture_2d_rd) = popup_texture_2d_rd {
            popup_texture_2d_rd.set_texture_rd_rid(Rid::Invalid);
        }
        AcceleratedRenderState::shutdown(render_state);
    }

    if let Some(state) = app.state.take()
        && let Some(host) = state.browser.host()
    {
        host.close_browser(true as _);
    }

    app.clear_runtime_state();
    app.mark_browser_closed();
    app.release_cef_if_retained();
}

fn create_software_browser(
    app: &mut App,
    browser_settings: &BrowserSettings,
    context: Option<&mut cef::RequestContext>,
    params: BrowserCreateParams,
    software_target_texture: Option<Gd<ImageTexture>>,
    log_prefix: &str,
) -> Result<(), CefError> {
    let BrowserCreateParams {
        dpi,
        pixel_width,
        pixel_height,
        url,
        preload_script,
        popup_policy,
        permission_policy,
        dialog_policy,
        download_signals,
    } = params;
    godot::global::godot_print!(
        "[{}] Creating browser in software rendering mode",
        log_prefix
    );
    let window_info = WindowInfo {
        bounds: cef::Rect {
            x: 0,
            y: 0,
            width: pixel_width,
            height: pixel_height,
        },
        windowless_rendering_enabled: true as _,
        shared_texture_enabled: false as _,
        external_begin_frame_enabled: true as _,
        ..Default::default()
    };

    let render_handler = cef_app::OsrRenderHandler::new(
        dpi,
        PhysicalSize::new(pixel_width as f32, pixel_height as f32),
    );
    let frame_buffer = render_handler.get_frame_buffer();
    let render_size = render_handler.get_size();
    let device_scale_factor = render_handler.get_device_scale_factor();
    let cursor_type = render_handler.get_cursor_type();
    let popup_state: PopupStateQueue = render_handler.get_popup_state();
    let sample_rate = AudioServer::singleton().get_mix_rate();
    let enable_audio_capture = crate::settings::is_audio_capture_enabled();
    let queues = webrender::ClientQueues::new(
        sample_rate,
        enable_audio_capture,
        permission_policy,
        dialog_policy,
        download_signals,
    );

    let mut texture = software_target_texture.unwrap_or_else(ImageTexture::new_gd);
    // Avoid Godot's magenta placeholder while waiting for the first CEF paint.
    let initial_bytes =
        vec![0u8; (pixel_width.max(1) as usize) * (pixel_height.max(1) as usize) * 4];
    let initial_byte_array = PackedByteArray::from(initial_bytes.as_slice());
    if let Some(initial_image) = Image::create_from_data(
        pixel_width.max(1),
        pixel_height.max(1),
        false,
        ImageFormat::RGBA8,
        &initial_byte_array,
    ) {
        texture.set_image(&initial_image);
    }

    let cef_render_handler = webrender::SoftwareOsrHandler::build(
        render_handler,
        queues.event_queues.clone(),
        queues.source_drag.clone(),
    );
    let mut client = webrender::CefClientImpl::build(
        cef_render_handler,
        cursor_type.clone(),
        queues.clone(),
        popup_policy.clone(),
    );
    let mut extra_info = build_browser_extra_info(preload_script.as_deref())?;
    let cef_url: CefStringUtf16 = url.as_str().into();

    let browser = cef::browser_host_create_browser_sync(
        Some(&window_info),
        Some(&mut client),
        Some(&cef_url),
        Some(browser_settings),
        Some(&mut extra_info),
        context,
    )
    .ok_or_else(|| {
        queues.permissions.close("browser_closed");
        queues.dialogs.close("browser_closed");
        queues.downloads.close();
        CefError::BrowserCreationFailed("browser_host_create_browser_sync returned None".into())
    })?;

    let event_queues = queues.event_queues.clone();
    let source_drag = queues.source_drag.clone();
    let permissions = queues.permissions.clone();
    let dialogs = queues.dialogs.clone();
    let downloads = queues.downloads.clone();
    app.state = Some(BrowserState {
        browser,
        render_mode: RenderMode::Software {
            frame_buffer,
            texture,
        },
        render_size,
        device_scale_factor,
        cursor_type,
        popup_state,
        event_queues,
        audio: queues.into_audio_state(),
        source_drag,
        popup_policy,
        permissions,
        dialogs,
        downloads,
    });

    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn create_accelerated_browser(
    app: &mut App,
    window_info: &WindowInfo,
    browser_settings: &BrowserSettings,
    context: Option<&mut cef::RequestContext>,
    params: BrowserCreateParams,
    software_target_texture: Option<Gd<ImageTexture>>,
    log_prefix: &str,
) -> Result<(), CefError> {
    godot::global::godot_print!(
        "[{}] Creating browser in accelerated rendering mode",
        log_prefix
    );
    let mut extra_info = build_browser_extra_info(params.preload_script.as_deref())?;
    let render_state = match AcceleratedRenderState::create(
        params.pixel_width as u32,
        params.pixel_height as u32,
    ) {
        Ok(state) => state,
        Err(AcceleratedInitializationError::Importer(error)) => {
            godot::global::godot_warn!(
                "[{}] Failed to create GPU texture importer ({}), falling back to software rendering",
                log_prefix,
                error
            );
            return create_software_browser(
                app,
                browser_settings,
                context,
                params,
                software_target_texture,
                log_prefix,
            );
        }
        Err(AcceleratedInitializationError::Resources(error)) => {
            return Err(CefError::GpuDeviceError(error));
        }
    };
    let BrowserCreateParams {
        dpi,
        pixel_width,
        pixel_height,
        url,
        preload_script: _,
        popup_policy,
        permission_policy,
        dialog_policy,
        download_signals,
    } = params;

    let rd_texture_rid = render_state
        .lock()
        .map_err(|_| CefError::GpuDeviceError("Snapshot state lock poisoned".into()))?
        .dst_rd_rid;
    let mut texture_2d_rd = Texture2Drd::new_gd();
    texture_2d_rd.set_texture_rd_rid(rd_texture_rid);
    let mut render_handler = PlatformAcceleratedRenderHandler::new(
        dpi,
        PhysicalSize::new(pixel_width as f32, pixel_height as f32),
    );
    render_handler.set_render_state(render_state.clone());

    let render_size = render_handler.get_size();
    let device_scale_factor = render_handler.get_device_scale_factor();
    let cursor_type = render_handler.get_cursor_type();
    let popup_state: PopupStateQueue = render_handler.get_popup_state();
    let sample_rate = AudioServer::singleton().get_mix_rate();
    let enable_audio_capture = crate::settings::is_audio_capture_enabled();
    let queues = webrender::ClientQueues::new(
        sample_rate,
        enable_audio_capture,
        permission_policy,
        dialog_policy,
        download_signals,
    );

    let cef_render_handler = webrender::AcceleratedOsrHandler::build(
        render_handler,
        queues.event_queues.clone(),
        queues.source_drag.clone(),
    );
    let mut client = webrender::CefClientImpl::build(
        cef_render_handler,
        cursor_type.clone(),
        queues.clone(),
        popup_policy.clone(),
    );

    let cef_url: CefStringUtf16 = url.as_str().into();

    let browser = match cef::browser_host_create_browser_sync(
        Some(window_info),
        Some(&mut client),
        Some(&cef_url),
        Some(browser_settings),
        Some(&mut extra_info),
        context,
    ) {
        Some(browser) => browser,
        None => {
            queues.permissions.close("browser_closed");
            queues.dialogs.close("browser_closed");
            queues.downloads.close();
            texture_2d_rd.set_texture_rd_rid(Rid::Invalid);
            AcceleratedRenderState::shutdown(&render_state);
            return Err(CefError::BrowserCreationFailed(
                "browser_host_create_browser_sync returned None (accelerated)".into(),
            ));
        }
    };

    let event_queues = queues.event_queues.clone();
    let source_drag = queues.source_drag.clone();
    let permissions = queues.permissions.clone();
    let dialogs = queues.dialogs.clone();
    let downloads = queues.downloads.clone();
    app.state = Some(BrowserState {
        browser,
        render_mode: RenderMode::Accelerated {
            render_state,
            texture_2d_rd,
        },
        render_size,
        device_scale_factor,
        cursor_type,
        popup_state,
        event_queues,
        audio: queues.into_audio_state(),
        source_drag,
        popup_policy,
        permissions,
        dialogs,
        downloads,
    });
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn create_accelerated_browser(
    app: &mut App,
    _window_info: &WindowInfo,
    browser_settings: &BrowserSettings,
    context: Option<&mut cef::RequestContext>,
    params: BrowserCreateParams,
    software_target_texture: Option<Gd<ImageTexture>>,
    log_prefix: &str,
) -> Result<(), CefError> {
    create_software_browser(
        app,
        browser_settings,
        context,
        params,
        software_target_texture,
        log_prefix,
    )
}

#[cfg(test)]
mod tests {
    use super::color_to_cef_color;
    use godot::prelude::Color;

    #[test]
    fn color_to_cef_color_packs_argb_in_big_endian_order() {
        let color = Color::from_rgba(0.1, 0.2, 0.3, 0.4);

        // 0.1,0.2,0.3,0.4 map to 25,51,76,102 with truncating conversion.
        assert_eq!(
            color_to_cef_color(color),
            u32::from_be_bytes([102, 25, 51, 76])
        );
    }

    #[test]
    fn color_to_cef_color_clamps_components_to_zero_through_one() {
        let color = Color::from_rgba(-1.0, 2.0, 0.25, 1.5);

        assert_eq!(
            color_to_cef_color(color),
            u32::from_be_bytes([255, 0, 255, 63])
        );
    }
}
