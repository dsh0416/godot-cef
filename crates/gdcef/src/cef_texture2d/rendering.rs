use super::*;

impl CefTexture2D {
    pub(super) fn make_placeholder_texture(size: Vector2i) -> Gd<ImageTexture> {
        let width = size.x.max(1);
        let height = size.y.max(1);
        let pixel_count = (width as usize) * (height as usize);
        let bytes = vec![0u8; pixel_count * 4];
        let byte_array = PackedByteArray::from(bytes.as_slice());

        let mut texture = ImageTexture::new_gd();
        if let Some(image) =
            Image::create_from_data(width, height, false, ImageFormat::RGBA8, &byte_array)
        {
            texture.set_image(&image);
        }

        texture
    }

    pub(super) fn update_texture(&mut self) {
        let update = self.runtime.update_primary_texture();
        let popup_changed = self.update_popup_composition();
        if popup_changed || !matches!(update, backend::TextureUpdate::Unchanged) {
            self.base_mut().emit_changed();
        }
        backend::queue_texture_publication(self.runtime.app());
    }

    fn update_popup_composition(&mut self) -> bool {
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        {
            let Some(compositor) = self.popup_compositor.as_mut() else {
                return false;
            };
            let Some(state) = self.runtime.app().state.as_ref() else {
                return false;
            };
            let RenderMode::Accelerated { render_state, .. } = &state.render_mode else {
                return false;
            };
            let popup_position = state.popup_state.lock().ok().and_then(|popup| {
                popup
                    .visible
                    .then_some(Vector2::new(popup.rect.x as f32, popup.rect.y as f32))
            });
            // DisplayServer calls can synchronize with the render thread.
            let popup_position =
                popup_position.map(|position| position * crate::utils::get_display_scale_factor());
            let Ok(mut render) = render_state.lock() else {
                return false;
            };
            let popup = if let Some(position) = popup_position {
                render
                    .popup_rd_rid
                    .filter(|_| render.popup_has_content)
                    .map(|rid| {
                        let rect = Rect2::new(
                            position,
                            Vector2::new(render.popup_width as f32, render.popup_height as f32),
                        );
                        (rid, rect)
                    })
            } else {
                render.popup_has_content = false;
                None
            };
            let size = Vector2i::new(render.dst_width as i32, render.dst_height as i32);
            drop(render);
            // RenderingServer getters can synchronize with its worker. Never
            // hold the state mutex while issuing canvas/viewport commands.
            let changed = compositor.update(size, popup);
            // Canvas commands and wrapper rebinding are queued before retirement.
            if let Ok(mut render) = render_state.lock() {
                render.acknowledge_popup(popup.map_or(Rid::Invalid, |(rid, _)| rid));
            }
            changed
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        false
    }
}
