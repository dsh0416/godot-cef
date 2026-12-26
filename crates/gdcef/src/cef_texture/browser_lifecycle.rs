use super::CefTexture;
use crate::browser::LifecycleState;
use crate::browser_session::backend;
use godot::prelude::*;

impl CefTexture {
    fn log_cleanup_state_violations(&self) {
        if self.with_app(|app| app.state.is_some()) {
            godot::global::godot_warn!(
                "[CefTexture] Cleanup invariant violation: runtime state not fully cleared"
            );
        }
        let lifecycle_state = self.with_app(|app| app.lifecycle_state());
        if !matches!(lifecycle_state, LifecycleState::Closed) {
            godot::global::godot_warn!(
                "[CefTexture] Cleanup invariant violation: unexpected lifecycle state {:?}",
                lifecycle_state
            );
        }
    }

    pub(super) fn cleanup_instance(&mut self) {
        self.base_mut().set_visible(false);
        self.runtime.shutdown();
        self.runtime
            .cleanup_runtime(self.popup_texture_2d_rd.as_mut());

        self.ime_active = false;
        self.ime_proxy = None;
        self.focus_state = Default::default();
        self.focus_reconcile_pending = false;
        self.pointer_state = Default::default();

        if let Some(mut overlay) = self.popup_overlay.take() {
            overlay.queue_free();
        }
        self.popup_texture = None;

        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        {
            self.popup_texture_2d_rd = None;
        }

        self.log_cleanup_state_violations();
    }

    pub(super) fn create_browser(&mut self) {
        self.reconcile_browser_visibility();
        let logical_size = self.base().get_size();
        let dpi = self.get_pixel_scale_factor();
        let max_fps = self.get_max_fps();
        let params = backend::BackendCreateParams {
            logical_size,
            dpi,
            max_fps,
            url: self.url.to_string(),
            enable_accelerated_osr: self.enable_accelerated_osr,
            background_color: self.background_color,
            popup_policy: self.popup_policy,
            permission_policy: self.permission_policy,
            dialog_policy: self.dialog_policy,
            download_signals: true,
            preload_script: self.preload_script.to_string(),
            preload_script_path: self.preload_script_path.to_string(),
            software_target_texture: None,
            log_prefix: "CefTexture",
        };
        if !self.runtime.try_create_browser(params) {
            return;
        }
        self.focus_state.invalidate_host_focus();
        if let Some(texture) =
            self.with_app(|app| app.state.as_ref().map(|s| s.render_mode.texture_2d()))
        {
            self.base_mut().set_texture(&texture);
        }
    }
}
