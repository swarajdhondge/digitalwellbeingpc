//! The helper loop. It speaks the door for a system part:
//!
//! 1. `hello` (client kind `helper`), then `helper.hello` with the proof, then `sys.capabilities`.
//! 2. Every event of the system part becomes one `sys.*` call, with `mono_ms` (the monotonic time of the event).
//! 3. Every `do.*` command from the service is run on the system part. Each one except `do.poll` gets one
//!    `sys.command_result`. `do.poll` is answered by its data call: `safety_check` by `sys.safety_check`, `sound`
//!    by `sys.sound`.
//!
//! The loop holds no timer. It sleeps until a line comes from the service or the system part wakes it.
//! It writes no usage data to its log: app names, sites and times of use never go to a log (door section G).

use crate::wire::{self, Command, Incoming};
use pulse_sys::{Capability, CapabilityList, EventTimes, FrontApp, SysError, SysEvent, SysEventKind, SysItem, SystemPart};
use pulse_types::helper::*;
use pulse_types::icon::{base64_encode, is_image, SysAppIconParams};
use pulse_types::model::{AlertKind, AppKey, ClickTarget, Stamp};
use serde::Serialize;
use std::io;
use std::sync::mpsc::Receiver;

/// What the loop sleeps on.
#[derive(Debug)]
pub enum Input {
    /// One line from the service, with no line feed.
    Line(String),
    /// The system part has an event waiting.
    Wake,
    /// The door is closed (the service ended). The reason is for the log.
    Closed(String),
}

/// Where the lines go.
pub trait Link {
    fn send(&mut self, line: &str) -> io::Result<()>;
}

/// How the helper proves itself (door section C).
#[derive(Debug, Clone)]
pub enum Proof {
    StartToken(String),
    Peer,
}

pub struct Config {
    pub proof: Proof,
    pub session_id: String,
    pub version: String,
    /// The language tag of this session (door E.6, `helper.hello`): the service of system mode cannot read the language of a
    /// user, so the helper that runs as the user tells it. None: nothing is said.
    pub language: Option<String>,
    /// Both clocks of the system now (rule 2). Used for a call that no event of the system part makes: the
    /// capability list, the result of a command that the part refused, and a fault of the helper itself.
    pub now: Box<dyn Fn() -> EventTimes>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    AwaitHello,
    AwaitHelperHello,
    Ready,
}

/// Why the loop ended.
#[derive(Debug, PartialEq, Eq)]
pub enum Exit {
    /// The service closed the door. A normal end.
    DoorClosed,
    /// The service did not accept the helper (`hello` or `helper.hello` failed).
    Refused(String),
    /// The system part could not start.
    PartFailed(String),
    /// The link could not be written to.
    LinkBroken(String),
}

impl Exit {
    pub fn code(&self) -> i32 {
        match self {
            Exit::DoorClosed => 0,
            Exit::Refused(_) => 3,
            Exit::PartFailed(_) => 4,
            Exit::LinkBroken(_) => 5,
        }
    }
}

pub struct Helper<P: SystemPart, L: Link> {
    part: P,
    link: L,
    config: Config,
    state: State,
    next_id: i64,
    hello_id: i64,
    helper_hello_id: i64,
    capabilities: CapabilityList,
    /// How many times the icon of each app was asked from the system part (at most `ICON_TRIES`; the icon is sent once).
    icon_tries: std::collections::HashMap<String, u8>,
    /// Apps whose icon was asked and missed, with the path of the last ask. They are asked again at the next time any app is in front
    /// or at the next safety check, not only when the same app is in front again (up to `ICON_TRIES` asks for each app).
    icon_missed: Vec<(AppKey, Option<String>)>,
    /// Called when a person clicked an alert (the helper starts the screen shell when no face runs).
    on_click: Box<dyn FnMut(ClickTarget)>,
    /// Called when the helper has shown the toast of an overlay that is due (a break or a focus alert, door E.5): the
    /// helper starts the screen shell on that overlay when no shell runs.
    on_due: Box<dyn FnMut(ClickTarget)>,
}

