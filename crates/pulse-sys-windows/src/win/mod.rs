//! The Windows system part: [`WindowsSystemPart`] implements `pulse_sys::SystemPart` for Windows.
//!
//! Threads (system part rule 6: every call into one API on the thread that API demands):
//! - the **UI thread** (`ui.rs`): the foreground hook, the hidden window for session, power and time messages, and
//!   the idle timers. Installs and removes the hook on that one thread.
//! - the **sound thread** (`audio.rs`): Core Audio through COM.
//! - the **toast thread** (`toast.rs`): WinRT notifications and the COM activator for clicks.
//! - the **focus thread** (`os_focus.rs`): reads the focus mode of Windows every 2 seconds.
//! - the **website thread** (`websites.rs`): reads the address bar of the front browser every 7 s while the watch is on.
//! - the caller's thread (the helper loop): the queries `front_app_now`, `idle_seconds_now`, `local_offset`, which
//!   only read.
//!
//! Every event carries the two times of rule 2 (`clock.rs`).

mod audio;
mod clock;
mod com;
mod icon;
mod minimize;
pub mod os_focus;
pub mod package;
mod process;
mod screen;
pub mod toast;
mod tray;
mod ui;
mod websites;

pub use clock::{mono_ms, times_now};
pub use ui::Waker;

use crate::caps::windows_capabilities;
use pulse_sys::{
    Capability, CapabilityList, FrontApp, SysError, SysEvent, SysEventKind, SysItem, SystemPart, Timed,
};
use pulse_types::helper::{CommandOutcome, DoClearAlert, DoCloseApp, DoMinimizeApp, DoPlaySound, DoScreenAction, DoShowAlert, DoTrayState, PlayCue};
use std::sync::Arc;
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::Duration;
use ui::Shared;

pub struct WindowsSystemPart {
    shared: Arc<Shared>,
    ui: Option<JoinHandle<()>>,
    sound: Option<audio::Worker>,
    toaster: Option<toast::Toaster>,
    screen: Option<screen::Screen>,
    os_focus: Option<os_focus::Watcher>,
    websites: Option<websites::Watcher>,
    /// This Windows has the focus mode and the support check passed.
    os_focus_supported: bool,
    capabilities: CapabilityList,
}

impl WindowsSystemPart {
    /// `waker` is called (from any thread) whenever an event is waiting, so that the helper loop sleeps until then.
    pub fn new(waker: Option<Waker>) -> Self {
        WindowsSystemPart {
            shared: Shared::new(waker),
            ui: None,
            sound: None,
            toaster: None,
            screen: None,
            os_focus: None,
            websites: None,
            os_focus_supported: false,
            capabilities: windows_capabilities(),
        }
    }

    fn not_supported(&mut self, item: SysItem, command_id: u64) -> Result<(), SysError> {
        let err = SysError::NotSupported(item);
        self.shared.push_now(SysEventKind::CommandResult {
            command_id,
            outcome: CommandOutcome::NotSupported,
            detail: err.to_string(),
        });
        Err(err)
    }
}

