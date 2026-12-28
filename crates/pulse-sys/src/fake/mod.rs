//! The fake system part: it implements [`SystemPart`] from a script, so the core is tested with no desktop.
//!
//! The fake has its own clock, `now`, in monotonic milliseconds. A test moves it with [`FakeSystemPart::advance_to`].
//! That call turns every script step up to that time into events, in order. `poll_event` takes the events out.
//! Queries answer from the state at `now`; commands are recorded with `now`.

pub mod script;

use crate::caps::{Capability, CapabilityList, SysItem};
use crate::types::*;
use crate::SystemPart;
use pulse_types::helper::{
    CommandOutcome, DoClearAlert, DoCloseApp, DoMinimizeApp, DoPlaySound, DoScreenAction, DoShowAlert, DoTrayState, ScreenAction,
};
use pulse_types::model::Stamp;
use script::{Action, Script, Step};
use std::collections::{BTreeSet, VecDeque};

/// An event that the fake must lose (to test the safety net). The world still changes: a lost front app event
/// still changes what `front_app_now` answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lose {
    /// The events that script line N makes (the line number in the script text).
    Line(usize),
    /// The next event of this kind, once.
    Next(EventKind),
}

/// A command with the monotonic time at which the fake got it.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordedCommand {
    pub at_mono_ms: u64,
    pub command: SysCommand,
}

pub struct FakeSystemPart {
    steps: Vec<Step>,
    /// (mono, wall, offset) at each step; a clock jump adds its new wall clock. Used for events that no line gives.
    anchors: Vec<(u64, i64, i32)>,
    capabilities: CapabilityList,
    now: u64,
    cursor: usize,
    out: VecDeque<SysEvent>,
    recorded: Vec<RecordedCommand>,
    // state of the world
    front: FrontApp,
    last_input_ms: Option<u64>,
    thresholds: BTreeSet<u32>,
    fired: BTreeSet<u32>,
    // switches
    lose: Vec<Lose>,
    lost: Vec<SysEvent>,
    answering: bool,
    /// The icons that a test gave (`set_icon`), by app key. `app_icon` answers from this list.
    icons: std::collections::BTreeMap<String, crate::icon::AppIcon>,
}

impl FakeSystemPart {
    pub fn new(script: Script) -> Self {
        let mut anchors = Vec::new();
        for s in &script.steps {
            anchors.push((s.mono_ms, s.wall_utc_ms, s.off_min));
            if let Action::ClockJump(new_wall) = s.action {
                anchors.push((s.mono_ms, new_wall, s.off_min));
            }
        }
        FakeSystemPart {
            steps: script.steps,
            anchors,
            capabilities: CapabilityList::all_yes(),
            now: 0,
            cursor: 0,
            out: VecDeque::new(),
            recorded: Vec::new(),
            front: FrontApp::Nothing,
            last_input_ms: None,
            thresholds: BTreeSet::new(),
            fired: BTreeSet::new(),
            lose: Vec::new(),
            lost: Vec::new(),
            answering: true,
            icons: std::collections::BTreeMap::new(),
        }
    }

    pub fn from_text(text: &str) -> Result<Self, script::ParseError> {
        Ok(Self::new(Script::parse(text)?))
    }

    /// The fake clock, in monotonic milliseconds.
    pub fn now_ms(&self) -> u64 {
        self.now
    }

    /// The wall clock at a monotonic time, from the nearest earlier script line.
    fn times_at(&self, mono_ms: u64) -> EventTimes {
        let anchor = self
            .anchors
            .iter()
            .rev()
            .find(|a| a.0 <= mono_ms)
            .or_else(|| self.anchors.first())
            .copied()
            .unwrap_or((0, 0, 0));
        EventTimes {
            wall: Stamp { utc_ms: anchor.1 + (mono_ms as i64 - anchor.0 as i64), offset_min: anchor.2 },
            mono_ms,
        }
    }

    fn emit(&mut self, at: EventTimes, kind: SysEventKind, origin_line: Option<usize>) {
        let event = SysEvent { at, kind };
        let by_line = origin_line.is_some_and(|l| self.lose.contains(&Lose::Line(l)));
        let next_pos = self.lose.iter().position(|l| *l == Lose::Next(event.event_kind()));
        if by_line {
            self.lost.push(event);
        } else if let Some(p) = next_pos {
            self.lose.remove(p);
            self.lost.push(event);
        } else {
            self.out.push_back(event);
        }
    }

    /// The next idle threshold that will pass: (mono time, seconds).
    fn next_idle_due(&self) -> Option<(u64, u32)> {
        let last = self.last_input_ms?;
        self.thresholds
            .iter()
            .filter(|n| !self.fired.contains(n))
            .map(|n| (last + u64::from(*n) * 1000, *n))
            .min()
    }

    fn fire_idle(&mut self, due_ms: u64, seconds: u32) {
        self.fired.insert(seconds);
        let at = self.times_at(due_ms);
        self.emit(at, SysEventKind::IdleThresholdPassed { seconds }, None);
    }

