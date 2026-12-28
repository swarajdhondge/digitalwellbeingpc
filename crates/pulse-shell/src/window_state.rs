//! The place and size of the main window (checklist rows 199 and 200: `SaveAndLoadWindowState_RoundTrips` and
//! `SaveAndLoadWindowState_Maximized`). 2.x kept five values (left, top, width, height, maximized) together, and loaded
//! nothing when the width was missing. Pulse 3 keeps them as one text in the setting `device.ui.window_state`, written
//! with the door call `settings.set` (field `window_state`; `spec/data-format.md` 3.5).

/// The size and place of 2.x when nothing is saved (`WindowLeft` 100, `WindowTop` 100, `WindowWidth` 1100, `WindowHeight`
/// 750).
pub const DEFAULT: WindowState = WindowState { left: 100, top: 100, width: 1100, height: 750, maximized: false };

/// The smallest and largest size that is read back. A text outside it is not a state that this shell wrote.
const MIN_SIDE: u32 = 100;
const MAX_SIDE: u32 = 20_000;
/// A window needs this much of its top edge on a screen, or a person cannot grab it.
const GRAB_WIDTH: i64 = 100;
const GRAB_HEIGHT: i64 = 40;

/// Pixels of the screen (physical, not scaled).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowState {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

/// A screen, in the same pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Screen {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

impl WindowState {
    /// `left=<n>;top=<n>;width=<n>;height=<n>;maximized=<0 or 1>`
    pub fn to_text(&self) -> String {
        format!("left={};top={};width={};height={};maximized={}", self.left, self.top, self.width, self.height, u8::from(self.maximized))
    }

    /// Read the text back. `None` when nothing is saved (an empty text, or no width, as in 2.x) or when the text is not
    /// one that [`WindowState::to_text`] writes. A bad text is never repaired: the window then opens with the default.
    pub fn from_text(text: &str) -> Option<WindowState> {
        let (mut left, mut top, mut width, mut height, mut maximized) = (None, None, None, None, None);
        for part in text.split(';') {
            let (key, value) = part.split_once('=')?;
            match key {
                "left" => left = Some(value.parse::<i32>().ok()?),
                "top" => top = Some(value.parse::<i32>().ok()?),
                "width" => width = Some(value.parse::<u32>().ok()?),
                "height" => height = Some(value.parse::<u32>().ok()?),
                "maximized" => {
                    maximized = Some(match value {
                        "0" => false,
                        "1" => true,
                        _ => return None,
                    })
                }
                _ => return None,
            }
        }
        let (width, height) = (width?, height?);
        if !(MIN_SIDE..=MAX_SIDE).contains(&width) || !(MIN_SIDE..=MAX_SIDE).contains(&height) {
            return None;
        }
        Some(WindowState { left: left?, top: top?, width, height, maximized: maximized? })
    }

    /// Keep the window on a screen. A window whose top edge is not on any screen (a screen that was unplugged, a resolution
    /// that became smaller) is made no bigger than the first screen and put in its middle.
    pub fn fit(self, screens: &[Screen]) -> WindowState {
        let Some(first) = screens.first() else { return self };
        let grabbable = screens.iter().any(|s| {
            let overlap_w = overlap(i64::from(self.left), i64::from(self.width), i64::from(s.left), i64::from(s.width));
            let overlap_h = overlap(i64::from(self.top), i64::from(self.height).min(GRAB_HEIGHT), i64::from(s.top), i64::from(s.height));
            overlap_w >= GRAB_WIDTH.min(i64::from(self.width)) && overlap_h >= GRAB_HEIGHT.min(i64::from(self.height))
        });
        if grabbable {
            return self;
        }
        let width = self.width.min(first.width);
        let height = self.height.min(first.height);
        WindowState {
            left: first.left + ((first.width - width) / 2) as i32,
            top: first.top + ((first.height - height) / 2) as i32,
            width,
            height,
            maximized: self.maximized,
        }
    }
}

