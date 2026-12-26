use super::BrowserSession;
use crate::input;
use crate::utils::should_enable_ipc_inspector;
use cef::{ImplBrowser, ImplBrowserHost, ImplFrame, ImplListValue, ImplProcessMessage};
use cef_app::ipc_contract::{
    ROUTE_IPC_BINARY_GODOT_TO_RENDERER, ROUTE_IPC_DATA_GODOT_TO_RENDERER,
    ROUTE_IPC_GODOT_TO_RENDERER,
};
use godot::classes::{
    InputEvent, InputEventKey, InputEventMagnifyGesture, InputEventMouseButton,
    InputEventMouseMotion, InputEventPanGesture, InputEventScreenDrag, InputEventScreenTouch,
};
use godot::prelude::*;

impl BrowserSession {
    pub(crate) fn cancel_active_touches(&mut self) {
        if let Some(host) = self.app().host() {
            input::cancel_screen_touches(&host, &mut self.touch_id_map);
        } else {
            self.touch_id_map.clear();
        }
    }

    pub(crate) fn eval(&mut self, code: GString) {
        let Some(state) = self.app().state.as_ref() else {
            godot::global::godot_warn!("[GodotCef] Cannot execute JS: no browser");
            return;
        };
        let Some(frame) = state.browser.main_frame() else {
            godot::global::godot_warn!("[GodotCef] Cannot execute JS: no main frame");
            return;
        };
        let code_str: cef::CefStringUtf16 = code.to_string().as_str().into();
        frame.execute_java_script(Some(&code_str), None, 0);
    }

    pub(crate) fn go_back(&mut self) {
        if let Some(browser) = self.app_mut().browser_mut() {
            browser.go_back();
        }
    }

    pub(crate) fn go_forward(&mut self) {
        if let Some(browser) = self.app_mut().browser_mut() {
            browser.go_forward();
        }
    }

    pub(crate) fn can_go_back(&self) -> bool {
        self.app()
            .browser()
            .map(|b| b.can_go_back() != 0)
            .unwrap_or(false)
    }

    pub(crate) fn can_go_forward(&self) -> bool {
        self.app()
            .browser()
            .map(|b| b.can_go_forward() != 0)
            .unwrap_or(false)
    }

    pub(crate) fn reload(&mut self) {
        if let Some(browser) = self.app_mut().browser_mut() {
            browser.reload();
        }
    }

    pub(crate) fn reload_ignore_cache(&mut self) {
        if let Some(browser) = self.app_mut().browser_mut() {
            browser.reload_ignore_cache();
        }
    }

    pub(crate) fn stop_loading(&mut self) {
        if let Some(browser) = self.app_mut().browser_mut() {
            browser.stop_load();
        }
    }

    pub(crate) fn is_loading(&self) -> bool {
        self.app()
            .browser()
            .map(|b| b.is_loading() != 0)
            .unwrap_or(false)
    }

    pub(crate) fn set_zoom_level(&mut self, level: f64) {
        if let Some(host) = self.app().host() {
            host.set_zoom_level(level);
        }
    }

    pub(crate) fn get_zoom_level(&self) -> f64 {
        self.app().host().map(|h| h.zoom_level()).unwrap_or(0.0)
    }

    pub(crate) fn set_audio_muted(&mut self, muted: bool) {
        if let Some(host) = self.app().host() {
            host.set_audio_muted(muted as i32);
        }
    }

    pub(crate) fn is_audio_muted(&self) -> bool {
        self.app()
            .host()
            .map(|h| h.is_audio_muted() != 0)
            .unwrap_or(false)
    }

    fn audio_state(&self) -> Option<&crate::browser::AudioState> {
        self.app().state.as_ref()?.audio.as_ref()
    }