    fn run_step(&mut self, step: Step) {
        let at = EventTimes { wall: Stamp { utc_ms: step.wall_utc_ms, offset_min: step.off_min }, mono_ms: step.mono_ms };
        let line = Some(step.line);
        match step.action {
            Action::Front(f) => {
                self.front = f.clone();
                self.emit(at, SysEventKind::FrontAppChanged(f), line);
            }
            Action::Input => {
                if !self.fired.is_empty() {
                    self.emit(at, SysEventKind::InputReturned, line);
                }
                self.fired.clear();
                self.last_input_ms = Some(step.mono_ms);
            }
            Action::Session(k) => self.emit(at, SysEventKind::Session(k), line),
            Action::OsFocus(active) => self.emit(at, SysEventKind::OsFocus { active }, line),
            Action::ClockJump(new_wall) => {
                let at = EventTimes { wall: Stamp { utc_ms: new_wall, offset_min: step.off_min }, mono_ms: step.mono_ms };
                let delta = new_wall - step.wall_utc_ms;
                let kind = SysEventKind::Session(SessionKind::ClockChanged { delta_ms: Some(delta) });
                self.emit(at, kind, line);
            }
            Action::Sound(s) => self.emit(at, SysEventKind::Sound(s), line),
            Action::AlertClick { id, kind, click } => {
                self.emit(at, SysEventKind::AlertClicked { alert_id: id, kind, click, button: None }, line)
            }
            Action::Error { item, text } => self.emit(at, SysEventKind::Error { item, text }, line),
        }
    }

    /// Move the fake clock to `mono_ms` (it never goes back) and make the events of every step and idle notice up
    /// to that time. If a step and an idle notice have the same time, the step goes first: the user was not idle.
    pub fn advance_to(&mut self, mono_ms: u64) {
        loop {
            let step_t = self.steps.get(self.cursor).map(|s| s.mono_ms).filter(|m| *m <= mono_ms);
            let idle = self.next_idle_due().filter(|(t, _)| *t <= mono_ms);
            match (step_t, idle) {
                (None, None) => break,
                (Some(s), Some((t, n))) => {
                    if s <= t {
                        self.step_next();
                    } else {
                        self.fire_idle(t, n);
                    }
                }
                (Some(_), None) => self.step_next(),
                (None, Some((t, n))) => self.fire_idle(t, n),
            }
        }
        self.now = self.now.max(mono_ms);
    }

    fn step_next(&mut self) {
        let step = self.steps[self.cursor].clone();
        self.cursor += 1;
        self.run_step(step);
    }

    /// Make one event now that no script line makes: a click on the tray menu.
    pub fn inject(&mut self, kind: SysEventKind) {
        let at = self.times_at(self.now);
        self.emit(at, kind, None);
    }

    /// Replace the capability list. The fake sends `CapabilitiesChanged`.
    pub fn set_capabilities(&mut self, list: CapabilityList) {
        self.capabilities = list.clone();
        let at = self.times_at(self.now);
        self.emit(at, SysEventKind::CapabilitiesChanged(list), None);
    }

    /// Set the answer for one item before `start`, with no event.
    pub fn with_capability(mut self, item: SysItem, value: Capability) -> Self {
        self.capabilities.set(item, value);
        self
    }

    /// Switch: lose an event. See [`Lose`].
    pub fn lose(&mut self, what: Lose) {
        self.lose.push(what);
    }

    /// The events that were lost, in order.
    pub fn lost_events(&self) -> &[SysEvent] {
        &self.lost
    }

    /// Switch: when `false`, the three queries give `SysError::Timeout`. Commands still work.
    pub fn set_answering(&mut self, answering: bool) {
        self.answering = answering;
    }

    /// Give the fake an icon for an app: `app_icon` answers with it.
    pub fn set_icon(&mut self, app: &str, icon: crate::icon::AppIcon) {
        self.icons.insert(app.to_string(), icon);
    }

    /// Every command that the fake got, with its time, in order. Queries are in the list too.
    pub fn recorded(&self) -> &[RecordedCommand] {
        &self.recorded
    }

    fn record(&mut self, command: SysCommand) {
        self.recorded.push(RecordedCommand { at_mono_ms: self.now, command });
    }

    fn require(&self, item: SysItem) -> Result<(), SysError> {
        if self.capabilities.get(item).is_no() { Err(SysError::NotSupported(item)) } else { Ok(()) }
    }

    /// Check the capability, and send the late `CommandResult` of a command with an id.
    fn run_command(&mut self, item: SysItem, command_id: u64) -> Result<(), SysError> {
        let at = self.times_at(self.now);
        if let Err(e) = self.require(item) {
            let detail = e.to_string();
            self.emit(at, SysEventKind::CommandResult { command_id, outcome: CommandOutcome::NotSupported, detail }, None);
            return Err(e);
        }
        self.emit(
            at,
            SysEventKind::CommandResult { command_id, outcome: CommandOutcome::Done, detail: String::new() },
            None,
        );
        Ok(())
    }