impl SystemPart for WindowsSystemPart {
    fn start(&mut self) -> Result<CapabilityList, SysError> {
        if self.ui.is_some() {
            return Ok(self.capabilities.clone());
        }
        let (ready_tx, ready_rx) = mpsc::channel();
        let shared = self.shared.clone();
        let join = std::thread::Builder::new()
            .name("pulse-ui".into())
            .spawn(move || ui::run(shared, ready_tx))
            .map_err(|e| SysError::Failed(format!("the UI thread did not start: {e}")))?;
        match ready_rx.recv_timeout(Duration::from_millis(pulse_sys::START_TIMEOUT_MS)) {
            Ok(Ok(())) => self.ui = Some(join),
            Ok(Err(text)) => return Err(SysError::Failed(text)),
            Err(_) => return Err(SysError::Timeout),
        }

        // Sound: one thread with COM.
        match audio::Worker::start(self.shared.clone()) {
            Ok(w) => self.sound = Some(w),
            Err(text) => {
                eprintln!("pulse-helper: sound is not available: {text}");
                for item in [SysItem::SoundLevel, SysItem::SoundDeviceKind, SysItem::SoundPerApp] {
                    self.capabilities.set(item, Capability::No);
                }
            }
        }
        // Alerts: the notification identity, the click handler and the toast classes.
        match toast::Toaster::start(self.shared.clone()) {
            Ok(t) => self.toaster = Some(t),
            Err(text) => {
                eprintln!("pulse-helper: alerts are not available: {text}");
                let limited = Capability::Limited {
                    reason: "Windows would not let Pulse show notifications.".to_string(),
                    missing: "Windows notifications".to_string(),
                };
                self.capabilities.set(SysItem::Alerts, limited.clone());
                self.capabilities.set(SysItem::AlertClick, limited);
            }
        }
        // Screen actions: `yes` only after the system test passed (`crate::caps::screen_actions_proven`).
        if crate::caps::screen_actions_proven() {
            match screen::Screen::start(self.shared.clone()) {
                Ok(s) => {
                    self.shared.set_screen_release(s.release_handle());
                    self.screen = Some(s);
                    self.capabilities.set(SysItem::LockScreen, Capability::Yes);
                    self.capabilities.set(SysItem::GreyScreen, Capability::Yes);
                }
                Err(text) => {
                    eprintln!("pulse-helper: screen actions are not available: {text}");
                    self.capabilities.set(SysItem::LockScreen, Capability::No);
                    self.capabilities.set(SysItem::GreyScreen, Capability::No);
                }
            }
        }

        // The focus mode of Windows: `no` where this Windows has none, `limited` where a call failed.
        // The thread runs only while the service asks for it (`watch_os_focus`): Windows has no event for this mode, so
        // the thread reads it every 2 s. Here it starts once to learn the support, then stops.
        match os_focus::Watcher::start(self.shared.clone()) {
            Ok(mut w) => {
                w.stop();
                self.os_focus_supported = true;
            }
            Err(os_focus::Support::No) => self.capabilities.set(SysItem::OsFocus, Capability::No),
            Err(why) => {
                eprintln!("pulse-helper: the focus mode of Windows is not available: {why:?}");
                self.capabilities.set(
                    SysItem::OsFocus,
                    Capability::Limited {
                        reason: "Windows would not tell Pulse when its Focus mode is on.".to_string(),
                        missing: "Windows Focus".to_string(),
                    },
                );
            }
        }
        Ok(self.capabilities.clone())
    }

