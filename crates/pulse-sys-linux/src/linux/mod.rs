//! The Linux system part: [`LinuxSystemPart`] implements `pulse_sys::SystemPart` for the items that GNOME and KDE
//! share.
//!
//! Threads (system part rule 6): each source of events has its own thread that waits for its bus or for the kernel
//! (`session.rs`, `notify.rs`). They put events in one queue (`queue.rs`); `poll_event` takes from it and never blocks.
//! The queries and the commands run on the caller's thread: they read a clock, or make one D-Bus call.
//!
//! Every event carries the two times of rule 2 (`clock.rs`).

pub mod audio;
pub mod clock;
pub mod clockset;
mod gnome;
mod idle;
mod kde;
mod kde_idle;
mod notify;
mod queue;
mod session;
mod tray;
// The menu data of the Windows tray is plain data with no system call: the KDE tray uses the same file, so that the
// two menus cannot drift apart.
#[path = "../../../pulse-sys-windows/src/tray_menu.rs"]
pub mod tray_menu;

pub use queue::Waker;

use crate::caps::{gnome_capabilities, kde_capabilities, linux_capabilities};
use crate::desktop::{self, Desktop, SessionType};
use pulse_sys::{Capability, CapabilityList, FrontApp, SysError, SysEvent, SysEventKind, SysItem, SystemPart, Timed};
use pulse_types::helper::{CommandOutcome, DoClearAlert, DoCloseApp, DoMinimizeApp, DoScreenAction, DoShowAlert, DoTrayState};
use queue::Shared;
use std::sync::{Arc, Mutex};

pub use clock::{mono_ms, times_now};

pub struct LinuxSystemPart {
    shared: Arc<Shared>,
    session: Option<session::SessionWatch>,
    notifier: Option<notify::Notifier>,
    addon: Option<gnome::Addon>,
    idle: Option<idle::IdleWatch>,
    kde: Option<Arc<kde::Kde>>,
    kde_idle: Option<kde_idle::KdeIdle>,
    tray: Option<tray::Tray>,
    sound: Option<audio::Worker>,
    /// Shared with the add-on thread, which changes it when the add-on is switched on or off.
    capabilities: Arc<Mutex<CapabilityList>>,
    names: Arc<crate::names::NameFinder>,
    icons: crate::icons::IconFinder,
    desktop: Desktop,
    session_type: SessionType,
}

impl LinuxSystemPart {
    /// `waker` is called (from any thread) whenever an event is waiting, so that the helper loop sleeps until then.
    pub fn new(waker: Option<Waker>) -> Self {
        let (desktop, session_type) = desktop::detect();
        LinuxSystemPart {
            shared: Shared::new(waker),
            session: None,
            notifier: None,
            addon: None,
            idle: None,
            kde: None,
            kde_idle: None,
            tray: None,
            sound: None,
            capabilities: Arc::new(Mutex::new(linux_capabilities(desktop, session_type))),
            names: Arc::new(crate::names::NameFinder::from_env()),
            icons: crate::icons::IconFinder::from_env(),
            desktop,
            session_type,
        }
    }

    pub fn desktop(&self) -> Desktop {
        self.desktop
    }

    pub fn session_type(&self) -> SessionType {
        self.session_type
    }

    fn set_cap(&self, item: SysItem, value: Capability) {
        self.capabilities.lock().unwrap_or_else(|e| e.into_inner()).set(item, value);
    }

