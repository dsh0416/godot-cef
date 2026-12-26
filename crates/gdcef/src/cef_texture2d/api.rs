#[godot_api]
impl CefTexture2D {
    #[signal]
    fn popup_requested(url: GString, disposition: i32, user_gesture: bool);

    #[signal]
    fn tooltip_changed(text: GString);

    #[signal]
    fn fullscreen_changed(fullscreen: bool);

    #[signal]
    fn loading_progress_changed(progress: f64);

    #[signal]
    fn status_message_changed(message: GString);

    #[signal]
    fn favicon_urls_changed(urls: PackedStringArray);

    #[func]
    pub fn get_browser_hidden(&self) -> bool {
        self.browser_hidden
    }

    #[func]
    pub fn set_browser_hidden(&mut self, hidden: bool) {
        self.browser_hidden = hidden;
        backend::set_browser_hidden(self.runtime.app_mut(), hidden);
    }

    #[func]
    pub fn is_browser_hidden(&self) -> bool {
        self.browser_hidden
    }

    #[signal]
    fn file_dialog_requested(info: Gd<crate::dialog_info::FileDialogRequestInfo>);

    #[signal]
    fn js_dialog_requested(info: Gd<crate::dialog_info::JsDialogRequestInfo>);

    #[signal]
    fn dialog_request_finished(request_id: i64, result: GString);

    fn dialog_controller(&self) -> Option<crate::dialogs::DialogController> {
        self.runtime
            .app()
            .state
            .as_ref()
            .map(|state| state.dialogs.clone())
    }

    #[func]
    pub fn get_dialog_policy(&self) -> i32 {
        self.dialog_policy
    }

    #[func]
    pub fn set_dialog_policy(&mut self, policy: i32) {
        self.dialog_policy = policy.clamp(0, 2);
        if let Some(controller) = self.dialog_controller() {
            controller.set_policy(self.dialog_policy);
        }
    }

    #[func]
    pub fn continue_file_dialog(&self, request_id: i64, file_paths: PackedStringArray) -> bool {
        self.dialog_controller().is_some_and(|controller| {
            controller.resolve_file(
                request_id,
                file_paths
                    .as_slice()
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
            )
        })
    }

    #[func]
    pub fn cancel_file_dialog(&self, request_id: i64) -> bool {
        self.dialog_controller()
            .is_some_and(|controller| controller.cancel_file(request_id))
    }

    #[func]
    pub fn continue_js_dialog(&self, request_id: i64, accepted: bool, user_input: GString) -> bool {
        self.dialog_controller().is_some_and(|controller| {
            controller.resolve_js(request_id, accepted, user_input.to_string())
        })
    }

    #[func]
    pub fn cancel_js_dialog(&self, request_id: i64) -> bool {
        self.dialog_controller()
            .is_some_and(|controller| controller.cancel_js(request_id))
    }

    #[func]
    pub fn is_dialog_pending(&self, request_id: i64) -> bool {
        self.dialog_controller()
            .is_some_and(|controller| controller.is_pending(request_id))
    }

    #[signal]
    fn permission_requested(permission_type: GString, url: GString, request_id: i64);

    #[signal]
    fn permission_request_finished(request_id: i64, result: GString);

    #[func]
    pub fn grant_permission(&self, request_id: i64) -> bool {
        self.runtime
            .app()
            .state
            .as_ref()
            .is_some_and(|state| state.permissions.resolve(request_id, true))
    }

    #[func]
    pub fn deny_permission(&self, request_id: i64) -> bool {
        self.runtime
            .app()
            .state
            .as_ref()
            .is_some_and(|state| state.permissions.resolve(request_id, false))
    }

    #[func]
    pub fn is_permission_pending(&self, request_id: i64) -> bool {
        self.runtime
            .app()
            .state
            .as_ref()
            .is_some_and(|state| state.permissions.is_pending(request_id))
    }

    /// Read the profile's content setting; this is not a device-access check.
    #[func]
    pub fn get_permission_setting(
        &self,
        permission_type: GString,
        requesting_url: GString,
        top_level_url: GString,
    ) -> GString {
        crate::permission_query::query(
            self.runtime.app(),
            &permission_type.to_string(),
            &requesting_url.to_string(),
            &top_level_url.to_string(),
        )
        .into()
    }

    #[func]
    pub fn get_permission_policy(&self) -> i32 {
        self.permission_policy
    }

    #[func]
    pub fn set_permission_policy(&mut self, policy: i32) {
        self.permission_policy = policy.clamp(-1, 2);
        self.runtime.apply_permission_policy(self.permission_policy);
    }

    #[func]
    pub fn get_enable_accelerated_osr(&self) -> bool {
        self.enable_accelerated_osr
    }

    #[func]
    pub fn set_enable_accelerated_osr(&mut self, enabled: bool) {
        self.enable_accelerated_osr = enabled;
    }