/// How much of the span `a0..a0+alen` lies inside the span `b0..b0+blen`.
fn overlap(a0: i64, alen: i64, b0: i64, blen: i64) -> i64 {
    (a0 + alen).min(b0 + blen) - a0.max(b0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> Screen {
        Screen { left: 0, top: 0, width: 1920, height: 1080 }
    }

    /// Row 199, `SaveAndLoadWindowState_RoundTrips`: position and size round-trip.
    #[test]
    fn save_and_load_window_state_round_trips() {
        let state = WindowState { left: 240, top: -30, width: 900, height: 640, maximized: false };
        assert_eq!(WindowState::from_text(&state.to_text()), Some(state));
        let text = state.to_text();
        assert_eq!(text, "left=240;top=-30;width=900;height=640;maximized=0");
        assert_eq!(WindowState::from_text(&DEFAULT.to_text()), Some(DEFAULT));
    }

    /// Row 200, `SaveAndLoadWindowState_Maximized`: the maximized flag round-trips.
    #[test]
    fn save_and_load_window_state_maximized() {
        let state = WindowState { left: 10, top: 20, width: 1200, height: 800, maximized: true };
        let back = WindowState::from_text(&state.to_text()).unwrap();
        assert!(back.maximized);
        assert_eq!(back, state);
        let normal = WindowState { maximized: false, ..state };
        assert!(!WindowState::from_text(&normal.to_text()).unwrap().maximized);
    }

    /// 2.x: "If WindowWidth is absent, no window state is loaded."
    #[test]
    fn nothing_saved_loads_nothing() {
        assert_eq!(WindowState::from_text(""), None);
        assert_eq!(WindowState::from_text("left=1;top=2;height=700;maximized=0"), None);
    }

    #[test]
    fn a_text_that_is_not_ours_loads_nothing() {
        for bad in [
            "garbage",
            "left=1;top=2;width=900;height=700",
            "left=a;top=2;width=900;height=700;maximized=0",
            "left=1;top=2;width=900;height=700;maximized=2",
            "left=1;top=2;width=0;height=700;maximized=0",
            "left=1;top=2;width=900;height=99999;maximized=0",
            "left=1;top=2;width=900;height=700;maximized=0;extra=1",
            "left=1;top=2;width=-900;height=700;maximized=0",
        ] {
            assert_eq!(WindowState::from_text(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_window_on_a_screen_stays_where_it_is() {
        let s = WindowState { left: 1800, top: 900, width: 900, height: 700, maximized: false };
        assert_eq!(s.fit(&[screen()]), s, "its top left corner is on the screen, the rest hangs over");
        assert_eq!(DEFAULT.fit(&[screen()]), DEFAULT);
    }

    #[test]
    fn a_window_on_a_screen_that_is_gone_moves_to_the_first_screen() {
        let s = WindowState { left: 2500, top: 100, width: 1100, height: 750, maximized: true };
        let fitted = s.fit(&[screen()]);
        assert_eq!(fitted, WindowState { left: 410, top: 165, width: 1100, height: 750, maximized: true });
        let too_big = WindowState { left: -5000, top: 0, width: 3000, height: 2000, maximized: false };
        let fitted = too_big.fit(&[screen()]);
        assert_eq!((fitted.width, fitted.height), (1920, 1080));
        assert_eq!((fitted.left, fitted.top), (0, 0));
    }

    #[test]
    fn a_second_screen_counts() {
        let second = Screen { left: 1920, top: 0, width: 1280, height: 1024 };
        let s = WindowState { left: 2000, top: 50, width: 900, height: 700, maximized: false };
        assert_eq!(s.fit(&[screen(), second]), s);
    }

    #[test]
    fn with_no_screen_list_nothing_changes() {
        assert_eq!(DEFAULT.fit(&[]), DEFAULT);
    }
}
