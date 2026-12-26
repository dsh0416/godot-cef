use crate::utils::should_enable_ipc_inspector;

#[godot_api]
impl CefTexture2D {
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
        if let Some(state) = self.runtime.app().state.as_ref() {
            state
                .permissions
                .set_policy(crate::settings::resolve_permission_policy(
                    self.permission_policy,
                ));
        }
    }

    pub(crate) fn runtime_app(&self) -> &App {
        self.runtime.app()
    }

    pub(crate) fn runtime_app_mut(&mut self) -> &mut App {
        self.runtime.app_mut()
    }

    pub(crate) fn cancel_active_touches(&mut self) {
        if let Some(host) = self.runtime.app().host() {
            input::cancel_screen_touches(&host, &mut self.touch_id_map);
        } else {
            self.touch_id_map.clear();
        }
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
        self.runtime.shutdown();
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
        let Some(state) = self.runtime.app().state.as_ref() else {
            godot::global::godot_warn!("[CefTexture2D] Cannot execute JS: no browser");
            return;
        };
        let Some(frame) = state.browser.main_frame() else {
            godot::global::godot_warn!("[CefTexture2D] Cannot execute JS: no main frame");
            return;
        };
        let code_str: cef::CefStringUtf16 = code.to_string().as_str().into();
        frame.execute_java_script(Some(&code_str), None, 0);
    }

    #[func]
    pub fn go_back(&mut self) {
        if let Some(browser) = self.runtime.app_mut().browser_mut() {
            browser.go_back();
        }
    }

    #[func]
    pub fn go_forward(&mut self) {
        if let Some(browser) = self.runtime.app_mut().browser_mut() {
            browser.go_forward();
        }
    }

    #[func]
    pub fn can_go_back(&self) -> bool {
        self.runtime
            .app()
            .browser()
            .map(|b| b.can_go_back() != 0)
            .unwrap_or(false)
    }

    #[func]
    pub fn can_go_forward(&self) -> bool {
        self.runtime
            .app()
            .browser()
            .map(|b| b.can_go_forward() != 0)
            .unwrap_or(false)
    }

    #[func]
    pub fn reload(&mut self) {
        if let Some(browser) = self.runtime.app_mut().browser_mut() {
            browser.reload();
        }
    }

    #[func]
    pub fn reload_ignore_cache(&mut self) {
        if let Some(browser) = self.runtime.app_mut().browser_mut() {
            browser.reload_ignore_cache();
        }
    }

    #[func]
    pub fn stop_loading(&mut self) {
        if let Some(browser) = self.runtime.app_mut().browser_mut() {
            browser.stop_load();
        }
    }

    #[func]
    pub fn is_loading(&self) -> bool {
        self.runtime
            .app()
            .browser()
            .map(|b| b.is_loading() != 0)
            .unwrap_or(false)
    }

    #[func]
    pub fn set_zoom_level(&mut self, level: f64) {
        if let Some(host) = self.runtime.app().host() {
            host.set_zoom_level(level);
        }
    }

    #[func]
    pub fn get_zoom_level(&self) -> f64 {
        self.runtime
            .app()
            .host()
            .map(|h| h.zoom_level())
            .unwrap_or(0.0)
    }

    #[func]
    pub fn set_audio_muted(&mut self, muted: bool) {
        if let Some(host) = self.runtime.app().host() {
            host.set_audio_muted(muted as i32);
        }
    }

    #[func]
    pub fn is_audio_muted(&self) -> bool {
        self.runtime
            .app()
            .host()
            .map(|h| h.is_audio_muted() != 0)
            .unwrap_or(false)
    }

    fn audio_state(&self) -> Option<&crate::browser::AudioState> {
        self.runtime.app().state.as_ref()?.audio.as_ref()
    }

    /// Creates an AudioStreamGenerator configured for this browser's audio.
    #[func]
    pub fn create_audio_stream(&self) -> Gd<godot::classes::AudioStreamGenerator> {
        let sample_rate = self
            .audio_state()
            .and_then(|audio| audio.sample_rate.lock().ok().map(|rate| *rate))
            .unwrap_or_else(|| godot::classes::AudioServer::singleton().get_mix_rate());
        let mut stream = godot::classes::AudioStreamGenerator::new_gd();
        stream.set_mix_rate(sample_rate);
        stream.set_buffer_length(0.1);
        stream
    }

    /// Pushes buffered audio to the given playback and returns the number of frames pushed.
    /// Call every frame while the player is running.
    #[func]
    pub fn push_audio_to_playback(
        &self,
        mut playback: Gd<godot::classes::AudioStreamGeneratorPlayback>,
    ) -> i32 {
        let Some(mut queue) = self
            .audio_state()
            .and_then(|audio| audio.packet_queue.lock().ok())
        else {
            return 0;
        };

        let mut total_frames = 0;
        while let Some(mut packet) = queue.pop_front() {
            for index in 0..packet.data.len() / 2 {
                if !playback.can_push_buffer(1) {
                    // Resume this packet on the next frame when the player has space.
                    packet.data.drain(..index * 2);
                    queue.push_front(packet);
                    return total_frames;
                }

                let sample = index * 2;
                playback.push_frame(Vector2::new(packet.data[sample], packet.data[sample + 1]));
                total_frames += 1;
            }
        }
        total_frames
    }

    /// Returns true if captured audio is waiting for playback.
    #[func]
    pub fn has_audio_data(&self) -> bool {
        self.get_audio_buffer_size() > 0
    }

    /// Returns the number of captured audio packets currently buffered.
    #[func]
    pub fn get_audio_buffer_size(&self) -> i32 {
        self.audio_state()
            .and_then(|audio| audio.packet_queue.lock().ok())
            .map_or(0, |queue| queue.len() as i32)
    }

    /// Returns true if audio capture is enabled in project settings.
    #[func]
    pub fn is_audio_capture_enabled(&self) -> bool {
        crate::settings::is_audio_capture_enabled()
    }

    #[func]
    pub fn send_ipc_message(&mut self, message: GString) {
        let Some(state) = self.runtime.app().state.as_ref() else {
            godot::global::godot_warn!("[CefTexture2D] Cannot send IPC message: no browser");
            return;
        };
        let Some(frame) = state.browser.main_frame() else {
            godot::global::godot_warn!("[CefTexture2D] Cannot send IPC message: no main frame");
            return;
        };

        let message_string = message.to_string();
        let route = cef::CefStringUtf16::from(ROUTE_IPC_GODOT_TO_RENDERER);
        let msg_str: cef::CefStringUtf16 = message_string.as_str().into();
        if let Some(mut process_message) = cef::process_message_create(Some(&route)) {
            if let Some(argument_list) = process_message.argument_list() {
                argument_list.set_string(0, Some(&msg_str));
            }
            frame.send_process_message(cef::ProcessId::RENDERER, Some(&mut process_message));

            if let Ok(mut queues) = state.event_queues.lock()
                && should_enable_ipc_inspector()
            {
                queues
                    .debug_ipc_events
                    .push_back(crate::browser::DebugIpcEvent::text(
                        crate::browser::DebugIpcDirection::ToRenderer,
                        message_string,
                    ));
            }
        }
    }

    #[func]
    pub fn send_ipc_binary_message(&mut self, data: PackedByteArray) {
        let Some(state) = self.runtime.app().state.as_ref() else {
            godot::global::godot_warn!("[CefTexture2D] Cannot send binary IPC message: no browser");
            return;
        };
        let Some(frame) = state.browser.main_frame() else {
            godot::global::godot_warn!(
                "[CefTexture2D] Cannot send binary IPC message: no main frame"
            );
            return;
        };

        let route = cef::CefStringUtf16::from(ROUTE_IPC_BINARY_GODOT_TO_RENDERER);
        let bytes = data.to_vec();
        let Some(mut binary_value) = cef::binary_value_create(Some(&bytes)) else {
            godot::global::godot_warn!(
                "[CefTexture2D] Cannot send binary IPC message: failed to create BinaryValue"
            );
            return;
        };
        let Some(mut process_message) = cef::process_message_create(Some(&route)) else {
            godot::global::godot_warn!(
                "[CefTexture2D] Cannot send binary IPC message: failed to create process message"
            );
            return;
        };
        let Some(argument_list) = process_message.argument_list() else {
            godot::global::godot_warn!(
                "[CefTexture2D] Cannot send binary IPC message: failed to get argument list"
            );
            return;
        };
        argument_list.set_binary(0, Some(&mut binary_value));
        frame.send_process_message(cef::ProcessId::RENDERER, Some(&mut process_message));
        if let Ok(mut queues) = state.event_queues.lock()
            && should_enable_ipc_inspector()
        {
            queues
                .debug_ipc_events
                .push_back(crate::browser::DebugIpcEvent::binary(
                    crate::browser::DebugIpcDirection::ToRenderer,
                    &bytes,
                ));
        }
    }

    #[func]
    pub fn send_ipc_data(&mut self, data: Variant) {
        let Some(state) = self.runtime.app().state.as_ref() else {
            godot::global::godot_warn!("[CefTexture2D] Cannot send IPC data: no browser");
            return;
        };
        let Some(frame) = state.browser.main_frame() else {
            godot::global::godot_warn!("[CefTexture2D] Cannot send IPC data: no main frame");
            return;
        };
        let bytes = match crate::ipc_data::encode_variant_to_cbor_bytes(&data) {
            Ok(bytes) => bytes,
            Err(err) => {
                godot::global::godot_warn!("[CefTexture2D] Cannot encode IPC data: {}", err);
                return;
            }
        };
        if bytes.len() > crate::ipc_data::max_ipc_data_bytes() {
            godot::global::godot_warn!(
                "[CefTexture2D] Cannot send IPC data: payload too large ({} bytes)",
                bytes.len()
            );
            return;
        }
        let route = cef::CefStringUtf16::from(ROUTE_IPC_DATA_GODOT_TO_RENDERER);
        let Some(mut binary_value) = cef::binary_value_create(Some(&bytes)) else {
            godot::global::godot_warn!(
                "[CefTexture2D] Cannot send IPC data: failed to create BinaryValue"
            );
            return;
        };
        let Some(mut process_message) = cef::process_message_create(Some(&route)) else {
            godot::global::godot_warn!(
                "[CefTexture2D] Cannot send IPC data: failed to create process message"
            );
            return;
        };
        let Some(argument_list) = process_message.argument_list() else {
            godot::global::godot_warn!(
                "[CefTexture2D] Cannot send IPC data: failed to get argument list"
            );
            return;
        };
        argument_list.set_binary(0, Some(&mut binary_value));
        frame.send_process_message(cef::ProcessId::RENDERER, Some(&mut process_message));

        if let Ok(mut queues) = state.event_queues.lock()
            && should_enable_ipc_inspector()
        {
            queues
                .debug_ipc_events
                .push_back(crate::browser::DebugIpcEvent::data_from_variant(
                    crate::browser::DebugIpcDirection::ToRenderer,
                    &data,
                    bytes.len(),
                ));
        }
    }

    #[func]
    pub fn find_text(&mut self, query: GString, forward: bool, match_case: bool) {
        let Some(host) = self.runtime.app().host() else {
            return;
        };
        let query_string = query.to_string();
        if query_string.is_empty() {
            host.stop_finding(true as _);
            self.last_find_query = GString::new();
            self.last_find_match_case = false;
            return;
        }
        let query_cef: cef::CefStringUtf16 = query_string.as_str().into();
        host.find(Some(&query_cef), forward as _, match_case as _, false as _);
        self.last_find_query = query;
        self.last_find_match_case = match_case;
    }

    #[func]
    pub fn find_next(&mut self) {
        let Some(host) = self.runtime.app().host() else {
            return;
        };
        if self.last_find_query.is_empty() {
            return;
        }
        let query_string = self.last_find_query.to_string();
        let query_cef: cef::CefStringUtf16 = query_string.as_str().into();
        host.find(
            Some(&query_cef),
            true as _,
            self.last_find_match_case as _,
            true as _,
        );
    }

    #[func]
    pub fn find_previous(&mut self) {
        let Some(host) = self.runtime.app().host() else {
            return;
        };
        if self.last_find_query.is_empty() {
            return;
        }
        let query_string = self.last_find_query.to_string();
        let query_cef: cef::CefStringUtf16 = query_string.as_str().into();
        host.find(
            Some(&query_cef),
            false as _,
            self.last_find_match_case as _,
            true as _,
        );
    }

    #[func]
    pub fn stop_finding(&mut self) {
        if let Some(host) = self.runtime.app().host() {
            host.stop_finding(true as _);
        }
        self.last_find_query = GString::new();
        self.last_find_match_case = false;
    }

    fn with_host<R>(&self, f: impl FnOnce(cef::BrowserHost) -> R) -> Option<R> {
        self.runtime.app().host().map(f)
    }

    #[func]
    pub fn forward_mouse_button_event(
        &self,
        event: Gd<InputEventMouseButton>,
        pixel_scale_factor: f32,
        device_scale_factor: f32,
    ) {
        let _ = self.with_host(|host| {
            input::handle_mouse_button(&host, &event, pixel_scale_factor, device_scale_factor);
        });
    }

    #[func]
    pub fn forward_mouse_motion_event(
        &self,
        event: Gd<InputEventMouseMotion>,
        pixel_scale_factor: f32,
        device_scale_factor: f32,
    ) {
        let _ = self.with_host(|host| {
            input::handle_mouse_motion(&host, &event, pixel_scale_factor, device_scale_factor);
        });
    }

    #[func]
    pub fn forward_pan_gesture_event(
        &self,
        event: Gd<InputEventPanGesture>,
        pixel_scale_factor: f32,
        device_scale_factor: f32,
    ) {
        let _ = self.with_host(|host| {
            input::handle_pan_gesture(&host, &event, pixel_scale_factor, device_scale_factor);
        });
    }

    #[func]
    pub fn forward_magnify_gesture_event(&self, event: Gd<InputEventMagnifyGesture>) {
        let _ = self.with_host(|host| {
            input::handle_magnify_gesture(&host, &event);
        });
    }

    #[func]
    pub fn forward_key_event(&self, event: Gd<InputEventKey>, focus_on_editable_field: bool) {
        let Some(host) = self.runtime.app().host() else {
            return;
        };
        input::handle_key_event(&host, &event, focus_on_editable_field);
    }

    #[func]
    pub fn forward_screen_touch_event(
        &mut self,
        event: Gd<InputEventScreenTouch>,
        pixel_scale_factor: f32,
        device_scale_factor: f32,
    ) {
        let Some(host) = self.runtime.app().host() else {
            return;
        };
        input::handle_screen_touch(
            &host,
            &event,
            pixel_scale_factor,
            device_scale_factor,
            &mut self.touch_id_map,
            &mut self.next_touch_id,
        );
    }

    #[func]
    pub fn forward_screen_drag_event(
        &mut self,
        event: Gd<InputEventScreenDrag>,
        pixel_scale_factor: f32,
        device_scale_factor: f32,
    ) {
        let Some(host) = self.runtime.app().host() else {
            return;
        };
        input::handle_screen_drag(
            &host,
            &event,
            pixel_scale_factor,
            device_scale_factor,
            &mut self.touch_id_map,
            &mut self.next_touch_id,
        );
    }

    #[func]
    pub fn forward_input_event(
        &mut self,
        event: Gd<InputEvent>,
        pixel_scale_factor: f32,
        device_scale_factor: f32,
        focus_on_editable_field: bool,
    ) {
        if let Ok(mouse_button) = event.clone().try_cast::<InputEventMouseButton>() {
            self.forward_mouse_button_event(mouse_button, pixel_scale_factor, device_scale_factor);
        } else if let Ok(mouse_motion) = event.clone().try_cast::<InputEventMouseMotion>() {
            self.forward_mouse_motion_event(mouse_motion, pixel_scale_factor, device_scale_factor);
        } else if let Ok(pan_gesture) = event.clone().try_cast::<InputEventPanGesture>() {
            self.forward_pan_gesture_event(pan_gesture, pixel_scale_factor, device_scale_factor);
        } else if let Ok(screen_touch) = event.clone().try_cast::<InputEventScreenTouch>() {
            self.forward_screen_touch_event(screen_touch, pixel_scale_factor, device_scale_factor);
        } else if let Ok(screen_drag) = event.clone().try_cast::<InputEventScreenDrag>() {
            self.forward_screen_drag_event(screen_drag, pixel_scale_factor, device_scale_factor);
        } else if let Ok(magnify_gesture) = event.clone().try_cast::<InputEventMagnifyGesture>() {
            self.forward_magnify_gesture_event(magnify_gesture);
        } else if let Ok(key_event) = event.try_cast::<InputEventKey>() {
            self.forward_key_event(key_event, focus_on_editable_field);
        }
    }
}
