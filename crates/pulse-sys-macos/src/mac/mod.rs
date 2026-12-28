//! The macOS system part: [`MacSystemPart`] implements `pulse_sys::SystemPart` for macOS.
//!
//! Threads (system part rule 6: every call into one API on the thread that API demands):
//! - the **main thread** runs [`MainLoop::run`] (`ui.rs`): `NSWorkspace`, the distributed notifications and the idle waits.
//! - the thread of the helper loop holds the [`MacSystemPart`] and calls the queries `front_app_now`, `idle_seconds_now` and
//!   `local_offset`, which only read.
//!
//! Every event carries the two times of rule 2 (`clock.rs`).

mod audio;
mod clock;
mod ffi;
mod icon;
mod locale;
mod notify;
mod tray;
mod ui;
mod windows;

pub use clock::times_now;
pub use locale::language_tag;
pub use notify::wait_for_click;
pub use ui::{MainLoop, Waker};

use crate::caps::macos_capabilities;
use pulse_sys::{
    Capability, CapabilityList, FrontApp, SysError, SysEvent, SystemPart, SysItem, Timed, START_TIMEOUT_MS,
};
use pulse_types::helper::{DoClearAlert, DoCloseApp, DoMinimizeApp, DoScreenAction, DoShowAlert, DoTrayState};
use std::sync::Arc;
use std::time::Duration;
use ui::Shared;

pub struct MacSystemPart {
    shared: Arc<Shared>,
    capabilities: CapabilityList,
    started: bool,
    sound: Option<audio::Worker>,
}

impl MacSystemPart {
    /// Make the system part and the run loop that serves it. The caller gives the loop to the main thread and the part to
    /// the helper loop. `waker` is called (from any thread) whenever an event is waiting.
    pub fn new(waker: Option<Waker>) -> (MacSystemPart, MainLoop) {
        let shared = Shared::new(waker);
        (
            MacSystemPart { shared: shared.clone(), capabilities: macos_capabilities(), started: false, sound: None },
            MainLoop { shared },
        )
    }
}

impl MacSystemPart {
    /// Sound: a Mac with no output device has no sound rows at all (`no`); macOS gives no peak meter and no
    /// list of playing apps, so the level is `limited` and the app item is `no`.
    fn start_sound(&mut self) {
        let sound_items = [SysItem::SoundLevel, SysItem::SoundDeviceKind, SysItem::SoundPerApp];
        match audio::probe() {
            None => {
                for item in sound_items {
                    self.capabilities.set(item, Capability::No);
                }
            }
            Some(volume_readable) => {
                if !volume_readable {
                    for item in sound_items {
                        self.capabilities.set(item, Capability::No);
                    }
                    return;
                }
                match audio::Worker::start(self.shared.clone()) {
                    Ok(w) => {
                        self.sound = Some(w);
                        self.capabilities.set(SysItem::SoundDeviceKind, Capability::Yes);
                        self.capabilities.set(SysItem::SoundLevel, crate::caps::sound_level_limited());
                    }
                    Err(text) => {
                        eprintln!("pulse-helper: sound is not available: {text}");
                        for item in sound_items {
                            self.capabilities.set(item, Capability::No);
                        }
                    }
                }
            }
        }
    }
}

impl SystemPart for MacSystemPart {
    fn start(&mut self) -> Result<CapabilityList, SysError> {
        if self.started {
            return Ok(self.capabilities.clone());
        }
        match self.shared.wait_ready(Duration::from_millis(START_TIMEOUT_MS)) {
            Ok(()) => {}
            Err(Some(text)) => return Err(SysError::Failed(text)),
            Err(None) => return Err(SysError::Timeout),
        }
        // The items that depend on what this Mac gives (a fault is reported, never hidden: rule 7).
        if clock::idle_ms().is_none() {
            self.capabilities.set(SysItem::IdleSecondsQuery, Capability::No);
        }
        if windows::on_screen().is_none() || windows::displays().is_empty() {
            self.capabilities.set(
                SysItem::FullScreen,
                Capability::Limited {
                    reason: "macOS would not give the size of the windows, so Pulse cannot see a full-screen video.".to_string(),
                    missing: "the window list of macOS".to_string(),
                },
            );
        }
        // Alerts: they need the app bundle, and the person's permission. The menu bar icon needs a window session.
        if !notify::has_bundle() {
            for item in notify::ITEMS {
                self.capabilities.set(item, notify::no_bundle());
            }
        } else if self.shared.alerts_state() == Some(false) {
            for item in notify::ITEMS {
                self.capabilities.set(item, notify::off_in_settings());
            }
        }
        if !self.shared.gui() {
            self.capabilities.set(
                SysItem::Tray,
                Capability::Limited {
                    reason: "There is no window session, so Pulse has no menu bar icon.".to_string(),
                    missing: "a window session".to_string(),
                },
            );
        }
        self.start_sound();
        self.shared.set_caps(self.capabilities.clone());
        self.started = true;
        Ok(self.capabilities.clone())
    }

