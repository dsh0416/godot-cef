//! Immutable paint snapshots. CEF can publish the next frame while the owner
//! composites and uploads this one on the Godot thread.
use cef_app::{FrameBuffer, PopupState};
use software_render::{PopupBuffer, prepare_upload};
use std::sync::{Arc, Mutex};

pub(super) struct Snapshot {
    pub width: u32,
    pub height: u32,
    pixels: Arc<Vec<u8>>,
    popup: Option<PopupState>,
}

impl Snapshot {
    pub fn take(frame: &Mutex<FrameBuffer>, popup: &Mutex<PopupState>) -> Option<Self> {
        let mut frame = frame.lock().ok()?;
        let mut popup = popup.lock().ok()?;
        if frame.data.is_empty() || !(frame.dirty || popup.dirty) {
            return None;
        }
        // A hide also invalidates the composition, even though it has no pixels.
        let snapshot = Self {
            width: frame.width,
            height: frame.height,
            pixels: Arc::clone(&frame.data),
            popup: (popup.visible && !popup.buffer.is_empty()).then(|| popup.clone()),
        };
        frame.mark_clean();
        popup.mark_clean();
        Some(snapshot)
    }

    pub fn compose(self, scale: impl FnOnce() -> f32) -> Arc<Vec<u8>> {
        let popup = self.popup.as_ref().map(|p| {
            let scale = scale();
            PopupBuffer {
                data: p.buffer.as_slice(),
                width: p.width,
                height: p.height,
                x: (p.rect.x as f32 * scale) as i32,
                y: (p.rect.y as f32 * scale) as i32,
            }
        });
        prepare_upload(self.pixels, self.width, self.height, popup.as_ref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_hide_restores_shared_base_exactly_once_without_a_view_paint()
    -> Result<(), &'static str> {
        let frame = Mutex::new(FrameBuffer::new());
        let popup = Mutex::new(PopupState::new());
        let mut p = popup.lock().map_err(|_| "popup")?;
        p.set_visible(true);
        p.update_buffer(vec![9, 8, 7, 255], 1, 1);
        drop(p);
        if Snapshot::take(&frame, &popup).is_some() {
            return Err("no base yet");
        }
        let mut f = frame.lock().map_err(|_| "frame")?;
        f.update(vec![1, 2, 3, 255], 1, 1);
        let base = Arc::clone(&f.data);
        drop(f);
        let first = Snapshot::take(&frame, &popup).ok_or("missing composition")?;
        popup
            .try_lock()
            .map_err(|_| "popup still locked")?
            .set_visible(false);
        if first.compose(|| 1.0).as_slice() != [9, 8, 7, 255] {
            return Err("popup mutated after snapshot");
        }
        let restored = Snapshot::take(&frame, &popup)
            .ok_or("missing hide")?
            .compose(|| 1.0);
        if !Arc::ptr_eq(&restored, &base) || restored.as_slice() != [1, 2, 3, 255] {
            return Err("base must remain unmodified and shared");
        }
        if Snapshot::take(&frame, &popup).is_some() {
            return Err("hide uploaded twice");
        }
        Ok(())
    }

    #[test]
    fn moving_a_scaled_popup_clips_in_physical_pixels_without_repainting_the_view()
    -> Result<(), &'static str> {
        let mut frame = FrameBuffer::new();
        frame.update(vec![0; 5 * 5 * 4], 5, 5);
        let frame = Mutex::new(frame);
        let mut popup = PopupState::new();
        popup.set_visible(true);
        // A 4x2 CSS popup at 150% DPI is already a 6x3 physical bitmap.
        popup.set_rect(-2, 2, 4, 2);
        popup.update_buffer((1..=18).flat_map(|n| [n, 0, 0, 255]).collect(), 6, 3);
        let popup = Mutex::new(popup);
        let first = Snapshot::take(&frame, &popup).ok_or("missing initial popup")?;
        popup.lock().map_err(|_| "popup")?.set_rect(2, 0, 4, 2);
        let next = Snapshot::take(&frame, &popup).ok_or("missing popup move")?;

        // Only the origin is scaled. Left and bottom clipping retain columns
        // 3..6 of the first two rows, even after the live popup has moved.
        let mut expected = [[0; 4]; 25];
        for (index, value) in [(15, 4), (16, 5), (17, 6), (20, 10), (21, 11), (22, 12)] {
            expected[index] = [value, 0, 0, 255];
        }
        if first.compose(|| 1.5).as_slice() != expected.as_flattened() {
            return Err("incorrect scaled offset, clipping or popup stride");
        }
        expected.fill([0; 4]);
        for (index, value) in [(3, 1), (4, 2), (8, 7), (9, 8), (13, 13), (14, 14)] {
            expected[index] = [value, 0, 0, 255];
        }
        if next.compose(|| 1.5).as_slice() != expected.as_flattened()
            || Snapshot::take(&frame, &popup).is_some()
        {
            return Err("popup move must restore the old area and publish exactly once");
        }
        Ok(())
    }

    #[test]
    fn newer_view_remains_dirty_while_old_snapshot_is_composited() -> Result<(), &'static str> {
        let frame = Mutex::new(FrameBuffer::new());
        let popup = Mutex::new(PopupState::new());
        frame.lock().map_err(|_| "frame")?.update(vec![1; 4], 1, 1);
        let old = Snapshot::take(&frame, &popup).ok_or("missing frame")?;
        frame
            .try_lock()
            .map_err(|_| "frame still locked")?
            .update(vec![2; 8], 2, 1);
        if old.compose(|| 1.0).as_slice() != [1; 4] {
            return Err("old frame overwritten");
        }
        let next = Snapshot::take(&frame, &popup).ok_or("lost paint")?;
        if next.width != 2 || next.compose(|| 1.0).as_slice() != [2; 8] {
            return Err("size mismatch");
        }
        Ok(())
    }
}