    fn watch_os_focus(&mut self, on: bool) -> Result<(), SysError> {
        if !self.os_focus_supported {
            return Ok(());
        }
        match (on, self.os_focus.is_some()) {
            (true, false) => match os_focus::Watcher::start(self.shared.clone()) {
                Ok(w) => self.os_focus = Some(w),
                Err(why) => return Err(SysError::Failed(format!("the focus mode of Windows could not be watched: {why:?}"))),
            },
            (false, true) => {
                if let Some(mut w) = self.os_focus.take() {
                    w.stop();
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn watch_websites(&mut self, on: bool) -> Result<(), SysError> {
        match (on, self.websites.is_some()) {
            (true, false) => match websites::Watcher::start(self.shared.clone()) {
                Ok(w) => self.websites = Some(w),
                Err(why) => return Err(SysError::Failed(format!("the address bar of the browser could not be watched: {why}"))),
            },
            (false, true) => {
                if let Some(mut w) = self.websites.take() {
                    w.stop();
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn poll_event(&mut self) -> Option<SysEvent> {
        self.shared.pop()
    }

    fn register_idle_thresholds(&mut self, seconds: &[u32]) -> Result<(), SysError> {
        if seconds.contains(&0) {
            return Err(SysError::Failed("an idle threshold must be at least 1 second".to_string()));
        }
        self.shared.set_thresholds(seconds.to_vec());
        if self.shared.post(ui::WM_APP_IDLE) { Ok(()) } else { Err(SysError::Failed("the UI thread is not running".to_string())) }
    }

    fn front_app_now(&mut self) -> Result<Timed<FrontApp>, SysError> {
        let at = clock::times_now();
        let value = ui::resolve_window(process::foreground_window());
        Ok(Timed { at, value })
    }

    fn app_icon(&mut self, _app: &pulse_types::model::AppKey, path: Option<&str>) -> Option<pulse_sys::AppIcon> {
        icon::app_icon(path?)
    }

    fn local_offset(&mut self, utc_ms: i64) -> Result<i32, SysError> {
        clock::offset_min_at(utc_ms).ok_or_else(|| SysError::Failed("Windows could not give the time zone offset".to_string()))
    }

    fn idle_seconds_now(&mut self) -> Result<Timed<u32>, SysError> {
        let at = clock::times_now();
        let ms = process::idle_ms().ok_or_else(|| SysError::Failed("Windows would not tell the time of the last input".to_string()))?;
        Ok(Timed { at, value: (ms / 1000).min(u64::from(u32::MAX)) as u32 })
    }

    fn request_sound(&mut self) -> Result<(), SysError> {
        match &self.sound {
            Some(w) if w.request() => Ok(()),
            Some(_) => Err(SysError::Failed("the sound thread is not running".to_string())),
            None => Err(SysError::NotSupported(SysItem::SoundLevel)),
        }
    }

    fn show_alert(&mut self, c: DoShowAlert) -> Result<(), SysError> {
        match &self.toaster {
            Some(t) if t.show(c.command_id, c.alert_id, c.kind, c.click, c.title, c.body, c.sound, c.buttons.into_iter().map(|b| (b.id, b.text)).collect()) => Ok(()),
            Some(_) => Err(SysError::Failed("the notification thread is not running".to_string())),
            None => self.not_supported(SysItem::Alerts, c.command_id),
        }
    }

    fn play_sound(&mut self, c: DoPlaySound) -> Result<(), SysError> {
        // `SystemSounds.Asterisk` of 2.x is `MessageBeep(MB_ICONASTERISK)`. It returns at once; the result goes out now.
        let (outcome, detail) = match c.cue {
            PlayCue::FocusCompleted => {
                // SAFETY: MessageBeep takes only a number and has no pointers.
                let ok = unsafe { windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(windows_sys::Win32::UI::WindowsAndMessaging::MB_ICONASTERISK) };
                if ok != 0 { (CommandOutcome::Done, String::new()) } else { (CommandOutcome::Failed, "Windows would not play the sound".to_string()) }
            }
            PlayCue::Unknown => (CommandOutcome::NotSupported, "this build does not know the sound".to_string()),
        };
        self.shared.push_now(SysEventKind::CommandResult { command_id: c.command_id, outcome, detail });
        Ok(())
    }

    fn clear_alert(&mut self, c: DoClearAlert) -> Result<(), SysError> {
        match &self.toaster {
            Some(t) if t.hide(c.command_id, c.alert_id) => Ok(()),
            Some(_) => Err(SysError::Failed("the notification thread is not running".to_string())),
            None => self.not_supported(SysItem::Alerts, c.command_id),
        }
    }

    fn minimize_app(&mut self, c: DoMinimizeApp) -> Result<(), SysError> {
        minimize::start(self.shared.clone(), c.command_id, c.app);
        Ok(())
    }

    fn close_app(&mut self, c: DoCloseApp) -> Result<(), SysError> {
        self.not_supported(SysItem::CloseApp, c.command_id)
    }

    fn set_tray(&mut self, c: DoTrayState) -> Result<(), SysError> {
        // The UI thread shows it and sends the result of the command as an event.
        if self.shared.set_tray(c) { Ok(()) } else { Err(SysError::Failed("the UI thread is not running".to_string())) }
    }

    fn screen_action(&mut self, c: DoScreenAction) -> Result<(), SysError> {
        let item = match c.action {
            pulse_types::helper::ScreenAction::Lock => SysItem::LockScreen,
            _ => SysItem::GreyScreen,
        };
        match &self.screen {
            Some(s) if s.run(c.command_id, c.action) => Ok(()),
            Some(_) => Err(SysError::Failed("the screen thread is not running".to_string())),
            None => self.not_supported(item, c.command_id),
        }
    }
}

impl Drop for WindowsSystemPart {
    fn drop(&mut self) {
        // The sound and toast threads stop when their senders drop (their own Drop). The UI thread removes the hook
        // on its own thread when it gets the stop message.
        self.sound = None;
        self.toaster = None;
        // The screen thread resets the colours before it ends.
        self.screen = None;
        self.os_focus = None;
        self.websites = None;
        if let Some(join) = self.ui.take() {
            self.shared.post(ui::WM_APP_STOP);
            let _ = join.join();
        }
    }
}