    #[func]
    pub fn get_background_color(&self) -> Color {
        self.background_color
    }

    #[func]
    pub fn set_background_color(&mut self, color: Color) {
        self.background_color = color;
    }

    #[func]
    fn _connect_runtime_hooks(&mut self) {
        self.connect_runtime_hooks();
    }

    #[func]
    fn _on_process_frame(&mut self) {
        self.tick();
    }

    #[func]
    fn _on_frame_pre_draw(&mut self) {
        if self.runtime.runtime_enabled() {
            self.update_texture();
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            if self
                .runtime
                .app()
                .state
                .as_ref()
                .is_some_and(|state| matches!(state.render_mode, RenderMode::Accelerated { .. }))
            {
                // Queue publication before asking CEF for its next accelerated
                // frame. The signal itself does not imply GPU completion.
                self.runtime.request_external_begin_frame();
            }
        }
    }

    #[func]
    pub(crate) fn set_url_property(&mut self, url: GString) {
        self.url = url.clone();
        self.runtime.set_url(url);
    }

    #[func]
    pub(crate) fn get_url_property(&self) -> GString {
        self.runtime.get_live_url_or(&self.url)
    }

    #[func]
    pub(crate) fn get_popup_policy(&self) -> i32 {
        self.popup_policy
    }

    #[func]
    pub(crate) fn set_popup_policy(&mut self, policy: i32) {
        self.popup_policy = policy;
        self.runtime.apply_popup_policy(policy);
    }

    #[func]
    pub(crate) fn get_preload_script(&self) -> GString {
        self.preload_script.clone()
    }

    #[func]
    pub(crate) fn set_preload_script(&mut self, script: GString) {
        if self.preload_script != script {
            self.preload_script = script;
            self.runtime.app_mut().reset_creation_retry();
        }
    }

    #[func]
    pub(crate) fn get_preload_script_path(&self) -> GString {
        self.preload_script_path.clone()
    }

    #[func]
    pub(crate) fn set_preload_script_path(&mut self, path: GString) {
        if self.preload_script_path != path {
            self.preload_script_path = path;
            self.runtime.app_mut().reset_creation_retry();
        }
    }

    #[func]
    pub(crate) fn get_texture_size_property(&self) -> Vector2i {
        self.texture_size
    }

    #[func]
    pub(crate) fn set_texture_size_property(&mut self, size: Vector2i) {
        let clamped = Vector2i::new(size.x.max(1), size.y.max(1));
        if clamped == self.texture_size {
            return;
        }

        self.texture_size = clamped;
        let logical_size = self.logical_size();
        let dpi = self.get_dpi();
        self.runtime.handle_size_change(logical_size, dpi);
        self.base_mut().emit_changed();
    }

    #[func]
    pub fn shutdown(&mut self) {
        let event_queues = self
            .runtime
            .app()
            .state
            .as_ref()
            .map(|state| state.event_queues.clone());
        self.cleanup_instance();
        // Explicit shutdown can close a permission dialog while the resource is
        // still alive. Drop/PREDELETE cleanup must not emit Godot signals.
        let (finished, dialogs_finished) = event_queues
            .and_then(|queues| {
                queues.lock().ok().map(|mut queues| {
                    (
                        std::mem::take(&mut queues.permission_request_finished),
                        std::mem::take(&mut queues.dialog_request_finished),
                    )
                })
            })
            .unwrap_or_default();
        for (request_id, result) in finished {
            self.base_mut().emit_signal(
                "permission_request_finished",
                &[request_id.to_variant(), GString::from(&result).to_variant()],
            );
        }
        for (request_id, result) in dialogs_finished {
            self.base_mut().emit_signal(
                "dialog_request_finished",
                &[request_id.to_variant(), GString::from(&result).to_variant()],
            );
        }
    }

    #[func]
    pub fn eval(&mut self, code: GString) {
        self.runtime.eval(code)
    }

    #[func]
    pub fn go_back(&mut self) {
        self.runtime.go_back()
    }

    #[func]
    pub fn go_forward(&mut self) {
        self.runtime.go_forward()
    }

    #[func]
    pub fn can_go_back(&self) -> bool {
        self.runtime.can_go_back()
    }

    #[func]
    pub fn can_go_forward(&self) -> bool {
        self.runtime.can_go_forward()
    }

    #[func]
    pub fn reload(&mut self) {
        self.runtime.reload()
    }

    #[func]
    pub fn reload_ignore_cache(&mut self) {
        self.runtime.reload_ignore_cache()
    }

    #[func]
    pub fn stop_loading(&mut self) {
        self.runtime.stop_loading()
    }

    #[func]
    pub fn is_loading(&self) -> bool {
        self.runtime.is_loading()
    }