/// How many times the icon of one app is asked from the system part before the helper gives up.
const ICON_TRIES: u8 = 3;

fn log(text: &str) {
    eprintln!("pulse-helper: {text}");
}

impl<P: SystemPart, L: Link> Helper<P, L> {
    pub fn new(part: P, link: L, config: Config) -> Self {
        Helper {
            part,
            link,
            config,
            state: State::AwaitHello,
            next_id: 1,
            hello_id: 0,
            helper_hello_id: 0,
            capabilities: CapabilityList::all_yes(),
            icon_tries: std::collections::HashMap::new(),
            icon_missed: Vec::new(),
            on_click: Box::new(|_| {}),
            on_due: Box::new(|_| {}),
        }
    }

    pub fn set_on_click(&mut self, f: Box<dyn FnMut(ClickTarget)>) {
        self.on_click = f;
    }

    pub fn set_on_due(&mut self, f: Box<dyn FnMut(ClickTarget)>) {
        self.on_due = f;
    }

    pub fn is_ready(&self) -> bool {
        self.state == State::Ready
    }

    pub fn capabilities(&self) -> &CapabilityList {
        &self.capabilities
    }

    pub fn part(&mut self) -> &mut P {
        &mut self.part
    }

    pub fn link(&mut self) -> &mut L {
        &mut self.link
    }

    fn id(&mut self) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn call<T: Serialize>(&mut self, method: &str, params: &T) -> Result<i64, Exit> {
        let id = self.id();
        self.link.send(&wire::request_line(id, method, params)).map_err(|e| Exit::LinkBroken(format!("{method}: {e}")))?;
        Ok(id)
    }

    /// Send `hello`. The rest of the handshake follows the answers.
    pub fn begin(&mut self) -> Result<(), Exit> {
        let params = wire::hello_params(&self.config.version);
        self.hello_id = self.call("hello", &params)?;
        self.state = State::AwaitHello;
        Ok(())
    }

    /// One thing happened: act on it. `Some(exit)` ends the loop.
    pub fn handle(&mut self, input: Input) -> Option<Exit> {
        let result = match input {
            Input::Closed(why) => {
                log(&format!("the door is closed ({why})"));
                return Some(Exit::DoorClosed);
            }
            Input::Wake => Ok(()),
            Input::Line(line) => self.handle_line(&line),
        };
        let result = result.and_then(|()| if self.is_ready() { self.pump_events() } else { Ok(()) });
        result.err()
    }

    fn handle_line(&mut self, line: &str) -> Result<(), Exit> {
        match wire::parse_incoming(line) {
            Err(e) => {
                log(&e);
                Ok(())
            }
            Ok(Incoming::Ignored(_)) => Ok(()),
            Ok(Incoming::Answer { id, error }) => self.handle_answer(id, error),
            Ok(Incoming::Command(c)) => {
                if self.state == State::Ready {
                    self.handle_command(c)
                } else {
                    log("a command came before the handshake ended; it was dropped");
                    Ok(())
                }
            }
        }
    }

    fn handle_answer(&mut self, id: i64, error: Option<wire::AnswerError>) -> Result<(), Exit> {
        if let Some(e) = &error {
            // A failed call of the helper is a fault of the helper or of the service, never usage data.
            log(&format!("the service refused call {id}: {} ({})", e.name, e.code));
        }
        if id == self.hello_id && self.state == State::AwaitHello {
            if let Some(e) = error {
                return Err(Exit::Refused(format!("hello: {}", e.name)));
            }
            let (proof, token) = match &self.config.proof {
                Proof::StartToken(t) => (HelperProof::StartToken, Some(t.clone())),
                Proof::Peer => (HelperProof::Peer, None),
            };
            let params = HelperHelloParams {
                proof,
                session_id: self.config.session_id.clone(),
                helper_version: self.config.version.clone(),
                start_token: token,
                language: self.config.language.clone(),
            };
            self.helper_hello_id = self.call("helper.hello", &params)?;
            self.state = State::AwaitHelperHello;
        } else if id == self.helper_hello_id && self.state == State::AwaitHelperHello {
            if let Some(e) = error {
                return Err(Exit::Refused(format!("helper.hello: {}", e.name)));
            }
            self.start_part()?;
        }
        Ok(())
    }

