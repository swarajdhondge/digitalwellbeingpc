//! The full-screen state of the front app (`spec/system-part.md` 2.6), with no system call.
//!
//! macOS gives the bounds of the windows of other apps without a permission (the names of the windows need the Screen
//! Recording permission, the bounds do not). The rule: the front app has a normal window (layer 0) that covers a whole
//! display. A window that is only zoomed leaves the menu bar out, so it does not cover the display. The run in the test machine
//! (the test script) checks the rule against a real window; a Mac that does not give the bounds makes the item
//! `limited` at start.

/// A rectangle in points, as CoreGraphics gives it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// One window of the window list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WinInfo {
    pub pid: i32,
    /// 0 is the layer of normal windows. The menu bar, the Dock and overlays have other layers.
    pub layer: i64,
    pub bounds: Rect,
}

/// How far two edges may differ and still be the same, in points.
const TOLERANCE: f64 = 1.0;

fn same(a: &Rect, b: &Rect) -> bool {
    (a.x - b.x).abs() <= TOLERANCE && (a.y - b.y).abs() <= TOLERANCE && (a.w - b.w).abs() <= TOLERANCE && (a.h - b.h).abs() <= TOLERANCE
}

/// True when the app `pid` has a normal window that covers a whole display.
pub fn is_fullscreen(windows: &[WinInfo], pid: i32, displays: &[Rect]) -> bool {
    windows.iter().filter(|w| w.pid == pid && w.layer == 0).any(|w| displays.iter().any(|d| same(&w.bounds, d)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISPLAY: Rect = Rect { x: 0.0, y: 0.0, w: 1512.0, h: 982.0 };
    const SECOND: Rect = Rect { x: 1512.0, y: 0.0, w: 1920.0, h: 1080.0 };

    fn win(pid: i32, layer: i64, bounds: Rect) -> WinInfo {
        WinInfo { pid, layer, bounds }
    }

    #[test]
    fn a_window_that_covers_a_display_is_full_screen() {
        assert!(is_fullscreen(&[win(7, 0, DISPLAY)], 7, &[DISPLAY]));
        // the second display counts too, and half a point of difference is the same edge
        assert!(is_fullscreen(&[win(7, 0, Rect { x: 1512.5, y: 0.0, w: 1920.0, h: 1080.0 })], 7, &[DISPLAY, SECOND]));
    }

    #[test]
    fn a_zoomed_window_that_leaves_the_menu_bar_out_is_not_full_screen() {
        let zoomed = Rect { x: 0.0, y: 38.0, w: 1512.0, h: 944.0 };
        assert!(!is_fullscreen(&[win(7, 0, zoomed)], 7, &[DISPLAY]));
    }

    #[test]
    fn only_a_window_of_the_front_app_on_layer_zero_counts() {
        assert!(!is_fullscreen(&[win(8, 0, DISPLAY)], 7, &[DISPLAY]), "another app");
        assert!(!is_fullscreen(&[win(7, 25, DISPLAY)], 7, &[DISPLAY]), "an overlay layer");
        assert!(!is_fullscreen(&[], 7, &[DISPLAY]));
        assert!(!is_fullscreen(&[win(7, 0, DISPLAY)], 7, &[]), "no display known");
    }
}
