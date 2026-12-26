//! One browser session per Godot owner. Only the owner schedules frames and owns UI.
pub(crate) mod backend;
mod commands;

use crate::{browser::App, cef_init};
use cef::{ImplBrowser, ImplFrame};
use godot::prelude::*;
use std::collections::HashMap;

pub(crate) struct BrowserSession {
    app: App,
    last_size: Vector2,
    last_dpi: f32,
    last_max_fps: i32,
    runtime_enabled: bool,
    last_find_query: GString,
    last_find_match_case: bool,
    touch_id_map: HashMap<i32, i32>,
    next_touch_id: i32,
}

impl BrowserSession {
    pub(crate) fn new(runtime_enabled: bool) -> Self {
        Self {
            app: App::default(),
            last_size: Vector2::ZERO,
            last_dpi: 1.0,
            last_max_fps: 0,
            runtime_enabled,
            last_find_query: GString::new(),
            last_find_match_case: false,
            touch_id_map: HashMap::new(),
            next_touch_id: 0,
        }
    }

    pub(crate) fn app(&self) -> &App {
        &self.app
    }

    pub(crate) fn app_mut(&mut self) -> &mut App {
        &mut self.app
    }

    pub(crate) fn runtime_enabled(&self) -> bool {
        self.runtime_enabled
    }

    pub(crate) fn set_url(&self, url: GString) {
        if let Some(state) = self.app.state.as_ref()
            && let Some(frame) = state.browser.main_frame()
        {
            let url_str: cef::CefStringUtf16 = url.to_string().as_str().into();
            frame.load_url(Some(&url_str));
        }
    }

    pub(crate) fn get_live_url_or(&self, fallback: &GString) -> GString {
        if let Some(state) = self.app.state.as_ref()
            && let Some(frame) = state.browser.main_frame()
        {
            let frame_url = frame.url();
            let url_string = cef::CefStringUtf16::from(&frame_url).to_string();
            return GString::from(url_string.as_str());
        }
        fallback.clone()
    }

    pub(crate) fn apply_popup_policy(&self, policy: i32) {
        backend::apply_popup_policy(&self.app, policy);
    }

    /// Permanently disables this runtime. Existing hooks still exist until the
    /// owner disconnects them, but browser creation and ticking stop.
    pub(crate) fn shutdown(&mut self) {
        self.runtime_enabled = false;
    }

    pub(crate) fn apply_permission_policy(&self, policy: i32) {
        if let Some(state) = self.app.state.as_ref() {
            state
                .permissions
                .set_policy(crate::settings::resolve_permission_policy(policy));
        }
    }

    /// Returns true only on the transition to Running. Retain exactly once per
    /// attempt, and balance it here on failure or in cleanup on success.
    pub(crate) fn try_create_browser(&mut self, params: backend::BackendCreateParams) -> bool {
        if !self.runtime_enabled || params.logical_size.x <= 0.0 || params.logical_size.y <= 0.0 {
            return false;
        }
        match self.app.begin_browser_create(cef_init::cef_retain) {
            Ok(true) => {}
            Ok(false) => return false,
            Err(e) => {
                self.app.creation_failed(&e);
                godot::global::godot_error!("[{}] {}", params.log_prefix, e);
                return false;
            }
        }
        if let Err(e) = backend::try_create_browser(&mut self.app, &params) {
            self.app.creation_failed(&e);
            godot::global::godot_error!("[{}] {}", params.log_prefix, e);
            return false;
        }
        self.app.mark_browser_running();
        self.last_size = params.logical_size;
        self.last_dpi = params.dpi;
        self.last_max_fps = params.max_fps;
        true
    }

    pub(crate) fn handle_max_fps_change(&mut self) {
        let max_fps = backend::get_max_fps();
        backend::handle_max_fps_change(&self.app, &mut self.last_max_fps, max_fps);
    }

    pub(crate) fn handle_size_change(&mut self, logical_size: Vector2, dpi: f32) -> bool {
        backend::handle_size_change(
            &self.app,
            &mut self.last_size,
            &mut self.last_dpi,
            logical_size,
            dpi,
        )
    }

    pub(crate) fn update_primary_texture(
        &mut self,
        log_prefix: &str,
    ) -> Option<Gd<godot::classes::Texture2Drd>> {
        let Some(state) = &mut self.app.state else {
            return None;
        };
        backend::update_primary_texture(state, log_prefix)
    }

    pub(crate) fn request_external_begin_frame(&self) {
        backend::request_external_begin_frame(&self.app);
    }

    pub(crate) fn cleanup_runtime(
        &mut self,
        popup_texture_2d_rd: Option<&mut Gd<godot::classes::Texture2Drd>>,
    ) {
        backend::cleanup_runtime(&mut self.app, popup_texture_2d_rd);
    }

    pub(crate) fn drain_event_queues(&self, log_prefix: &str) -> crate::browser::EventQueues {
        let Some(event_queues) = self.app.state.as_ref().map(|state| &state.event_queues) else {
            return Default::default();
        };

        let Ok(mut queues) = event_queues.lock() else {
            godot::global::godot_warn!(
                "[{}] Failed to lock event queues while draining events",
                log_prefix
            );
            return Default::default();
        };

        std::mem::take(&mut *queues)
    }
}