    fn start_part(&mut self) -> Result<(), Exit> {
        match self.part.start() {
            Ok(list) => self.capabilities = list,
            Err(e) => {
                // Tell the service why, then end (system part rule 7: never fail silently). The item is the one the
                // count cannot live without. A failed send adds nothing: the helper ends either way.
                let _ = self.report_error(SysItem::FrontAppEvent, e.to_string());
                return Err(Exit::PartFailed(e.to_string()));
            }
        }
        self.state = State::Ready;
        let params = SysCapabilitiesParams { items: self.capabilities.to_door(), mono_ms: (self.config.now)().mono_ms };
        self.call("sys.capabilities", &params)?;
        // The app that is in front now may have been in front before the helper started: no activation will tell of it.
        if let Ok(front) = self.part.front_app_now() {
            let mono_ms = front.at.mono_ms;
            self.send_front_icon(&front.value, mono_ms)?;
        }
        Ok(())
    }

    /// Send every event that the system part has ready.
    pub fn pump_events(&mut self) -> Result<(), Exit> {
        while let Some(event) = self.part.poll_event() {
            self.send_event(event)?;
        }
        Ok(())
    }

    fn send_event(&mut self, event: SysEvent) -> Result<(), Exit> {
        let at: Stamp = event.at.wall.clone();
        let mono_ms = event.at.mono_ms;
        match event.kind {
            SysEventKind::FrontAppChanged(front) => {
                self.call("sys.front_app", &SysFrontAppParams { at, mono_ms, front_app: wire::front_report(&front) })?;
                self.send_front_icon(&front, mono_ms)?;
            }
            SysEventKind::IdleThresholdPassed { seconds } => {
                self.call("sys.idle_notice", &SysIdleNoticeParams { threshold_s: seconds, state: IdleState::Idle, at, mono_ms })?;
            }
            SysEventKind::InputReturned => {
                self.call("sys.idle_notice", &SysIdleNoticeParams { threshold_s: 0, state: IdleState::Active, at, mono_ms })?;
            }
            SysEventKind::Session(kind) => {
                self.call("sys.session", &wire::session_params(&kind, at, mono_ms))?;
            }
            SysEventKind::OsFocus { active } => {
                self.call("sys.os_focus", &SysOsFocusParams { active, at, mono_ms })?;
            }
            SysEventKind::Site { browser, host } => {
                self.call("sys.site", &SysSiteParams { browser, at, mono_ms, host })?;
            }
            SysEventKind::Sound(sample) => {
                self.call("sys.sound", &wire::sound_params(&sample, at, mono_ms))?;
            }
            SysEventKind::AlertClicked { alert_id, kind, click, button } => {
                let pressed = button.is_some();
                self.call("sys.alert_clicked", &SysAlertClickedParams { alert_id, kind, click, at, mono_ms, button })?;
                // A button runs its own call at the service: it does not open the page. A click on the alert does.
                if !pressed {
                    (self.on_click)(click);
                }
            }
            SysEventKind::TrayAction { action, confirm_id } => {
                self.call("sys.tray_action", &SysTrayActionParams { action, mono_ms, confirm_id })?;
            }
            SysEventKind::TrayOpen => (self.on_click)(ClickTarget::ShowOnly),
            SysEventKind::TrayOpenAt(page) => (self.on_click)(page),
            SysEventKind::CommandResult { command_id, outcome, detail } => {
                let detail = (!detail.is_empty()).then_some(detail);
                self.call("sys.command_result", &SysCommandResultParams { command_id, outcome, mono_ms, detail })?;
            }
            SysEventKind::Error { item, text } => {
                self.call("sys.error", &SysErrorParams { item: item.door_item(), text, at, mono_ms })?;
            }
            SysEventKind::CapabilitiesChanged(list) => {
                self.capabilities = list.clone();
                self.call("sys.capabilities", &SysCapabilitiesParams { items: list.to_door(), mono_ms })?;
            }
        }
        Ok(())
    }