    fn request_sound(&mut self) -> Result<(), SysError> {
        match &self.sound {
            Some(w) if w.request() => Ok(()),
            Some(_) => Err(SysError::Failed("the sound thread is not running".to_string())),
            None => Err(SysError::NotSupported(SysItem::SoundLevel)),
        }
    }

    fn poll_event(&mut self) -> Option<SysEvent> {
        self.shared.pop()
    }

    fn register_idle_thresholds(&mut self, seconds: &[u32]) -> Result<(), SysError> {
        if seconds.contains(&0) {
            return Err(SysError::Failed("an idle threshold must be at least 1 second".to_string()));
        }
        self.shared.set_thresholds(seconds.to_vec());
        Ok(())
    }

    fn app_icon(&mut self, app: &pulse_types::model::AppKey, path: Option<&str>) -> Option<pulse_sys::AppIcon> {
        icon::app_icon(app.as_str(), path)
    }

    fn front_app_now(&mut self) -> Result<Timed<FrontApp>, SysError> {
        let at = clock::times_now();
        Ok(Timed { at, value: ui::front_now() })
    }

    fn local_offset(&mut self, utc_ms: i64) -> Result<i32, SysError> {
        clock::offset_min_at(utc_ms).ok_or_else(|| SysError::Failed("macOS could not give the time zone offset".to_string()))
    }

    fn idle_seconds_now(&mut self) -> Result<Timed<u32>, SysError> {
        let at = clock::times_now();
        let ms = clock::idle_ms().ok_or_else(|| SysError::Failed("macOS would not tell the time of the last input".to_string()))?;
        Ok(Timed { at, value: (ms / 1000).min(u64::from(u32::MAX)) as u32 })
    }

    // The commands below that are not built (the list says `no`): the helper loop turns the refusal into the
    // `sys.command_result` with the outcome `not_supported`.

    fn show_alert(&mut self, c: DoShowAlert) -> Result<(), SysError> {
        // macOS takes the alert and the result of the command goes out as an event (`notify::show`).
        notify::show(&self.shared, c.command_id, &c.alert_id, c.kind, c.click, &c.title, &c.body, c.sound).map_err(SysError::Failed)
    }

    fn clear_alert(&mut self, c: DoClearAlert) -> Result<(), SysError> {
        notify::hide(&self.shared, c.command_id, &c.alert_id).map_err(SysError::Failed)
    }

    fn minimize_app(&mut self, _c: DoMinimizeApp) -> Result<(), SysError> {
        Err(SysError::NotSupported(SysItem::MinimizeApp))
    }

    fn close_app(&mut self, _c: DoCloseApp) -> Result<(), SysError> {
        Err(SysError::NotSupported(SysItem::CloseApp))
    }

    fn set_tray(&mut self, c: DoTrayState) -> Result<(), SysError> {
        // The main thread shows it and sends the result of the command as an event.
        if self.shared.set_tray(c) { Ok(()) } else { Err(SysError::NotSupported(SysItem::Tray)) }
    }

    fn screen_action(&mut self, c: DoScreenAction) -> Result<(), SysError> {
        let item = match c.action {
            pulse_types::helper::ScreenAction::Lock => SysItem::LockScreen,
            _ => SysItem::GreyScreen,
        };
        Err(SysError::NotSupported(item))
    }
}

impl Drop for MacSystemPart {
    fn drop(&mut self) {
        self.sound = None;
        // The main thread leaves its loop, and removes its notices on its own thread.
        self.shared.stop();
    }
}
