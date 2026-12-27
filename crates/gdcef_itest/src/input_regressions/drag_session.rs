//! Browser-owned drags need both real GUI dispatch and the global button state.

use super::drag_selection::{button, motion};
use super::*;
use godot::classes::Input;

fn send_drag(press: bool, origin: Vector2) {
    let mut input = Input::singleton();
    let start = origin + Vector2::new(60.0, 36.0);
    let end = origin + Vector2::new(230.0, 36.0);
    // Unlike Window.push_input, parse_input_event also updates the button
    // state read by CefTexture's internal release watchdog.
    if press {
        input.parse_input_event(&motion(start, Vector2::ZERO));
        input.parse_input_event(&button(start, true));
        input.parse_input_event(&motion(end, end - start));
    } else {
        input.parse_input_event(&button(end, false));
    }
    input.flush_buffered_events();
}

impl Runner {
    pub(crate) fn drag_started(&mut self, args: &[Variant]) {
        let Some(id) = args
            .first()
            .and_then(|arg| arg.try_to::<Gd<Object>>().ok())
            .and_then(|info| info.get("session_id").try_to::<i64>().ok())
        else {
            self.fail("drag_started must include DragDataInfo.session_id");
            return;
        };
        self.check(
            id > 0 && !self.input_regressions.drag_sessions.contains(&id),
            "Each accepted drag must have a fresh positive session ID",
        );
        self.input_regressions.drag_sessions.push(id);
    }

    fn check_drag_active(&mut self, expected: bool) {
        let active = self
            .call("is_dragging_from_browser", &[])
            .try_to::<bool>()
            .ok();
        self.check(
            active == Some(expected),
            format!("Expected active drag = {expected}, got {active:?}"),
        );
    }

    pub(crate) fn tick_drag_session(&mut self) {
        let Some(window) = &self.dialogs.window else {
            self.fail("Missing embedded drag window");
            return;
        };
        let origin = window.get_position().to_vector2();
        let stage = self.input_regressions.stage;
        match stage {
            0 if self.input_web("drag_ready").is_some() => {
                send_drag(true, origin);
            }
            1 | 3 => {
                let count = stage.div_ceil(2);
                let Some(start) = self.input_web(&format!("drag_start_{count}")) else {
                    return;
                };
                if self.input_regressions.drag_sessions.len() < count {
                    return;
                }
                self.check(
                    start["trusted"] == true
                        && Input::singleton().is_mouse_button_pressed(MouseButton::LEFT),
                    "A trusted drag must stay active while the left button is held",
                );
                self.check_drag_active(true);
                if count == 1 {
                    send_drag(false, origin);
                } else {
                    let stale = self.input_regressions.drag_sessions[0];
                    self.call(
                        "drag_source_system_ended_for_session",
                        &[stale.to_variant()],
                    );
                    self.check_drag_active(true);
                    self.call("set_process", &[false.to_variant()]);
                }
            }
            2 | 4 => {
                let count = stage / 2;
                let Some(end) = self.input_web(&format!("drag_end_{count}")) else {
                    return;
                };
                self.check(
                    end["trusted"] == true && end["effect"] == "none",
                    format!("Cancelled drag {count} must end in the renderer: {end}"),
                );
                self.check_drag_active(false);
                self.check(
                    Input::singleton().is_mouse_button_pressed(MouseButton::LEFT) == (count == 2),
                    "The second drag must finish before its mouse release",
                );
                if count == 1 {
                    send_drag(true, origin);
                } else {
                    self.call("set_process", &[true.to_variant()]);
                    send_drag(false, origin);
                    self.dialog_click(Vector2::new(60.0, 216.0));
                }
            }
            5 => {
                let Some(result) = self.input_web("drag_result") else {
                    return;
                };
                self.check(
                    result["trusted"] == true
                        && result["starts"] == 2
                        && result["ends"] == 2
                        && self.input_regressions.drag_sessions.len() == 2,
                    format!("Exactly two drags must end and the next click must work: {result}"),
                );
                self.stop();
                return;
            }
            _ => return,
        }
        self.input_next();
    }
}