    /// The icon of an app that the helper sees in front: the first time it is seen in any way (an activation, the safety check, the
    /// front app at the start: an app that was in front before the helper started gets no activation), and then every miss
    /// of another app is asked again.
    fn send_front_icon(&mut self, front: &FrontApp, mono_ms: u64) -> Result<(), Exit> {
        if let FrontApp::App { app, path, .. } = front {
            self.send_icon(app, path.as_deref(), mono_ms)?;
        }
        // Off the hot path: the list is empty unless an icon missed.
        for (app, path) in std::mem::take(&mut self.icon_missed) {
            self.send_icon(&app, path.as_deref(), mono_ms)?;
        }
        Ok(())
    }

    /// The first time an app is seen, ask the system part for its icon and send `sys.app_icon`. A miss is asked again at a later
    /// time (see `icon_missed`), up to `ICON_TRIES` times (the program path may not be readable at once). Nothing is
    /// sent when there is no icon, and no path or name goes with it.
    fn send_icon(&mut self, app: &AppKey, path: Option<&str>, mono_ms: u64) -> Result<(), Exit> {
        let tries = self.icon_tries.entry(app.as_str().to_string()).or_insert(0);
        if *tries >= ICON_TRIES {
            return Ok(());
        }
        *tries += 1;
        let Some(icon) = self.part.app_icon(app, path) else {
            if !self.icon_missed.iter().any(|(a, _)| a == app) {
                self.icon_missed.push((app.clone(), path.map(str::to_string)));
            }
            return Ok(());
        };
        if !is_image(icon.mime, &icon.data) {
            log("an icon was left out: it is not a small PNG or SVG");
            return Ok(());
        }
        // Found: never ask again.
        self.icon_tries.insert(app.as_str().to_string(), ICON_TRIES);
        self.call("sys.app_icon", &SysAppIconParams { app: app.clone(), mime: icon.mime.to_string(), data: base64_encode(&icon.data), mono_ms })?;
        Ok(())
    }

    /// Run a command that has a `command_id`, and make sure that exactly one `sys.command_result` goes out for it.
    ///
    /// The system part sends the result itself, as an event, when it accepts the work (the contract: a command
    /// returns at once, and its late result is an event; a Windows toast finishes on its own thread). So an `Ok`
    /// call sends nothing more. When the part refuses (`Err`) and sent no result of its own, the helper sends it now.
    /// `part_sends_result` is false for the one command that has no `command_id` in the trait: `do.watch_idle`.
    fn run_command(
        &mut self,
        command_id: u64,
        part_sends_result: bool,
        run: impl FnOnce(&mut P) -> Result<(), SysError>,
    ) -> Result<(), Exit> {
        let result = run(&mut self.part);
        // The events that the call made, in order. A result for this command among them is the answer.
        let mut events = Vec::new();
        while let Some(e) = self.part.poll_event() {
            events.push(e);
        }
        let has_result = events
            .iter()
            .any(|e| matches!(&e.kind, SysEventKind::CommandResult { command_id: id, .. } if *id == command_id));
        for e in events {
            self.send_event(e)?;
        }
        if let Err(e) = &result {
            log(&format!("command {command_id} failed: {e}"));
        }
        if has_result || (part_sends_result && result.is_ok()) {
            return Ok(());
        }
        let (outcome, detail) = match &result {
            Ok(()) => (CommandOutcome::Done, String::new()),
            Err(SysError::NotSupported(item)) => (CommandOutcome::NotSupported, format!("{} is not supported", item.name())),
            Err(e) => (CommandOutcome::Failed, e.to_string()),
        };
        // The result has no event time of the part: the clock of the system, now.
        let mono_ms = (self.config.now)().mono_ms;
        let detail = (!detail.is_empty()).then_some(detail);
        self.call("sys.command_result", &SysCommandResultParams { command_id, outcome, mono_ms, detail })?;
        Ok(())
    }

