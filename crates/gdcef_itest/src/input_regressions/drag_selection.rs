//! Exercise the unhandled source-drag path and repeated text selection (#207).

use super::*;
use godot::global::MouseButtonMask;

pub(super) fn motion(position: Vector2, delta: Vector2) -> Gd<InputEventMouseMotion> {
    let mut motion = InputEventMouseMotion::new_gd();
    motion.set_position(position);
    motion.set_global_position(position);
    motion.set_relative(delta);
    if delta != Vector2::ZERO {
        motion.set_button_mask(MouseButtonMask::LEFT);
    }
    motion
}

pub(super) fn button(position: Vector2, pressed: bool) -> Gd<InputEventMouseButton> {
    let mut button = InputEventMouseButton::new_gd();
    button.set_position(position);
    button.set_global_position(position);
    button.set_button_index(MouseButton::LEFT);
    button.set_pressed(pressed);
    if pressed {
        button.set_button_mask(MouseButtonMask::LEFT);
    }
    button
}

fn left_button(window: &mut Gd<Window>, position: Vector2, pressed: bool) {
    window
        .push_input_ex(&button(position, pressed))
        .in_local_coords(true)
        .done();
}

fn begin_drag(window: &mut Gd<Window>, y: f32) -> Vector2 {
    let start = Vector2::new(18.0, y);
    let end = Vector2::new(230.0, y);
    window
        .push_input_ex(&motion(start, Vector2::ZERO))
        .in_local_coords(true)
        .done();
    left_button(window, start, true);
    window
        .push_input_ex(&motion(end, end - start))
        .in_local_coords(true)
        .done();
    end
}

impl Runner {
    pub(crate) fn tick_drag_selection(&mut self) {
        let Some(mut window) = self.dialogs.window.clone() else {
            self.fail("Missing embedded input window");
            return;
        };
        match self.input_regressions.stage {
            0 if self.input_web("drag_ready").is_some() => {
                begin_drag(&mut window, 36.0);
                self.input_next();
            }
            1 | 2 => {
                let count = self.input_regressions.stage;
                let Some(start) = self.input_web(&format!("drag_start_{count}")) else {
                    return;
                };
                self.check(start["trusted"] == true, "Expected a trusted DOM dragstart");
                left_button(&mut window, Vector2::new(230.0, 36.0), false);
                // No drag_started listener is installed. The application must
                // never need to call a completion method to unblock the page.
                let active = self.call("is_dragging_from_browser", &[]);
                self.check(
                    active.try_to::<bool>().ok() == Some(false),
                    "An unhandled source drag must not leave a live session",
                );
                if count == 1 {
                    begin_drag(&mut window, 36.0);
                } else {
                    // No frames, script, or focus reset between these gestures.
                    for y in [96.0, 156.0] {
                        let end = begin_drag(&mut window, y);
                        left_button(&mut window, end, false);
                    }
                    self.dialog_click(Vector2::new(60.0, 216.0));
                }
                self.input_next();
            }
            3 => {
                let Some(result) = self.input_web("drag_result") else {
                    return;
                };
                self.check(
                    result["trusted"] == true
                        && result["starts"] == 2
                        && result["selections"] == json!(["first", "second"]),
                    format!("Both text selections and the following click must work: {result}"),
                );
                self.stop();
            }
            _ => {}
        }
    }
}
