//! Convert Godot's (start, length) to CEF's UTF-16 composition offsets.

use godot::prelude::Vector2i;

/// Godot 4.6 passes through Cocoa's NSRange on macOS. Windows, X11 and Wayland
/// supply character offsets. Clamp stale offsets to complete code points.
pub(super) fn ranges(text: &str, selection: Vector2i, native_utf16: bool) -> (u32, cef::Range) {
    // Wayland reports a negative length for a backward selection.
    let anchor = selection.x;
    let focus = anchor.saturating_add(selection.y);
    let start = anchor.min(focus).max(0) as u32;
    let end = anchor.max(focus).max(0) as u32;
    let mut range = cef::Range { from: 0, to: 0 };
    let mut native = 0;
    let mut utf16 = 0;
    for ch in text.chars() {
        let width = ch.len_utf16() as u32;
        native += if native_utf16 { width } else { 1 };
        utf16 += width;
        if native <= start {
            range.from = utf16;
        }
        if native <= end {
            range.to = utf16;
        }
    }
    (utf16, range)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret_and_selection_use_utf16_endpoints_and_cover_the_whole_preedit() {
        for (text, start, length, native_utf16, expected) in [
            ("abc", 2, 0, false, (3, 2, 2)),
            ("雪😀", 2, 0, false, (3, 3, 3)),
            ("雪😀x", 1, 1, false, (4, 1, 3)),
            ("雪😀x", 2, -1, false, (4, 1, 3)),
            ("雪😀x", 2, i32::MIN, false, (4, 0, 3)),
            ("雪😀x", 1, 2, true, (4, 1, 3)),
            ("雪😀x", 3, 0, true, (4, 3, 3)),
            ("雪😀x", 2, 0, true, (4, 1, 1)),
            ("", 4, 2, false, (0, 0, 0)),
            ("a", -1, -1, false, (1, 0, 0)),
            ("😀", i32::MAX, i32::MAX, true, (2, 2, 2)),
        ] {
            let (len, selection) = ranges(text, Vector2i::new(start, length), native_utf16);
            assert_eq!((len, selection.from, selection.to), expected, "{text:?}");
        }
    }
}