    /// Creates an AudioStreamGenerator configured for this browser's audio.
    pub(crate) fn create_audio_stream(&self) -> Gd<godot::classes::AudioStreamGenerator> {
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
    pub(crate) fn push_audio_to_playback(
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
    pub(crate) fn has_audio_data(&self) -> bool {
        self.get_audio_buffer_size() > 0
    }

    /// Returns the number of captured audio packets currently buffered.
    pub(crate) fn get_audio_buffer_size(&self) -> i32 {
        self.audio_state()
            .and_then(|audio| audio.packet_queue.lock().ok())
            .map_or(0, |queue| queue.len() as i32)
    }

    /// Returns true if audio capture is enabled in project settings.
    pub(crate) fn is_audio_capture_enabled(&self) -> bool {
        crate::settings::is_audio_capture_enabled()
    }

    pub(crate) fn send_ipc_message(&mut self, message: GString) {
        let Some(state) = self.app().state.as_ref() else {
            godot::global::godot_warn!("[GodotCef] Cannot send IPC message: no browser");
            return;
        };
        let Some(frame) = state.browser.main_frame() else {
            godot::global::godot_warn!("[GodotCef] Cannot send IPC message: no main frame");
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

    pub(crate) fn send_ipc_binary_message(&mut self, data: PackedByteArray) {
        let Some(state) = self.app().state.as_ref() else {
            godot::global::godot_warn!("[GodotCef] Cannot send binary IPC message: no browser");
            return;
        };
        let Some(frame) = state.browser.main_frame() else {
            godot::global::godot_warn!("[GodotCef] Cannot send binary IPC message: no main frame");
            return;
        };

        let route = cef::CefStringUtf16::from(ROUTE_IPC_BINARY_GODOT_TO_RENDERER);
        let bytes = data.to_vec();
        let Some(mut binary_value) = cef::binary_value_create(Some(&bytes)) else {
            godot::global::godot_warn!(
                "[GodotCef] Cannot send binary IPC message: failed to create BinaryValue"
            );
            return;
        };
        let Some(mut process_message) = cef::process_message_create(Some(&route)) else {
            godot::global::godot_warn!(
                "[GodotCef] Cannot send binary IPC message: failed to create process message"
            );
            return;
        };
        let Some(argument_list) = process_message.argument_list() else {
            godot::global::godot_warn!(
                "[GodotCef] Cannot send binary IPC message: failed to get argument list"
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

    pub(crate) fn send_ipc_data(&mut self, data: Variant) {
        let Some(state) = self.app().state.as_ref() else {
            godot::global::godot_warn!("[GodotCef] Cannot send IPC data: no browser");
            return;
        };
        let Some(frame) = state.browser.main_frame() else {
            godot::global::godot_warn!("[GodotCef] Cannot send IPC data: no main frame");
            return;
        };
        let bytes = match crate::ipc_data::encode_variant_to_cbor_bytes(&data) {
            Ok(bytes) => bytes,
            Err(err) => {
                godot::global::godot_warn!("[GodotCef] Cannot encode IPC data: {}", err);
                return;
            }
        };
        if bytes.len() > crate::ipc_data::max_ipc_data_bytes() {
            godot::global::godot_warn!(
                "[GodotCef] Cannot send IPC data: payload too large ({} bytes)",
                bytes.len()
            );
            return;
        }
        let route = cef::CefStringUtf16::from(ROUTE_IPC_DATA_GODOT_TO_RENDERER);
        let Some(mut binary_value) = cef::binary_value_create(Some(&bytes)) else {
            godot::global::godot_warn!(
                "[GodotCef] Cannot send IPC data: failed to create BinaryValue"
            );
            return;
        };
        let Some(mut process_message) = cef::process_message_create(Some(&route)) else {
            godot::global::godot_warn!(
                "[GodotCef] Cannot send IPC data: failed to create process message"
            );
            return;
        };
        let Some(argument_list) = process_message.argument_list() else {
            godot::global::godot_warn!(
                "[GodotCef] Cannot send IPC data: failed to get argument list"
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

    pub(crate) fn find_text(&mut self, query: GString, forward: bool, match_case: bool) {
        let Some(host) = self.app().host() else {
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

    pub(crate) fn find_next(&mut self) {
        let Some(host) = self.app().host() else {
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

    pub(crate) fn find_previous(&mut self) {
        let Some(host) = self.app().host() else {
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

    pub(crate) fn stop_finding(&mut self) {
        if let Some(host) = self.app().host() {
            host.stop_finding(true as _);
        }
        self.last_find_query = GString::new();
        self.last_find_match_case = false;
    }

    fn with_host<R>(&self, f: impl FnOnce(cef::BrowserHost) -> R) -> Option<R> {
        self.app().host().map(f)
    }

    pub(crate) fn forward_mouse_button_event(
        &self,
        event: Gd<InputEventMouseButton>,
        pixel_scale_factor: f32,
        device_scale_factor: f32,
    ) {
        let _ = self.with_host(|host| {
            input::handle_mouse_button(&host, &event, pixel_scale_factor, device_scale_factor);
        });
    }

    pub(crate) fn forward_mouse_motion_event(
        &self,
        event: Gd<InputEventMouseMotion>,
        pixel_scale_factor: f32,
        device_scale_factor: f32,
    ) {
        let _ = self.with_host(|host| {
            input::handle_mouse_motion(&host, &event, pixel_scale_factor, device_scale_factor);
        });
    }

    pub(crate) fn forward_pan_gesture_event(
        &self,
        event: Gd<InputEventPanGesture>,
        pixel_scale_factor: f32,
        device_scale_factor: f32,
    ) {
        let _ = self.with_host(|host| {
            input::handle_pan_gesture(&host, &event, pixel_scale_factor, device_scale_factor);
        });
    }

    pub(crate) fn forward_magnify_gesture_event(&self, event: Gd<InputEventMagnifyGesture>) {
        let _ = self.with_host(|host| {
            input::handle_magnify_gesture(&host, &event);
        });
    }

    pub(crate) fn forward_key_event(
        &self,
        event: Gd<InputEventKey>,
        focus_on_editable_field: bool,
    ) {
        let Some(host) = self.app().host() else {
            return;
        };
        input::handle_key_event(&host, &event, focus_on_editable_field);
    }

    pub(crate) fn forward_screen_touch_event(
        &mut self,
        event: Gd<InputEventScreenTouch>,
        pixel_scale_factor: f32,
        device_scale_factor: f32,
    ) {
        let Some(host) = self.app().host() else {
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

    pub(crate) fn forward_screen_drag_event(
        &mut self,
        event: Gd<InputEventScreenDrag>,
        pixel_scale_factor: f32,
        device_scale_factor: f32,
    ) {
        let Some(host) = self.app().host() else {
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

    pub(crate) fn forward_input_event(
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