    #[func]
    pub fn set_zoom_level(&mut self, level: f64) {
        self.runtime.set_zoom_level(level)
    }

    #[func]
    pub fn get_zoom_level(&self) -> f64 {
        self.runtime.get_zoom_level()
    }

    #[func]
    pub fn set_audio_muted(&mut self, muted: bool) {
        self.runtime.set_audio_muted(muted)
    }

    #[func]
    pub fn is_audio_muted(&self) -> bool {
        self.runtime.is_audio_muted()
    }

    /// Creates an AudioStreamGenerator configured for this browser's audio.
    #[func]
    pub fn create_audio_stream(&self) -> Gd<godot::classes::AudioStreamGenerator> {
        self.runtime.create_audio_stream()
    }

    /// Pushes buffered audio to the given playback and returns the number of frames pushed.
    /// Call every frame while the player is running.
    #[func]
    pub fn push_audio_to_playback(
        &self,
        playback: Gd<godot::classes::AudioStreamGeneratorPlayback>,
    ) -> i32 {
        self.runtime.push_audio_to_playback(playback)
    }

    /// Returns true if captured audio is waiting for playback.
    #[func]
    pub fn has_audio_data(&self) -> bool {
        self.runtime.has_audio_data()
    }

    /// Returns the number of captured audio packets currently buffered.
    #[func]
    pub fn get_audio_buffer_size(&self) -> i32 {
        self.runtime.get_audio_buffer_size()
    }

    /// Returns true if audio capture is enabled in project settings.
    #[func]
    pub fn is_audio_capture_enabled(&self) -> bool {
        self.runtime.is_audio_capture_enabled()
    }

    #[func]
    pub fn send_ipc_message(&mut self, message: GString) {
        self.runtime.send_ipc_message(message)
    }

    #[func]
    pub fn send_ipc_binary_message(&mut self, data: PackedByteArray) {
        self.runtime.send_ipc_binary_message(data)
    }

    #[func]
    pub fn send_ipc_data(&mut self, data: Variant) {
        self.runtime.send_ipc_data(data)
    }

    #[func]
    pub fn find_text(&mut self, query: GString, forward: bool, match_case: bool) {
        self.runtime.find_text(query, forward, match_case)
    }

    #[func]
    pub fn find_next(&mut self) {
        self.runtime.find_next()
    }

    #[func]
    pub fn find_previous(&mut self) {
        self.runtime.find_previous()
    }

    #[func]
    pub fn stop_finding(&mut self) {
        self.runtime.stop_finding()
    }

    #[func]
    pub fn forward_mouse_button_event(
        &self,
        event: Gd<InputEventMouseButton>,
        pixel_scale_factor: f32,
        device_scale_factor: f32,
    ) {
        self.runtime
            .forward_mouse_button_event(event, pixel_scale_factor, device_scale_factor)
    }

    #[func]
    pub fn forward_mouse_motion_event(
        &self,
        event: Gd<InputEventMouseMotion>,
        pixel_scale_factor: f32,
        device_scale_factor: f32,
    ) {
        self.runtime
            .forward_mouse_motion_event(event, pixel_scale_factor, device_scale_factor)
    }

    #[func]
    pub fn forward_pan_gesture_event(
        &self,
        event: Gd<InputEventPanGesture>,
        pixel_scale_factor: f32,
        device_scale_factor: f32,
    ) {
        self.runtime
            .forward_pan_gesture_event(event, pixel_scale_factor, device_scale_factor)
    }

    #[func]
    pub fn forward_magnify_gesture_event(&self, event: Gd<InputEventMagnifyGesture>) {
        self.runtime.forward_magnify_gesture_event(event)
    }

    #[func]
    pub fn forward_key_event(&self, event: Gd<InputEventKey>, focus_on_editable_field: bool) {
        self.runtime
            .forward_key_event(event, focus_on_editable_field)
    }

    #[func]
    pub fn forward_screen_touch_event(
        &mut self,
        event: Gd<InputEventScreenTouch>,
        pixel_scale_factor: f32,
        device_scale_factor: f32,
    ) {
        self.runtime
            .forward_screen_touch_event(event, pixel_scale_factor, device_scale_factor)
    }

    #[func]
    pub fn forward_screen_drag_event(
        &mut self,
        event: Gd<InputEventScreenDrag>,
        pixel_scale_factor: f32,
        device_scale_factor: f32,
    ) {
        self.runtime
            .forward_screen_drag_event(event, pixel_scale_factor, device_scale_factor)
    }

    #[func]
    pub fn forward_input_event(
        &mut self,
        event: Gd<InputEvent>,
        pixel_scale_factor: f32,
        device_scale_factor: f32,
        focus_on_editable_field: bool,
    ) {
        self.runtime.forward_input_event(
            event,
            pixel_scale_factor,
            device_scale_factor,
            focus_on_editable_field,
        )
    }
}