    fn query_ready(&self, item: SysItem) -> Result<(), SysError> {
        self.require(item)?;
        if self.answering { Ok(()) } else { Err(SysError::Timeout) }
    }
}

impl SystemPart for FakeSystemPart {
    fn start(&mut self) -> Result<CapabilityList, SysError> {
        Ok(self.capabilities.clone())
    }

    fn poll_event(&mut self) -> Option<SysEvent> {
        self.out.pop_front()
    }

    fn register_idle_thresholds(&mut self, seconds: &[u32]) -> Result<(), SysError> {
        self.record(SysCommand::RegisterIdleThresholds(seconds.to_vec()));
        self.require(SysItem::IdleNotices)?;
        if seconds.contains(&0) {
            return Err(SysError::Failed("an idle threshold must be at least 1 second".to_string()));
        }
        self.thresholds = seconds.iter().copied().collect();
        // A new registration starts the watch again (a restarted service): every notice that is due is sent again,
        // also one that was sent before.
        self.fired.clear();
        // A threshold that the user passed before it was registered: the notice has the time it was passed.
        if let Some(last) = self.last_input_ms {
            let late: Vec<u32> = self
                .thresholds
                .iter()
                .copied()
                .filter(|n| !self.fired.contains(n) && last + u64::from(*n) * 1000 <= self.now)
                .collect();
            for n in late {
                self.fire_idle(last + u64::from(n) * 1000, n);
            }
        }
        Ok(())
    }

    fn front_app_now(&mut self) -> Result<Timed<FrontApp>, SysError> {
        self.record(SysCommand::FrontAppNow);
        self.query_ready(SysItem::FrontAppQuery)?;
        Ok(Timed { at: self.times_at(self.now), value: self.front.clone() })
    }

    fn app_icon(&mut self, app: &pulse_types::model::AppKey, _path: Option<&str>) -> Option<crate::icon::AppIcon> {
        self.icons.get(app.as_str()).cloned()
    }

    fn local_offset(&mut self, utc_ms: i64) -> Result<i32, SysError> {
        self.record(SysCommand::LocalOffset { utc_ms });
        self.query_ready(SysItem::LocalOffset)?;
        // The offset of the last script line whose wall clock is not after the asked moment.
        let offset = self
            .steps
            .iter()
            .rev()
            .find(|s| s.wall_utc_ms <= utc_ms)
            .or_else(|| self.steps.first())
            .map(|s| s.off_min)
            .unwrap_or(0);
        Ok(offset)
    }

    fn idle_seconds_now(&mut self) -> Result<Timed<u32>, SysError> {
        self.record(SysCommand::IdleSecondsNow);
        self.query_ready(SysItem::IdleSecondsQuery)?;
        // Before the first `input` line the user counts as idle since the start of the script (mono 0).
        let since = self.last_input_ms.unwrap_or(0);
        let secs = ((self.now - since.min(self.now)) / 1000) as u32;
        Ok(Timed { at: self.times_at(self.now), value: secs })
    }

    fn show_alert(&mut self, command: DoShowAlert) -> Result<(), SysError> {
        let id = command.command_id;
        self.record(SysCommand::ShowAlert(command));
        self.run_command(SysItem::Alerts, id)
    }

    fn play_sound(&mut self, command: DoPlaySound) -> Result<(), SysError> {
        let id = command.command_id;
        self.record(SysCommand::PlaySound(command));
        self.run_command(SysItem::Alerts, id)
    }

    fn clear_alert(&mut self, command: DoClearAlert) -> Result<(), SysError> {
        let id = command.command_id;
        self.record(SysCommand::ClearAlert(command));
        self.run_command(SysItem::Alerts, id)
    }

    fn minimize_app(&mut self, command: DoMinimizeApp) -> Result<(), SysError> {
        let id = command.command_id;
        self.record(SysCommand::MinimizeApp(command));
        self.run_command(SysItem::MinimizeApp, id)
    }

    fn close_app(&mut self, command: DoCloseApp) -> Result<(), SysError> {
        let id = command.command_id;
        self.record(SysCommand::CloseApp(command));
        self.run_command(SysItem::CloseApp, id)
    }

    fn set_tray(&mut self, command: DoTrayState) -> Result<(), SysError> {
        let id = command.command_id;
        self.record(SysCommand::SetTray(command));
        self.run_command(SysItem::Tray, id)
    }

    fn screen_action(&mut self, command: DoScreenAction) -> Result<(), SysError> {
        let id = command.command_id;
        let item = match command.action {
            ScreenAction::Lock => SysItem::LockScreen,
            ScreenAction::GreyOn | ScreenAction::GreyOff => SysItem::GreyScreen,
            ScreenAction::Unknown => return Err(SysError::Failed("the screen action is not known".to_string())),
        };
        self.record(SysCommand::ScreenAction(command));
        self.run_command(item, id)
    }
}
