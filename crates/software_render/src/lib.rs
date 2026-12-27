use std::sync::Arc;
use wide::u8x16;

/// Shuffle indices for BGRA -> RGBA conversion.
/// [B,G,R,A] at indices [0,1,2,3] -> [R,G,B,A] means pick [2,1,0,3] for each pixel.
const BGRA_TO_RGBA_INDICES: [u8; 16] = [2, 1, 0, 3, 6, 5, 4, 7, 10, 9, 8, 11, 14, 13, 12, 15];

/// Converts BGRA pixel data to RGBA using SIMD operations.
/// Processes 16 bytes (4 pixels) at a time for optimal performance.
pub fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    let mut rgba = vec![0u8; bgra.len()];

    // Process 16 bytes (4 pixels) at a time using SIMD
    let indices = u8x16::from(BGRA_TO_RGBA_INDICES);
    let simd_chunks = bgra.len() / 16;
    for i in 0..simd_chunks {
        let offset = i * 16;
        let mut src = [0u8; 16];
        src.copy_from_slice(&bgra[offset..offset + 16]);
        let shuffled = u8x16::from(src).shuffle_zeroing(indices);
        rgba[offset..offset + 16].copy_from_slice(&shuffled.to_array());
    }

    // Handle remaining pixels that don't fit in a 16-byte chunk
    let remainder_start = simd_chunks * 16;
    for (src, dst) in bgra[remainder_start..]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(rgba[remainder_start..].as_chunks_mut::<4>().0)
    {
        dst[0] = src[2]; // R
        dst[1] = src[1]; // G
        dst[2] = src[0]; // B
        dst[3] = src[3]; // A
    }

    rgba
}

pub struct DestBuffer<'a> {
    pub data: &'a mut [u8],
    pub width: u32,
    pub height: u32,
}

pub struct PopupBuffer<'a> {
    pub data: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub x: i32,
    pub y: i32,
}

/// Prepare RGBA pixels after releasing the frame and popup locks.
///
/// A plain upload shares its base snapshot. Only compositing needs writable
/// pixels, so a retained base stays intact for the next popup move or hide.
pub fn prepare_upload(
    mut frame: Arc<Vec<u8>>,
    width: u32,
    height: u32,
    popup: Option<&PopupBuffer<'_>>,
) -> Arc<Vec<u8>> {
    if let Some(popup) = popup {
        composite_popup(
            &mut DestBuffer {
                data: Arc::make_mut(&mut frame).as_mut_slice(),
                width,
                height,
            },
            popup,
        );
    }
    frame
}

