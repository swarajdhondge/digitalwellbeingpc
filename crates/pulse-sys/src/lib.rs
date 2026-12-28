//! The system part contract: the trait, the capability list, and the fake system part.
//!
//! `spec/system-part.md` is the written form. `spec/door.md` follows it (the stage 0 review settled the 11 places
//! where the two differed).

pub mod caps;
pub mod fake;
pub mod icon;
pub mod types;

pub use caps::{Capability, CapabilityList, SysItem};
pub use icon::AppIcon;
pub use types::*;

use pulse_types::helper::{DoClearAlert, DoCloseApp, DoMinimizeApp, DoPlaySound, DoScreenAction, DoShowAlert, DoTrayState};

/// How long a query may block before it gives `SysError::Timeout`, in milliseconds.
pub const QUERY_TIMEOUT_MS: u64 = 2_000;
/// How long `start` may block, in milliseconds.
pub const START_TIMEOUT_MS: u64 = 10_000;

/// One system part. It is used from one thread (the thread of the helper loop), so it needs no `Sync`.
/// The trait is object safe: the core holds a `Box<dyn SystemPart>`.
///
/// Events are received by `poll_event`, a call that never blocks. Why: a test can drive it in a plain loop with no
/// thread and no timer, and the order of events is then fixed. A real part keeps its own thread or message loop
/// (rule 6 of the contract), puts events in a queue, and `poll_event` takes the next one. The helper loop sleeps
/// on its own wake-up and calls `poll_event` until it gives `None`.
///
/// Which calls may block:
/// - `start`: up to `START_TIMEOUT_MS`.
/// - `poll_event`: never.
/// - `request_sound`: it hands the work to the system and returns at once; the reading is a `Sound` event.
/// - The queries `front_app_now`, `local_offset`, `idle_seconds_now`: up to `QUERY_TIMEOUT_MS`, then
///   `SysError::Timeout`. They must never hang.
/// - The other commands: they hand the work to the system and return at once (under 100 ms). A command that has a
///   `command_id` gets its result later as a `CommandResult` event.
///
/// A command to an item that is `no` in the capability list gives `SysError::NotSupported`.
pub trait SystemPart {
    /// Start the system part and give the capability list (rule 4).
    fn start(&mut self) -> Result<CapabilityList, SysError>;

    /// The next event that is ready, or `None`. Never blocks.
    fn poll_event(&mut self) -> Option<SysEvent>;

    /// Replace the list of idle thresholds, in seconds. Each threshold that the user passes gives one
    /// `IdleThresholdPassed`; the first input after that gives `InputReturned`. A threshold that is already
    /// passed when it is registered gives its notice at once, with the time it was passed.
    fn register_idle_thresholds(&mut self, seconds: &[u32]) -> Result<(), SysError>;

    /// Turn the watch of the system's own focus mode on or off (the door's `do.os_focus_watch`). A system part that has no
    /// such mode, or no timer for it, keeps the default and does nothing.
    fn watch_os_focus(&mut self, _on: bool) -> Result<(), SysError> {
        Ok(())
    }

    /// Turn the read of the address bar of the front browser on or off (the door's `do.site_watch`, website time). A system
    /// part that cannot read an address bar (every part but Windows) keeps the default and does nothing.
    fn watch_websites(&mut self, _on: bool) -> Result<(), SysError> {
        Ok(())
    }

    /// The front app now (2.2).
    fn front_app_now(&mut self) -> Result<Timed<FrontApp>, SysError>;

    /// The local offset in minutes for a UTC moment (2.5).
    fn local_offset(&mut self, utc_ms: i64) -> Result<i32, SysError>;

    /// The icon of an app: the program's own icon on Windows (from `path`), the icon of the `.app` bundle on macOS (from `path`, else the
    /// bundle id), the `Icon=` of its desktop file on Linux (from the app key). `None` when the system has none for it (also the default: the fake). It reads files and may take some
    /// milliseconds, so the helper asks once for each app. Never a path in the answer, only the image.
    fn app_icon(&mut self, _app: &pulse_types::model::AppKey, _path: Option<&str>) -> Option<AppIcon> {
        None
    }

    /// Seconds since the last input (optional item, 2.3). `NotSupported` where the system gives none.
    fn idle_seconds_now(&mut self) -> Result<Timed<u32>, SysError>;

    /// Ask for one sound reading (2.7, the door's `do.poll` with `sound`). The answer is a `Sound` event, later.
    /// A system part that sends its sound readings with no request (the fake, from its script) keeps the default.
    fn request_sound(&mut self) -> Result<(), SysError> {
        Err(SysError::NotSupported(SysItem::SoundLevel))
    }

    fn show_alert(&mut self, command: DoShowAlert) -> Result<(), SysError>;
    fn clear_alert(&mut self, command: DoClearAlert) -> Result<(), SysError>;
    /// Play one short system sound (`do.play_sound`; system part 2.8). The capability item is `Alerts`.
    /// A part that has no sound keeps the default.
    fn play_sound(&mut self, _command: DoPlaySound) -> Result<(), SysError> {
        Err(SysError::NotSupported(SysItem::Alerts))
    }
    fn minimize_app(&mut self, command: DoMinimizeApp) -> Result<(), SysError>;
    fn close_app(&mut self, command: DoCloseApp) -> Result<(), SysError>;
    fn set_tray(&mut self, command: DoTrayState) -> Result<(), SysError>;
    fn screen_action(&mut self, command: DoScreenAction) -> Result<(), SysError>;
}
