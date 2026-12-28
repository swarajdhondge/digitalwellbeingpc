//! The counting state machine: screen time and app time, with the rules of Pulse 2.6.0.
//!
//! One input at a time goes in (a system event with its two times, an answer to the front app query, a wake, a
//! start, a stop). Calls for the sink and the next moment to wake come out. The core has no clock, no timer and no
//! thread: every time comes in with the input. Durations come from the monotonic time `mono_ms`; the wall
//! clock only labels rows (data-format 4.2).
//!
//! The rules, with the place in the 2.x code (the project notes, checked against the code):
//! - Screen time is active seconds. It stops at the idle notice (last input + 300 s: the first 300 s of idle count,
//!   2.x STT:241-276) unless sound plays or the front window is full screen (STT:241, ActivityDetector). It starts
//!   again when input returns (STT:284-295). Lock, sleep, sign out and remote disconnect pause it; unlock, wake and
//!   remote connect resume it (App.xaml.cs:321-368).
//! - App time is one row per stretch in front (AUT:OnAppChanged). It ends at the same idle notice unless the front
//!   app is full screen or is playing sound (AUT:297, ActivityDetector.IsForegroundConsuming). While away, focus
//!   events are ignored (AUT:381). The time that the user was idle is not trimmed back, because the row ends at the
//!   notice, which is last input + 300 s.
//! - A row that crosses local midnight is cut at exactly local midnight (AUT:223-235; data-format 4.4).
//! - A clock jump (the wall clock against the monotonic clock, more than 2 s apart), a clock change or a zone
//!   change event, or a change of the offset closes the open rows with the CLOCK flag and opens new ones. The jump
//!   is not credited to any row (data-format 4.5).
//! - The safety check: while the session is not locked or asleep, also while idle, the core asks every 5 s for the
//!   front app (A13; 2.x looks every second, AUT:337-361). The answer opens a missing row, replaces a row of the
//!   wrong app (A14) and carries the full-screen flag.
//! - Silence: more than 60 s between two inputs while a row is open is a freeze or a sleep that no event told of.
//!   Screen time counts 1 s for it, the app row ends at the last input (2.x MaxTickGap, STT:236, AUT:302-315).
//! - Crash safety: every open row gets "last seen" every 10 s. `Core::recover` closes the rows that a
//!   crash left open, at their last seen time.

use super::constants::*;
use super::sink::*;
use crate::time::{local_day, local_midnight_utc};
use pulse_sys::{FrontApp, SessionKind, SysEvent, SysEventKind, Timed};
use pulse_types::model::AppKey;

/// One moment, as the service knows it: the monotonic time, the wall clock in UTC and the offset of the PC's own
/// time zone for that moment (data-format 4.5: the core ignores the offset that the helper reads).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    pub mono_ms: u64,
    pub utc_ms: i64,
    pub offset_min: i32,
}

/// The state of screen time (2.x `TrackingState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackingState {
    /// Counting.
    Active,
    /// The user is past the idle threshold and nothing keeps the screen time running.
    Idle,
    /// Locked, asleep, signed out or a remote session is gone.
    Paused,
}

/// A row that a crash left open, as the store reads it at the next start (data-format 4.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaleRow {
    /// The name that the store gives the row in this run.
    pub row: RowRef,
    pub table: RowTable,
    /// The app of an `AppUse` row.
    pub app: Option<AppKey>,
    pub day: i64,
    pub start_ms: i64,
    /// The stored `end_ms` of an open row: the last seen time.
    pub last_seen_ms: i64,
}

/// What goes into the core.
#[derive(Debug, Clone)]
pub enum Input<'a> {
    /// The service starts counting (after `Core::recover`). The core asks for the front app.
    Start(Moment),
    /// An event of the system part. `offset_min` is the offset of the PC's own zone for the event's moment.
    Event { event: &'a SysEvent, offset_min: i32 },
    /// The answer to a front app query (`Output::query_front`).
    FrontAnswer { answer: &'a Timed<FrontApp>, offset_min: i32 },
    /// The timer that the core asked for (`Output::next_wake_mono_ms`) fired.
    Wake(Moment),
    /// The service stops: every open row is closed.
    Stop(Moment),
    /// A person deleted today's data. The store already deleted the open rows (data-format 5.4); the core opens
    /// new ones from now.
    ForgetToday(Moment),
}

/// What comes out of the core for one input.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Output {
    /// Calls for the sink, in order. The service writes them in one transaction.
    pub calls: Vec<SinkCall>,
    /// The next monotonic moment at which the core must be woken (`Input::Wake`), or `None`. It replaces the one
    /// from the last output.
    pub next_wake_mono_ms: Option<u64>,
    /// The core wants the front app now: the service asks the system part and gives the answer as
    /// `Input::FrontAnswer`.
    pub query_front: bool,
}