    fn caps_now(&self) -> CapabilityList {
        self.capabilities.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Sound: the PulseAudio protocol, which PipeWire answers too. A system with no sound server or no output has
    /// no sound rows at all (`no`). There is no peak meter, so the level is `limited`; the device and the apps are `yes`.
    fn start_sound(&mut self) {
        let sound_items = [SysItem::SoundLevel, SysItem::SoundDeviceKind, SysItem::SoundPerApp];
        let readable = match audio::probe() {
            Ok(Some(volume_readable)) => volume_readable,
            Ok(None) => false,
            Err(text) => {
                eprintln!("pulse-helper: sound is not available: {text}");
                false
            }
        };
        if readable {
            match audio::Worker::start(self.shared.clone()) {
                Ok(w) => {
                    self.sound = Some(w);
                    self.set_cap(SysItem::SoundDeviceKind, Capability::Yes);
                    self.set_cap(SysItem::SoundPerApp, Capability::Yes);
                    self.set_cap(SysItem::SoundLevel, crate::caps::sound_level_limited());
                    return;
                }
                Err(text) => eprintln!("pulse-helper: sound is not available: {text}"),
            }
        }
        for item in sound_items {
            self.set_cap(item, Capability::No);
        }
    }

    /// GNOME on Wayland: the idle watches of Mutter and the Pulse add-on.
    fn start_gnome(&mut self) {
        match idle::IdleWatch::start(self.shared.clone()) {
            Ok(w) => self.idle = Some(w),
            Err(text) => eprintln!("pulse-helper: idle is not available: {text}"),
        }
        // The tray item only when a tray host is there (Ubuntu's AppIndicator add-on): otherwise the tray stays `limited`.
        if tray::host_present() {
            match tray::Tray::start(self.shared.clone()) {
                Ok(t) => self.tray = Some(t),
                Err(text) => eprintln!("pulse-helper: the tray is not available: {text}"),
            }
        }
        let base = self.caps_now();
        *self.capabilities.lock().unwrap_or_else(|e| e.into_inner()) = gnome_capabilities(&base, false, self.idle.is_some(), self.tray.is_some());
        match gnome::Addon::start(self.shared.clone(), self.capabilities.clone(), self.names.clone()) {
            Ok(a) => self.addon = Some(a),
            Err(text) => eprintln!("pulse-helper: the GNOME add-on cannot be watched: {text}"),
        }
    }

    /// KDE on Wayland: the KWin script, the Wayland idle notices and the tray item.
    fn start_kde(&mut self) {
        match kde_idle::KdeIdle::start(self.shared.clone()) {
            Ok(w) => self.kde_idle = Some(w),
            Err(text) => eprintln!("pulse-helper: idle is not available: {text}"),
        }
        match tray::Tray::start(self.shared.clone()) {
            Ok(t) => self.tray = Some(t),
            Err(text) => eprintln!("pulse-helper: the tray is not available: {text}"),
        }
        let base = self.caps_now();
        *self.capabilities.lock().unwrap_or_else(|e| e.into_inner()) =
            kde_capabilities(&base, false, self.kde_idle.is_some(), self.tray.is_some());
        match kde::Kde::start(self.shared.clone(), self.capabilities.clone(), self.names.clone()) {
            Ok(k) => self.kde = Some(Arc::new(k)),
            Err(text) => eprintln!("pulse-helper: the KWin script cannot be used: {text}"),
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

impl SystemPart for LinuxSystemPart {
    fn start(&mut self) -> Result<CapabilityList, SysError> {
        if self.session.is_some() || self.notifier.is_some() {
            return Ok(self.caps_now());
        }
        match session::SessionWatch::start(self.shared.clone()) {
            Ok(w) => self.session = Some(w),
            Err(text) => {
                eprintln!("pulse-helper: session events are not available: {text}");
                self.set_cap(SysItem::SessionEvents, Capability::No);
            }
        }
        match notify::Notifier::start(self.shared.clone()) {
            Ok(n) => {
                if !n.supports_actions() {
                    let limited = Capability::Limited {
                        reason: "Your desktop notifications do not report clicks, so a click on an alert cannot open Pulse."
                            .to_string(),
                        missing: "notification actions".to_string(),
                    };
                    self.set_cap(SysItem::AlertClick, limited);
                }
                self.notifier = Some(n);
            }
            Err(text) => {
                eprintln!("pulse-helper: alerts are not available: {text}");
                self.set_cap(SysItem::Alerts, Capability::No);
                self.set_cap(SysItem::AlertClick, Capability::No);
            }
        }
        self.start_sound();
        if self.desktop == Desktop::Gnome && self.session_type == SessionType::Wayland {
            self.start_gnome();
        }
        if self.desktop == Desktop::Kde && self.session_type == SessionType::Wayland {
            self.start_kde();
        }
        Ok(self.caps_now())
    }

    fn poll_event(&mut self) -> Option<SysEvent> {
        self.shared.pop()
    }

    fn register_idle_thresholds(&mut self, seconds: &[u32]) -> Result<(), SysError> {
        // GNOME: Mutter's idle watches. KDE: the Wayland idle protocol.
        if let Some(w) = &self.idle {
            return w.set_thresholds(seconds).map_err(SysError::Failed);
        }
        match &self.kde_idle {
            Some(w) => w.set_thresholds(seconds).map_err(SysError::Failed),
            None => Err(SysError::NotSupported(SysItem::IdleNotices)),
        }
    }

    fn app_icon(&mut self, app: &pulse_types::model::AppKey, _path: Option<&str>) -> Option<pulse_sys::AppIcon> {
        self.icons.icon(app.as_str())
    }

    fn front_app_now(&mut self) -> Result<Timed<FrontApp>, SysError> {
        if let Some(k) = &self.kde {
            return k.front_now();
        }
        match &self.addon {
            Some(a) => a.front_now(),
            None => Err(SysError::NotSupported(SysItem::FrontAppQuery)),
        }
    }

    fn request_sound(&mut self) -> Result<(), SysError> {
        match &self.sound {
            Some(w) if w.request() => Ok(()),
            Some(_) => Err(SysError::Failed("the sound thread is not running".to_string())),
            None => Err(SysError::NotSupported(SysItem::SoundLevel)),
        }
    }

    fn local_offset(&mut self, utc_ms: i64) -> Result<i32, SysError> {
        clock::offset_min_at(utc_ms).ok_or_else(|| SysError::Failed("Linux could not give the time zone offset".to_string()))
    }

    fn idle_seconds_now(&mut self) -> Result<Timed<u32>, SysError> {
        match &self.idle {
            Some(w) => {
                let value = w.idle_seconds().map_err(SysError::Failed)?;
                Ok(Timed { at: times_now(), value })
            }
            None => Err(SysError::NotSupported(SysItem::IdleSecondsQuery)),
        }
    }

    fn show_alert(&mut self, c: DoShowAlert) -> Result<(), SysError> {
        match &self.notifier {
            Some(n) => n.show(c).map_err(SysError::Failed),
            None => self.not_supported(SysItem::Alerts, c.command_id),
        }
    }

    fn clear_alert(&mut self, c: DoClearAlert) -> Result<(), SysError> {
        match &self.notifier {
            Some(n) => n.clear(c).map_err(SysError::Failed),
            None => self.not_supported(SysItem::Alerts, c.command_id),
        }
    }

    fn minimize_app(&mut self, c: DoMinimizeApp) -> Result<(), SysError> {
        // GNOME: the add-on minimizes. KDE: the KWin script.
        if let Some(k) = &self.kde {
            return k.minimize(c);
        }
        match &self.addon {
            Some(a) => a.minimize(c),
            None => self.not_supported(SysItem::MinimizeApp, c.command_id),
        }
    }

    fn close_app(&mut self, c: DoCloseApp) -> Result<(), SysError> {
        self.not_supported(SysItem::CloseApp, c.command_id)
    }

    fn set_tray(&mut self, c: DoTrayState) -> Result<(), SysError> {
        if let Some(t) = &self.tray {
            t.set(&c).map_err(SysError::Failed)?;
            // The helper sends no answer of its own for a command that the part answers (`part_sends_result`): without this event the service
            // waited 5 s for every `do.tray_state` and logged "a command to the helper got no answer (tray)" each minute (real KDE, 2026-12-27).
            self.shared.push_now(SysEventKind::CommandResult { command_id: c.command_id, outcome: CommandOutcome::Done, detail: String::new() });
            return Ok(());
        }
        self.not_supported(SysItem::Tray, c.command_id)
    }

    fn screen_action(&mut self, c: DoScreenAction) -> Result<(), SysError> {
        let item = match c.action {
            pulse_types::helper::ScreenAction::Lock => SysItem::LockScreen,
            _ => SysItem::GreyScreen,
        };
        self.not_supported(item, c.command_id)
    }
}

impl Drop for LinuxSystemPart {
    fn drop(&mut self) {
        self.shared.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(s) = self.session.take() {
            s.stop();
        }
        if let Some(k) = &self.kde {
            k.stop();
        }
    }
}