pub fn composite_popup(dst: &mut DestBuffer, popup: &PopupBuffer) {
    let start_x = popup.x.max(0) as u32;
    let start_y = popup.y.max(0) as u32;

    let skip_x = if popup.x < 0 { (-popup.x) as u32 } else { 0 };
    let skip_y = if popup.y < 0 { (-popup.y) as u32 } else { 0 };

    let visible_width = (popup.width.saturating_sub(skip_x)).min(dst.width.saturating_sub(start_x));
    let visible_height =
        (popup.height.saturating_sub(skip_y)).min(dst.height.saturating_sub(start_y));

    if visible_width == 0 || visible_height == 0 {
        return;
    }

    for row in 0..visible_height {
        let src_row = skip_y + row;
        let dst_row = start_y + row;

        let src_row_start = ((src_row * popup.width + skip_x) * 4) as usize;
        let dst_row_start = ((dst_row * dst.width + start_x) * 4) as usize;

        let copy_bytes = (visible_width * 4) as usize;

        if src_row_start + copy_bytes <= popup.data.len()
            && dst_row_start + copy_bytes <= dst.data.len()
        {
            dst.data[dst_row_start..dst_row_start + copy_bytes]
                .copy_from_slice(&popup.data[src_row_start..src_row_start + copy_bytes]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bgra_to_rgba_single_pixel() {
        // BGRA: B=10, G=20, R=30, A=255 → RGBA: R=30, G=20, B=10, A=255
        let bgra = vec![10, 20, 30, 255];
        let rgba = bgra_to_rgba(&bgra);
        assert_eq!(rgba, vec![30, 20, 10, 255]);
    }

    #[test]
    fn test_bgra_to_rgba_four_pixels_simd_path() {
        // Exactly 16 bytes (4 pixels) → triggers the SIMD path
        let bgra = vec![
            10, 20, 30, 255, // pixel 0: B=10, G=20, R=30
            0, 128, 255, 200, // pixel 1: B=0, G=128, R=255
            50, 50, 50, 128, // pixel 2: B=50, G=50, R=50
            255, 0, 0, 0, // pixel 3: B=255, G=0, R=0
        ];
        let rgba = bgra_to_rgba(&bgra);
        assert_eq!(
            rgba,
            vec![
                30, 20, 10, 255, // pixel 0: R=30, G=20, B=10
                255, 128, 0, 200, // pixel 1: R=255, G=128, B=0
                50, 50, 50, 128, // pixel 2: R=50, G=50, B=50
                0, 0, 255, 0, // pixel 3: R=0, G=0, B=255
            ]
        );
    }

    #[test]
    fn test_bgra_to_rgba_mixed_simd_and_remainder() {
        // 20 bytes = 4 pixels (SIMD) + 1 pixel (remainder)
        let bgra = vec![
            10, 20, 30, 255, 0, 128, 255, 200, 50, 50, 50, 128, 255, 0, 0, 0,
            // remainder pixel:
            100, 150, 200, 250,
        ];
        let rgba = bgra_to_rgba(&bgra);
        assert_eq!(rgba.len(), 20);
        // Check remainder pixel: BGRA(100,150,200,250) → RGBA(200,150,100,250)
        assert_eq!(&rgba[16..20], &[200, 150, 100, 250]);
    }

    #[test]
    fn test_bgra_to_rgba_empty() {
        let rgba = bgra_to_rgba(&[]);
        assert!(rgba.is_empty());
    }

    #[test]
    fn test_bgra_to_rgba_roundtrip() {
        // Converting BGRA→RGBA and then treating the result as BGRA and converting again
        // should yield the original data (since swapping R↔B is its own inverse).
        let original = vec![10, 20, 30, 255, 40, 50, 60, 128];
        let converted = bgra_to_rgba(&original);
        let roundtrip = bgra_to_rgba(&converted);
        assert_eq!(roundtrip, original);
    }

    #[test]
    fn plain_upload_shares_the_base_pixels() {
        let base = Arc::new(vec![7; 4 * 3 * 4]);
        let upload = prepare_upload(Arc::clone(&base), 4, 3, None);
        assert!(Arc::ptr_eq(&base, &upload));
    }

    #[test]
    fn popup_moves_and_hides_without_another_view_paint() {
        let base = Arc::new(vec![7; 3 * 4]);
        let mut popup = PopupBuffer {
            data: &[1, 2, 3, 255],
            width: 1,
            height: 1,
            x: 0,
            y: 0,
        };
        let shown = prepare_upload(Arc::clone(&base), 3, 1, Some(&popup));
        assert_eq!(&shown[..4], popup.data);
        popup.x = 2;
        let moved = prepare_upload(Arc::clone(&base), 3, 1, Some(&popup));
        assert_eq!(&moved[..8], &[7; 8]);
        assert_eq!(&moved[8..], popup.data);
        let restored = prepare_upload(Arc::clone(&base), 3, 1, None);
        assert!(Arc::ptr_eq(&base, &restored));
        assert_eq!(restored.as_slice(), &[7; 12]);
    }

    fn pixel(value: u8) -> [u8; 4] {
        [value, value, value, 255]
    }

    fn write_pixel(buffer: &mut [u8], width: u32, x: u32, y: u32, value: [u8; 4]) {
        let index = ((y * width + x) * 4) as usize;
        buffer[index..index + 4].copy_from_slice(&value);
    }

    fn read_pixel(buffer: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let index = ((y * width + x) * 4) as usize;
        [
            buffer[index],
            buffer[index + 1],
            buffer[index + 2],
            buffer[index + 3],
        ]
    }

    #[test]
    fn composites_popup_inside_destination() {
        let mut dst_data = vec![0; 4 * 4 * 4];
        let mut popup_data = vec![0; 2 * 2 * 4];
        write_pixel(&mut popup_data, 2, 0, 0, pixel(1));
        write_pixel(&mut popup_data, 2, 1, 0, pixel(2));
        write_pixel(&mut popup_data, 2, 0, 1, pixel(3));
        write_pixel(&mut popup_data, 2, 1, 1, pixel(4));

        composite_popup(
            &mut DestBuffer {
                data: &mut dst_data,
                width: 4,
                height: 4,
            },
            &PopupBuffer {
                data: &popup_data,
                width: 2,
                height: 2,
                x: 1,
                y: 1,
            },
        );

        assert_eq!(read_pixel(&dst_data, 4, 1, 1), pixel(1));
        assert_eq!(read_pixel(&dst_data, 4, 2, 1), pixel(2));
        assert_eq!(read_pixel(&dst_data, 4, 1, 2), pixel(3));
        assert_eq!(read_pixel(&dst_data, 4, 2, 2), pixel(4));
        assert_eq!(read_pixel(&dst_data, 4, 0, 0), [0, 0, 0, 0]);
    }

    #[test]
    fn clips_negative_popup_offsets() {
        let mut dst_data = vec![0; 2 * 2 * 4];
        let mut popup_data = vec![0; 3 * 3 * 4];
        for y in 0..3 {
            for x in 0..3 {
                write_pixel(&mut popup_data, 3, x, y, pixel((y * 3 + x) as u8));
            }
        }

        composite_popup(
            &mut DestBuffer {
                data: &mut dst_data,
                width: 2,
                height: 2,
            },
            &PopupBuffer {
                data: &popup_data,
                width: 3,
                height: 3,
                x: -1,
                y: -1,
            },
        );

        assert_eq!(read_pixel(&dst_data, 2, 0, 0), pixel(4));
        assert_eq!(read_pixel(&dst_data, 2, 1, 0), pixel(5));
        assert_eq!(read_pixel(&dst_data, 2, 0, 1), pixel(7));
        assert_eq!(read_pixel(&dst_data, 2, 1, 1), pixel(8));
    }

    #[test]
    fn clips_popup_at_destination_edge() {
        let mut dst_data = vec![0; 2 * 2 * 4];
        let popup_data = vec![9; 2 * 2 * 4];

        composite_popup(
            &mut DestBuffer {
                data: &mut dst_data,
                width: 2,
                height: 2,
            },
            &PopupBuffer {
                data: &popup_data,
                width: 2,
                height: 2,
                x: 1,
                y: 1,
            },
        );

        assert_eq!(read_pixel(&dst_data, 2, 1, 1), [9, 9, 9, 9]);
        assert_eq!(read_pixel(&dst_data, 2, 0, 0), [0, 0, 0, 0]);
        assert_eq!(read_pixel(&dst_data, 2, 1, 0), [0, 0, 0, 0]);
        assert_eq!(read_pixel(&dst_data, 2, 0, 1), [0, 0, 0, 0]);
    }

    #[test]
    fn leaves_destination_unchanged_when_popup_is_not_visible() {
        let mut dst_data = vec![7; 2 * 2 * 4];
        let original = dst_data.clone();
        let popup_data = vec![9; 2 * 2 * 4];

        composite_popup(
            &mut DestBuffer {
                data: &mut dst_data,
                width: 2,
                height: 2,
            },
            &PopupBuffer {
                data: &popup_data,
                width: 2,
                height: 2,
                x: 2,
                y: 0,
            },
        );

        assert_eq!(dst_data, original);
    }

    #[test]
    fn skips_rows_that_exceed_buffer_lengths() {
        let mut dst_data = vec![0; 2 * 2 * 4 - 1];
        let popup_data = vec![9; 2 * 2 * 4 - 1];

        composite_popup(
            &mut DestBuffer {
                data: &mut dst_data,
                width: 2,
                height: 2,
            },
            &PopupBuffer {
                data: &popup_data,
                width: 2,
                height: 2,
                x: 0,
                y: 0,
            },
        );

        assert_eq!(&dst_data[..8], &[9; 8]);
        assert_eq!(&dst_data[8..], &[0; 7]);
    }
}