impl Output {
    /// Hand every call to a sink, in order.
    pub fn apply(&self, sink: &mut dyn Sink) {
        for c in &self.calls {
            c.apply(sink);
        }
    }
}

/// An open row, for the live view and for tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRowView {
    pub row: RowRef,
    pub table: RowTable,
    pub app: Option<AppInfo>,
    pub start_mono_ms: u64,
    pub start_ms: i64,
    pub off_min: i32,
    pub day: i64,
}

#[derive(Debug, Clone)]
struct Row {
    row: RowRef,
    table: RowTable,
    app: Option<AppInfo>,
    start_mono: u64,
    start_utc: i64,
    off_min: i32,
    day: i64,
}

impl Row {
    /// The end of the row at a monotonic time: the start plus the monotonic time that passed (data-format 4.2).
    fn end_utc(&self, mono: u64) -> i64 {
        self.start_utc + mono.saturating_sub(self.start_mono) as i64
    }

    fn next_midnight_utc(&self) -> i64 {
        local_midnight_utc(self.day + 1, self.off_min)
    }

    /// The monotonic time of the next local midnight, in the frame of this row (its start and its offset).
    fn cut_mono(&self) -> u64 {
        self.start_mono + (self.next_midnight_utc() - self.start_utc) as u64
    }

    fn view(&self) -> OpenRowView {
        OpenRowView {
            row: self.row,
            table: self.table,
            app: self.app.clone(),
            start_mono_ms: self.start_mono,
            start_ms: self.start_utc,
            off_min: self.off_min,
            day: self.day,
        }
    }
}

/// The counting state machine. See the module text.
#[derive(Debug)]
pub struct Core {
    next_ref: u64,
    started: bool,
    stopped: bool,
    state: TrackingState,
    screen: Option<Row>,
    app: Option<Row>,
    /// The last moment that the core processed. A moment never goes back.
    last: Option<Moment>,
    /// The user is past the idle threshold (a notice came, and input has not returned).
    idle_past: bool,
    /// The app side is away: past the threshold, and the front app is not being watched or listened to.
    away: bool,
    /// The front app as the last event or answer said.
    front: FrontApp,
    /// Sound is playing now (the last sound sample).
    audio_playing: bool,
    playing_apps: Vec<AppKey>,
    last_note_mono: Option<u64>,
    last_check_mono: Option<u64>,
}

impl Default for Core {
    fn default() -> Self {
        Core::new()
    }
}

impl Core {
    pub fn new() -> Core {
        Core {
            next_ref: 1,
            started: false,
            stopped: false,
            state: TrackingState::Active,
            screen: None,
            app: None,
            last: None,
            idle_past: false,
            away: false,
            front: FrontApp::Nothing,
            audio_playing: false,
            playing_apps: Vec::new(),
            last_note_mono: None,
            last_check_mono: None,
        }
    }