    fn handle_command(&mut self, command: Command) -> Result<(), Exit> {
        let id = command.command_id();
        match command {
            Command::WatchIdle(c) => self.run_command(id, false, |p| p.register_idle_thresholds(&c.thresholds_s)),
            Command::ShowAlert(c) => {
                // The break and focus overlays: a toast whose click target is the overlay means the overlay is due now.
                let due = matches!((c.kind, c.click), (AlertKind::Break, ClickTarget::BreakOverlay) | (AlertKind::Focus, ClickTarget::FocusOverlay))
                    .then_some(c.click);
                self.run_command(id, true, |p| p.show_alert(c))?;
                if let Some(click) = due {
                    (self.on_due)(click);
                }
                Ok(())
            }
            Command::ClearAlert(c) => self.run_command(id, true, |p| p.clear_alert(c)),
            Command::PlaySound(c) => self.run_command(id, true, |p| p.play_sound(c)),
            Command::MinimizeApp(c) => self.run_command(id, true, |p| p.minimize_app(c)),
            Command::CloseApp(c) => self.run_command(id, true, |p| p.close_app(c)),
            Command::TrayState(c) => self.run_command(id, true, |p| p.set_tray(c)),
            Command::ScreenAction(c) => self.run_command(id, true, |p| p.screen_action(c)),
            Command::OsFocusWatch(c) => self.run_command(id, false, |p| p.watch_os_focus(c.on)),
            Command::SiteWatch(c) => self.run_command(id, false, |p| p.watch_websites(c.on)),
            Command::Poll(c) => self.poll(c),
        }
    }

    /// A fault of an item that the list says `yes` (rule 7): `sys.error`, with the item name and a short text.
    fn report_error(&mut self, item: SysItem, text: String) -> Result<(), Exit> {
        let now = (self.config.now)();
        self.call("sys.error", &SysErrorParams { item: item.door_item(), text, at: now.wall, mono_ms: now.mono_ms })?;
        Ok(())
    }

    fn poll(&mut self, c: DoPoll) -> Result<(), Exit> {
        for what in &c.what {
            match what {
                PollKind::SafetyCheck => self.safety_check()?,
                PollKind::Sound => match self.part.request_sound() {
                    Ok(()) => {}
                    // A part that sends sound by itself (the fake) or has none: nothing to ask.
                    Err(SysError::NotSupported(_)) => {}
                    Err(e) => self.report_error(SysItem::SoundLevel, e.to_string())?,
                },
                PollKind::Unknown => log("a poll of a kind this helper does not know"),
            }
        }
        Ok(())
    }

    fn safety_check(&mut self) -> Result<(), Exit> {
        let front = match self.part.front_app_now() {
            Ok(t) => t,
            Err(SysError::NotSupported(_)) => return Ok(()),
            Err(e) => return self.report_error(SysItem::FrontAppQuery, e.to_string()),
        };
        self.send_front_icon(&front.value, front.at.mono_ms)?;
        let idle_seconds = if wire_has_counter(&self.capabilities) {
            match self.part.idle_seconds_now() {
                Ok(t) => Some(t.value),
                Err(SysError::NotSupported(_)) => None,
                Err(e) => {
                    self.report_error(SysItem::IdleSecondsQuery, e.to_string())?;
                    None
                }
            }
        } else {
            None
        };
        let params = SysSafetyCheckParams {
            at: front.at.wall,
            mono_ms: front.at.mono_ms,
            idle_seconds,
            front_app: wire::front_report(&front.value),
        };
        self.call("sys.safety_check", &params)?;
        Ok(())
    }
}

fn wire_has_counter(list: &CapabilityList) -> bool {
    !matches!(list.get(SysItem::IdleSecondsQuery), Capability::No)
}

/// The loop: send `hello`, then handle every input until the door closes or something fails.
pub fn run<P: SystemPart, L: Link>(helper: &mut Helper<P, L>, inbox: &Receiver<Input>) -> Exit {
    if let Err(e) = helper.begin() {
        return e;
    }
    loop {
        match inbox.recv() {
            Ok(input) => {
                if let Some(exit) = helper.handle(input) {
                    return exit;
                }
            }
            Err(_) => return Exit::DoorClosed,
        }
    }
}