    /// The idle thresholds that the service registers with the system part, in seconds.
    pub fn idle_thresholds(&self) -> &'static [u32] {
        &IDLE_THRESHOLDS_S
    }

    pub fn state(&self) -> TrackingState {
        self.state
    }

    /// The app side is away (past the threshold and the front app is not being consumed).
    pub fn is_away(&self) -> bool {
        self.away
    }

    /// What the website core needs: the app in front and whether the session is live. `None` before the first input. Call it
    /// after every step and give it to `websites::WebCore`. As in 2.x there is no idle check: a browser left in front counts
    /// until the session locks or sleeps (`state` is `Paused` then).
    pub fn site_context(&self) -> Option<crate::websites::SiteContext> {
        let at = self.last?;
        let front = match &self.front {
            FrontApp::App { app, name, path, .. } => Some(AppInfo { key: app.clone(), name: name.clone(), path: path.clone() }),
            FrontApp::Nothing => None,
        };
        let active = self.live() && self.state != TrackingState::Paused;
        Some(crate::websites::SiteContext { at, front, active, end_mono_ms: at.mono_ms })
    }

    /// The open rows, screen row first.
    pub fn open_rows(&self) -> Vec<OpenRowView> {
        self.screen.iter().chain(self.app.iter()).map(Row::view).collect()
    }

    /// Close the rows that a crash left open, each at its last seen time, with the CRASH flag. Call it before
    /// `Input::Start` (data-format 4.3). An end before the start becomes the start.
    pub fn recover(&mut self, rows: &[StaleRow]) -> Output {
        let mut out = Output::default();
        for r in rows {
            self.next_ref = self.next_ref.max(r.row.0 + 1);
            let end = r.last_seen_ms.max(r.start_ms);
            out.calls.push(SinkCall::CloseRow { row: r.row, end_ms: end, flags: flags::CRASH });
            let ms = end - r.start_ms;
            match (r.table, &r.app) {
                (RowTable::AppUse, Some(app)) => {
                    out.calls.push(SinkCall::AddToDailyTotal(DailyAdd::App { day: r.day, app: app.clone(), ms }))
                }
                (RowTable::ScreenSeg, _) => out.calls.push(SinkCall::AddToDailyTotal(DailyAdd::Screen { day: r.day, ms })),
                // An app row with no app cannot be counted for an app; the row is closed, no total changes.
                (RowTable::AppUse, None) => {}
            }
        }
        out
    }

    /// Give one input. See `Input`.
    pub fn step(&mut self, input: Input<'_>) -> Output {
        let mut out = Output::default();
        match input {
            Input::Start(m) => self.on_start(m, &mut out),
            Input::Event { event, offset_min } => self.on_event(event, offset_min, &mut out),
            Input::FrontAnswer { answer, offset_min } => self.on_front_answer(answer, offset_min, &mut out),
            Input::Wake(m) => {
                if self.live() {
                    self.advance(m, &mut out);
                    self.finish(&mut out);
                }
            }
            Input::Stop(m) => self.on_stop(m, &mut out),
            Input::ForgetToday(m) => self.on_forget_today(m, &mut out),
        }
        out.calls = elide_zero_rows(std::mem::take(&mut out.calls));
        out
    }

    fn live(&self) -> bool {
        self.started && !self.stopped
    }

    // ---- inputs ----------------------------------------------------------------------------------------------

    fn on_start(&mut self, m: Moment, out: &mut Output) {
        if self.started {
            return;
        }
        self.started = true;
        self.stopped = false;
        self.last = Some(m);
        self.state = TrackingState::Active;
        let screen = self.open(RowTable::ScreenSeg, None, m, out);
        self.screen = Some(screen);
        self.away = false;
        // AppUsageTracker.Start: SynthesizeInitialFocus reads the app that is in front already.
        out.query_front = true;
        self.last_check_mono = Some(m.mono_ms);
        self.last_note_mono = Some(m.mono_ms);
        self.reevaluate(m, m.mono_ms, out);
        self.finish(out);
    }

    fn on_stop(&mut self, m: Moment, out: &mut Output) {
        if !self.live() {
            return;
        }
        let (now, _) = self.advance(m, out);
        if let Some(r) = self.screen.take() {
            self.close(r, now.mono_ms, 0, out);
        }
        if let Some(r) = self.app.take() {
            self.close(r, now.mono_ms, 0, out);
        }
        self.stopped = true;
        self.finish(out);
    }

    fn on_forget_today(&mut self, m: Moment, out: &mut Output) {
        if !self.live() {
            return;
        }
        let (now, _) = self.advance(m, out);
        // The store deleted the open rows with the day. Open new ones from now, with no close and no totals.
        if let Some(r) = self.screen.take() {
            let row = self.open(r.table, r.app, now, out);
            self.screen = Some(row);
        }
        if let Some(r) = self.app.take() {
            let row = self.open(r.table, r.app, now, out);
            self.app = Some(row);
        }
        self.last_note_mono = Some(now.mono_ms);
        self.finish(out);
    }

    fn on_event(&mut self, ev: &SysEvent, offset_min: i32, out: &mut Output) {
        if !self.live() {
            self.remember(ev);
            return;
        }
        let m = Moment { mono_ms: ev.at.mono_ms, utc_ms: ev.at.wall.utc_ms, offset_min };
        let (now, restarted) = self.advance(m, out);
        match &ev.kind {
            SysEventKind::FrontAppChanged(f) => {
                self.front = f.clone();
                self.on_front_changed(now, out);
            }
            SysEventKind::IdleThresholdPassed { seconds } => {
                if *seconds == IDLE_THRESHOLD_S {
                    self.idle_past = true;
                    // The user stopped `seconds` before the notice, so the notice time is the end of the credit.
                    self.reevaluate(now, ev.at.mono_ms.min(now.mono_ms), out);
                }
            }
            SysEventKind::InputReturned => {
                self.idle_past = false;
                self.reevaluate(now, now.mono_ms, out);
            }
            SysEventKind::Session(kind) => self.on_session(kind, now, restarted, out),
            SysEventKind::Sound(s) => {
                self.audio_playing = s.playing;
                self.playing_apps = s.playing_apps.clone();
                self.reevaluate(now, now.mono_ms, out);
            }
            SysEventKind::AlertClicked { .. }
            | SysEventKind::OsFocus { .. }
            | SysEventKind::Site { .. }
            | SysEventKind::TrayAction { .. }
            | SysEventKind::TrayOpen
            | SysEventKind::TrayOpenAt(_)
            | SysEventKind::CommandResult { .. }
            | SysEventKind::Error { .. }
            | SysEventKind::CapabilitiesChanged(_) => {}
        }
        self.finish(out);
    }

    /// An event before the start or after the stop: keep what it says, change no row.
    fn remember(&mut self, ev: &SysEvent) {
        match &ev.kind {
            SysEventKind::FrontAppChanged(f) => self.front = f.clone(),
            SysEventKind::IdleThresholdPassed { seconds } => {
                if *seconds == IDLE_THRESHOLD_S {
                    self.idle_past = true;
                }
            }
            SysEventKind::InputReturned => self.idle_past = false,
            SysEventKind::Sound(s) => {
                self.audio_playing = s.playing;
                self.playing_apps = s.playing_apps.clone();
            }
            _ => {}
        }
    }

    fn on_front_answer(&mut self, answer: &Timed<FrontApp>, offset_min: i32, out: &mut Output) {
        if !self.live() {
            self.front = answer.value.clone();
            return;
        }
        let m = Moment { mono_ms: answer.at.mono_ms, utc_ms: answer.at.wall.utc_ms, offset_min };
        let (now, _) = self.advance(m, out);
        self.front = answer.value.clone();
        if self.state != TrackingState::Paused {
            // Table A14: a row that runs for another app than the one in front was left by a missed event. It is
            // closed and the right row opens now. (2.x only makes a missing row, AUT:337-341.)
            let wrong = match (&answer.value, &self.app) {
                (FrontApp::App { app, .. }, Some(r)) => r.app.as_ref().is_some_and(|a| a.key != *app),
                (FrontApp::Nothing, Some(_)) => true,
                _ => false,
            };
            if wrong {
                if let Some(r) = self.app.take() {
                    self.close(r, now.mono_ms, 0, out);
                }
            }
            self.reevaluate(now, now.mono_ms, out);
            if self.app.is_none() && !self.away {
                self.open_app_from_front(now, out);
            }
        }
        self.finish(out);
    }

    fn on_front_changed(&mut self, now: Moment, out: &mut Output) {
        if self.state == TrackingState::Paused {
            return;
        }
        // The next safety check is 5 s after the last sign of the front app.
        self.last_check_mono = Some(now.mono_ms);
        // OnAppChanged: the event ends the row that runs, whatever app it shows.
        if let Some(r) = self.app.take() {
            self.close(r, now.mono_ms, 0, out);
        }
        self.reevaluate(now, now.mono_ms, out);
        if self.app.is_none() && !self.away {
            self.open_app_from_front(now, out);
        }
    }

    fn on_session(&mut self, kind: &SessionKind, now: Moment, restarted: bool, out: &mut Output) {
        match kind {
            SessionKind::Locked | SessionKind::GoingToSleep | SessionKind::SigningOut | SessionKind::RemoteDisconnected => {
                self.pause(now, out)
            }
            SessionKind::Unlocked | SessionKind::WokeUp | SessionKind::RemoteConnected => self.resume(now, out),
            SessionKind::ClockChanged { .. } | SessionKind::TimeZoneChanged => {
                // HandleTimeChanged and FlushCurrentSession: the rows that run are closed and started again.
                if !restarted {
                    self.restart_rows(now, out);
                }
            }
        }
    }

    /// `ScreenTimeTracker.Pause` and `AppUsageTracker.Stop`.
    fn pause(&mut self, now: Moment, out: &mut Output) {
        if let Some(r) = self.screen.take() {
            self.close(r, now.mono_ms, 0, out);
        }
        if let Some(r) = self.app.take() {
            self.close(r, now.mono_ms, 0, out);
        }
        self.state = TrackingState::Paused;
    }

    /// `ScreenTimeTracker.Resume` and `AppUsageTracker.Start`.
    fn resume(&mut self, now: Moment, out: &mut Output) {
        if self.state == TrackingState::Paused {
            self.state = TrackingState::Active;
            let screen = self.open(RowTable::ScreenSeg, None, now, out);
            self.screen = Some(screen);
        }
        if let Some(r) = self.app.take() {
            self.close(r, now.mono_ms, 0, out);
        }
        self.away = false;
        self.front = FrontApp::Nothing;
        out.query_front = true;
        self.last_check_mono = Some(now.mono_ms);
        self.reevaluate(now, now.mono_ms, out);
    }

    // ---- the idle and away rules ------------------------------------------------------------------------------

    fn front_fullscreen(&self) -> bool {
        matches!(self.front, FrontApp::App { fullscreen: true, .. })
    }

    fn front_is_playing(&self) -> bool {
        match &self.front {
            FrontApp::App { app, .. } => self.playing_apps.contains(app),
            FrontApp::Nothing => false,
        }
    }

    /// Apply the idle rules to the screen state and the away rule to the app row. `close_at` is the monotonic
    /// time at which a row that ends here ends: the notice time for an idle notice, else now.
    fn reevaluate(&mut self, now: Moment, close_at: u64, out: &mut Output) {
        if self.state == TrackingState::Paused {
            return;
        }
        // Screen time (STT:241): idle past the threshold and not passive (sound anywhere, or a full screen window).
        let passive = self.audio_playing || self.front_fullscreen();
        let want_idle = self.idle_past && !passive;
        match (self.state, want_idle) {
            (TrackingState::Active, true) => {
                if let Some(r) = self.screen.take() {
                    self.close(r, close_at, 0, out);
                }
                self.state = TrackingState::Idle;
            }
            (TrackingState::Idle, false) => {
                let screen = self.open(RowTable::ScreenSeg, None, now, out);
                self.screen = Some(screen);
                self.state = TrackingState::Active;
            }
            _ => {}
        }
        // App time (AUT:297): idle past the threshold and the front app is not full screen and not playing sound.
        let consuming = self.front_fullscreen() || self.front_is_playing();
        let want_away = self.idle_past && !consuming;
        if want_away != self.away {
            self.away = want_away;
            if want_away {
                if let Some(r) = self.app.take() {
                    self.close(r, close_at, 0, out);
                }
            } else if self.app.is_none() {
                // SynthesizeInitialFocus on the return.
                self.open_app_from_front(now, out);
            }
        }
    }

    fn open_app_from_front(&mut self, now: Moment, out: &mut Output) {
        if let FrontApp::App { app, name, path, .. } = self.front.clone() {
            let info = AppInfo { key: app, name, path };
            let row = self.open(RowTable::AppUse, Some(info), now, out);
            self.app = Some(row);
        }
    }

    // ---- time: midnight, clock jumps, last seen, the next wake ------------------------------------------------

    /// Bring the core to the moment `m`: cut rows at local midnight, find a clock jump or an offset change, note
    /// "last seen". Returns the moment used (never before the last one) and whether the rows were restarted.
    fn advance(&mut self, m: Moment, out: &mut Output) -> (Moment, bool) {
        let now = match self.last {
            Some(l) if m.mono_ms < l.mono_ms => l,
            _ => m,
        };
        let mut restarted = false;
        let silent = match self.last {
            Some(l) => now.mono_ms.saturating_sub(l.mono_ms) > MAX_SILENCE_MS,
            None => false,
        };
        if silent && (self.screen.is_some() || self.app.is_some()) {
            self.restart_after_silence(now, out);
            restarted = true;
        }
        if let Some(r) = self.screen.take() {
            let r = self.cut_at_midnight(r, now.mono_ms, out);
            self.screen = Some(r);
        }
        if let Some(r) = self.app.take() {
            let r = self.cut_at_midnight(r, now.mono_ms, out);
            self.app = Some(r);
        }
        if !restarted && (self.screen.is_some() || self.app.is_some()) {
            let drift = match self.last {
                Some(l) => (now.utc_ms - l.utc_ms) - (now.mono_ms as i64 - l.mono_ms as i64),
                None => 0,
            };
            let offset_changed =
                self.screen.iter().chain(self.app.iter()).any(|r| r.off_min != now.offset_min);
            if drift.abs() > CLOCK_JUMP_TOLERANCE_MS || offset_changed {
                self.restart_rows(now, out);
                restarted = true;
            }
        }
        if self.last_note_mono.is_some_and(|n| now.mono_ms >= n + LAST_SEEN_INTERVAL_MS) {
            for r in self.screen.iter().chain(self.app.iter()) {
                out.calls.push(SinkCall::UpdateLastSeen { row: r.row, end_ms: r.end_utc(now.mono_ms) });
            }
            self.last_note_mono = Some(now.mono_ms);
        }
        self.last = Some(now);
        (now, restarted)
    }

    /// Cut a row at every local midnight up to `now_mono`, each at the exact midnight (AUT:223-235). The offset of
    /// the row stays the same.
    fn cut_at_midnight(&mut self, mut r: Row, now_mono: u64, out: &mut Output) -> Row {
        while r.cut_mono() <= now_mono {
            let cut = r.cut_mono();
            let midnight = r.next_midnight_utc();
            let day = r.day + 1;
            let next = Row {
                row: RowRef(self.next_ref),
                table: r.table,
                app: r.app.clone(),
                start_mono: cut,
                start_utc: midnight,
                off_min: r.off_min,
                day,
            };
            self.next_ref += 1;
            self.close(r, cut, 0, out);
            out.calls.push(SinkCall::OpenRow(OpenRow {
                row: next.row,
                table: next.table,
                app: next.app.clone(),
                start_ms: next.start_utc,
                off_min: next.off_min,
                day: next.day,
            }));
            r = next;
        }
        r
    }

    /// Close the rows that run, with the CLOCK flag, and open them again at `now` with the wall clock and the
    /// offset of now (data-format 4.5). The monotonic time between is credited; the jump is not.
    fn restart_rows(&mut self, now: Moment, out: &mut Output) {
        let screen = self.screen.take();
        let app = self.app.take();
        if let Some(r) = &screen {
            self.close(r.clone(), now.mono_ms, flags::CLOCK, out);
        }
        if let Some(r) = &app {
            self.close(r.clone(), now.mono_ms, flags::CLOCK, out);
        }
        if screen.is_some() {
            let row = self.open(RowTable::ScreenSeg, None, now, out);
            self.screen = Some(row);
        }
        if let Some(r) = app {
            let row = self.open(RowTable::AppUse, r.app, now, out);
            self.app = Some(row);
        }
        self.last_note_mono = Some(now.mono_ms);
    }

    /// More than `MAX_SILENCE_MS` passed with no input while rows were open (2.x tick gap, STT:236 and
    /// AUT:302-315). The screen row counts `SILENCE_CREDIT_MS` for it. The app row ends at the last input. Both
    /// are closed with the CLOCK flag and open again now.
    fn restart_after_silence(&mut self, now: Moment, out: &mut Output) {
        let last = self.last.map_or(now.mono_ms, |l| l.mono_ms);
        let screen = self.screen.take();
        let app = self.app.take();
        if let Some(r) = screen {
            let end = (last + SILENCE_CREDIT_MS).min(now.mono_ms);
            let r = self.cut_at_midnight(r, end, out);
            self.close(r, end, flags::CLOCK, out);
            let row = self.open(RowTable::ScreenSeg, None, now, out);
            self.screen = Some(row);
        }
        if let Some(r) = app {
            let r = self.cut_at_midnight(r, last, out);
            let info = r.app.clone();
            self.close(r, last, flags::CLOCK, out);
            let row = self.open(RowTable::AppUse, info, now, out);
            self.app = Some(row);
        }
        self.last_note_mono = Some(now.mono_ms);
    }

    /// The safety check runs while the session is not locked or asleep, also while the user is idle (the design and
    /// the decision on): it repairs a missed front app event and it carries the full-screen flag.
    fn check_needed(&self) -> bool {
        self.live() && self.state != TrackingState::Paused
    }

    /// The end of every input: the safety check, and the next moment to wake.
    fn finish(&mut self, out: &mut Output) {
        let Some(now) = self.last else {
            return;
        };
        if !self.live() {
            out.next_wake_mono_ms = None;
            return;
        }
        if self.check_needed() {
            match self.last_check_mono {
                None => self.last_check_mono = Some(now.mono_ms),
                Some(c) if now.mono_ms >= c + SAFETY_CHECK_INTERVAL_MS => {
                    out.query_front = true;
                    self.last_check_mono = Some(now.mono_ms);
                }
                Some(_) => {}
            }
        } else {
            self.last_check_mono = None;
        }
        let rows_open = self.screen.is_some() || self.app.is_some();
        if !rows_open {
            self.last_note_mono = None;
        } else if self.last_note_mono.is_none() {
            self.last_note_mono = Some(now.mono_ms);
        }
        let mut wake: Option<u64> = None;
        let mut want = |t: u64| wake = Some(wake.map_or(t, |w| w.min(t)));
        for r in self.screen.iter().chain(self.app.iter()) {
            want(r.cut_mono());
        }
        if let Some(n) = self.last_note_mono {
            want(n + LAST_SEEN_INTERVAL_MS);
        }
        if self.check_needed() {
            if let Some(c) = self.last_check_mono {
                want(c + SAFETY_CHECK_INTERVAL_MS);
            }
        }
        out.next_wake_mono_ms = wake;
    }

    // ---- rows ---------------------------------------------------------------------------------------------------

    fn open(&mut self, table: RowTable, app: Option<AppInfo>, at: Moment, out: &mut Output) -> Row {
        let row = RowRef(self.next_ref);
        self.next_ref += 1;
        let day = local_day(at.utc_ms, at.offset_min);
        out.calls.push(SinkCall::OpenRow(OpenRow {
            row,
            table,
            app: app.clone(),
            start_ms: at.utc_ms,
            off_min: at.offset_min,
            day,
        }));
        Row { row, table, app, start_mono: at.mono_ms, start_utc: at.utc_ms, off_min: at.offset_min, day }
    }

    /// Close a row at a monotonic time (never before its start) and add its time to the daily totals.
    fn close(&mut self, r: Row, end_mono: u64, flags: u32, out: &mut Output) {
        let end_utc = r.end_utc(end_mono.max(r.start_mono));
        out.calls.push(SinkCall::CloseRow { row: r.row, end_ms: end_utc, flags });
        let ms = end_utc - r.start_utc;
        match (r.table, r.app) {
            (RowTable::AppUse, Some(app)) => {
                out.calls.push(SinkCall::AddToDailyTotal(DailyAdd::App { day: r.day, app: app.key, ms }))
            }
            (RowTable::ScreenSeg, _) => out.calls.push(SinkCall::AddToDailyTotal(DailyAdd::Screen { day: r.day, ms })),
            (RowTable::AppUse, None) => {}
        }
    }
}

/// A row that opens and closes inside one output, with no time between, never existed for the store: drop its
/// calls (and the total that follows its close). A zero length row that opens in one step and closes in a later
/// one stays, because the store already has it.
fn elide_zero_rows(calls: Vec<SinkCall>) -> Vec<SinkCall> {
    let mut drop = vec![false; calls.len()];
    for (i, c) in calls.iter().enumerate() {
        let SinkCall::OpenRow(o) = c else {
            continue;
        };
        let close = calls.iter().enumerate().skip(i + 1).find_map(|(j, c2)| match c2 {
            SinkCall::CloseRow { row, end_ms, .. } if *row == o.row && *end_ms == o.start_ms => Some(j),
            _ => None,
        });
        if let Some(j) = close {
            drop[i] = true;
            drop[j] = true;
            if matches!(calls.get(j + 1), Some(SinkCall::AddToDailyTotal(_))) {
                drop[j + 1] = true;
            }
            for (k, c3) in calls.iter().enumerate() {
                if matches!(c3, SinkCall::UpdateLastSeen { row, .. } if *row == o.row) {
                    drop[k] = true;
                }
            }
        }
    }
    calls.into_iter().zip(drop).filter(|(_, d)| !d).map(|(c, _)| c).collect()
}
