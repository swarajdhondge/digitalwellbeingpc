//! The test rig: it drives the counting core from the fake system part and records the calls for the sink.
//!
//! This is the loop that the service will own: it feeds the events of the system part, plays the one timer (feeds a
//! wake at the moment that the core asked for), answers the front app query, and writes the calls to a sink.
//! `tests/tables.rs` and `tests/ported.rs` both use it.
#![allow(dead_code)]

use pulse_core::counting::*;
use pulse_core::time::{local_midnight_utc, MS_PER_DAY};
use pulse_sys::fake::script::{Action, Script};
use pulse_sys::fake::{FakeSystemPart, Lose};
use pulse_sys::{SysEvent, SystemPart};
use std::collections::BTreeMap;

/// A row as the recording sink holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rec {
    pub row: RowRef,
    pub table: RowTable,
    pub app: Option<AppInfo>,
    pub start_ms: i64,
    /// The end for a closed row, the last seen time for an open one.
    pub end_ms: i64,
    pub off_min: i32,
    pub day: i64,
    pub flags: u32,
    pub open: bool,
}

/// Records the calls of the core, as the store will write them.
#[derive(Debug, Default)]
pub struct RecordingSink {
    /// Rows in the order in which they were opened.
    pub rows: Vec<Rec>,
    /// `day_total.screen_ms` by local day.
    pub screen_ms: BTreeMap<i64, i64>,
    /// `day_total.segs` by local day.
    pub segs: BTreeMap<i64, i64>,
    /// `day_app.ms` by (local day, app key).
    pub app_ms: BTreeMap<(i64, String), i64>,
    /// `day_app.n` by (local day, app key).
    pub app_n: BTreeMap<(i64, String), i64>,
    /// How many calls of each kind came: open, update, close, add.
    pub counts: [usize; 4],
}

impl Sink for RecordingSink {
    fn open_row(&mut self, r: &OpenRow) {
        self.counts[0] += 1;
        self.rows.push(Rec {
            row: r.row,
            table: r.table,
            app: r.app.clone(),
            start_ms: r.start_ms,
            end_ms: r.start_ms,
            off_min: r.off_min,
            day: r.day,
            flags: 0,
            open: true,
        });
    }

    fn update_last_seen(&mut self, row: RowRef, end_ms: i64) {
        self.counts[1] += 1;
        let rec = self.rows.iter_mut().rev().find(|r| r.row == row && r.open).expect("last seen of a row that is not open");
        rec.end_ms = end_ms;
    }

    fn close_row(&mut self, row: RowRef, end_ms: i64, flags: u32) {
        self.counts[2] += 1;
        let rec = self.rows.iter_mut().rev().find(|r| r.row == row && r.open).expect("close of a row that is not open");
        assert!(end_ms >= rec.start_ms, "a row must not end before it starts: {rec:?} end {end_ms}");
        rec.end_ms = end_ms;
        rec.flags = flags;
        rec.open = false;
    }

    fn add_to_daily_total(&mut self, add: &DailyAdd) {
        self.counts[3] += 1;
        match add {
            DailyAdd::Screen { day, ms } => {
                *self.screen_ms.entry(*day).or_default() += ms;
                *self.segs.entry(*day).or_default() += 1;
            }
            DailyAdd::App { day, app, ms } => {
                *self.app_ms.entry((*day, app.as_str().to_string())).or_default() += ms;
                *self.app_n.entry((*day, app.as_str().to_string())).or_default() += 1;
            }
        }
    }
}

impl RecordingSink {
    pub fn app_rows(&self) -> Vec<&Rec> {
        self.rows.iter().filter(|r| r.table == RowTable::AppUse).collect()
    }

    pub fn screen_rows(&self) -> Vec<&Rec> {
        self.rows.iter().filter(|r| r.table == RowTable::ScreenSeg).collect()
    }

    pub fn screen_of(&self, day: i64) -> i64 {
        self.screen_ms.get(&day).copied().unwrap_or(0)
    }

    pub fn app_of(&self, day: i64, key: &str) -> i64 {
        self.app_ms.get(&(day, key.to_string())).copied().unwrap_or(0)
    }

    /// The sum of the app time of all apps of a day (`day_total.app_ms`).
    pub fn app_total_of(&self, day: i64) -> i64 {
        self.app_ms.iter().filter(|((d, _), _)| *d == day).map(|(_, v)| v).sum()
    }

    /// The open rows, as the store reads them at the next start after a crash.
    pub fn stale_rows(&self) -> Vec<StaleRow> {
        self.rows
            .iter()
            .filter(|r| r.open)
            .map(|r| StaleRow {
                row: r.row,
                table: r.table,
                app: r.app.as_ref().map(|a| a.key.clone()),
                day: r.day,
                start_ms: r.start_ms,
                last_seen_ms: r.end_ms,
            })
            .collect()
    }
}

/// The rig. See the module text.
pub struct Rig {
    pub fake: FakeSystemPart,
    pub core: Core,
    pub sink: RecordingSink,
    steps: Vec<(u64, bool)>,
    steps_done: usize,
    wake_at: Option<u64>,
    anchor: (u64, i64),
    idle_pending: Option<u64>,
    /// The monotonic time that the rig has run to.
    pub now_mono: u64,
    /// How many front app queries the core asked for.
    pub queries: usize,
    /// When `false` the rig plays no timer: no wake is fed (a timer that never fires).
    pub timer_on: bool,
}

impl Rig {
    /// Make the rig from the text of a script. `lost_lines` are line numbers (from 1) of the script whose events
    /// the system part loses; the world still changes. Time does not move until `start`.
    pub fn new(script_text: &str, lost_lines: &[usize]) -> Rig {
        let script = Script::parse(script_text).unwrap_or_else(|e| panic!("{e}"));
        let steps = script.steps.iter().map(|s| (s.mono_ms, matches!(s.action, Action::Input))).collect();
        let mut fake = FakeSystemPart::new(script);
        for l in lost_lines {
            fake.lose(Lose::Line(*l));
        }
        Rig {
            fake,
            core: Core::new(),
            sink: RecordingSink::default(),
            steps,
            steps_done: 0,
            wake_at: None,
            anchor: (0, 0),
            idle_pending: None,
            now_mono: 0,
            queries: 0,
            timer_on: true,
        }
    }

    /// Like `new`, for the tests that use the day and clock constants of this file (`MONO0`, `D0`, `OFF`). The fake
    /// system part knows the wall clock only from its script lines, so a script with no line has no wall clock at
    /// all. This adds one harmless first line, ten days before the test day, that fixes the wall clock and the
    /// offset. The line numbers in `lost_lines` are the numbers of the lines that the caller wrote.
    pub fn with_anchor(script_text: &str, lost_lines: &[usize]) -> Rig {
        let anchor = format!(
            "at {} wall {} off {} front none\n",
            MONO0 as i64 - 10 * DAY_MS,
            D0 - 10 * DAY_MS,
            OFF
        );
        let shifted: Vec<usize> = lost_lines.iter().map(|l| l + 1).collect();
        Rig::new(&format!("{anchor}{script_text}"), &shifted)
    }

    /// Run the fake to just before `mono` and throw the events away: the world before the core exists. A line at
    /// `mono` itself is not history: it is the first event that the core gets after its start.
    fn history_to(&mut self, mono: u64) {
        let upto = mono.saturating_sub(1);
        self.fake.advance_to(upto);
        while self.fake.poll_event().is_some() {}
        self.book_steps(upto);
        self.now_mono = mono;
    }

    /// Bookkeeping for the idle notice that the rig has to wait for: the fake makes it from the input lines.
    fn book_steps(&mut self, t: u64) {
        while self.steps_done < self.steps.len() && self.steps[self.steps_done].0 <= t {
            let (mono, is_input) = self.steps[self.steps_done];
            if is_input {
                self.idle_pending = Some(mono + u64::from(pulse_core::counting::constants::IDLE_THRESHOLD_S) * 1000);
            }
            self.steps_done += 1;
        }
        if self.idle_pending.is_some_and(|d| d <= t) {
            self.idle_pending = None;
        }
    }

    /// Start the core at `m`. Script lines before `m.mono_ms` are history: they set the world and nothing else. The idle thresholds are registered first, so that a notice that is late (the user is idle already)
    /// reaches the core before it starts.
    pub fn start(&mut self, m: Moment) {
        self.history_to(m.mono_ms);
        self.anchor = (m.mono_ms, m.utc_ms);
        self.begin(m);
    }

    fn begin(&mut self, m: Moment) {
        self.fake.start().expect("the fake starts");
        let thresholds: Vec<u32> = self.core.idle_thresholds().to_vec();
        self.fake.register_idle_thresholds(&thresholds).expect("register idle thresholds");
        // Notices that came before the start only tell the core what it needs to know.
        while let Some(ev) = self.fake.poll_event() {
            let _ = self.core.step(Input::Event { event: &ev, offset_min: ev.at.wall.offset_min });
        }
        let out = self.core.step(Input::Start(m));
        self.handle(out);
    }

    /// Write the calls to the sink, keep the timer the core asks for, and answer a front app query.
    fn handle(&mut self, out: Output) {
        out.apply(&mut self.sink);
        self.wake_at = if self.timer_on { out.next_wake_mono_ms } else { None };
        if out.query_front {
            self.queries += 1;
            let answer = self.fake.front_app_now().expect("the fake answers the front app query");
            self.anchor = (answer.at.mono_ms, answer.at.wall.utc_ms);
            let out2 = self.core.step(Input::FrontAnswer { answer: &answer, offset_min: answer.at.wall.offset_min });
            self.handle(out2);
        }
    }

    fn feed(&mut self, ev: SysEvent) {
        if ev.at.mono_ms >= self.anchor.0 {
            self.anchor = (ev.at.mono_ms, ev.at.wall.utc_ms);
        }
        let out = self.core.step(Input::Event { event: &ev, offset_min: ev.at.wall.offset_min });
        self.handle(out);
    }

    /// The moment at a monotonic time: the wall clock follows the last known pair, the offset is the PC's own.
    pub fn moment_at(&mut self, mono: u64) -> Moment {
        let utc_ms = self.anchor.1 + (mono as i64 - self.anchor.0 as i64);
        let offset_min = self.fake.local_offset(utc_ms).expect("the fake gives the offset");
        Moment { mono_ms: mono, utc_ms, offset_min }
    }

    /// Run to the monotonic time `t_end`, in the order of time: script lines, idle notices, and the wake that the
    /// core asked for. At one moment the events go first and the wake after them.
    pub fn run_until(&mut self, t_end: u64) {
        loop {
            let mut t: Option<u64> = None;
            let mut want = |c: Option<u64>| {
                if let Some(c) = c.filter(|c| *c <= t_end) {
                    t = Some(t.map_or(c, |x| x.min(c)));
                }
            };
            want(self.steps.get(self.steps_done).map(|s| s.0));
            want(self.wake_at);
            want(self.idle_pending);
            let Some(t) = t else { break };
            let t = t.max(self.now_mono);
            self.fake.advance_to(t);
            self.now_mono = t;
            self.book_steps(t);
            while let Some(ev) = self.fake.poll_event() {
                self.feed(ev);
            }
            if self.wake_at.is_some_and(|w| w <= t) {
                let m = self.moment_at(t);
                let out = self.core.step(Input::Wake(m));
                self.handle(out);
            }
        }
        self.fake.advance_to(t_end);
        self.now_mono = self.now_mono.max(t_end);
    }

    /// Feed the wake that the core asked for, now (a late timer fires at last).
    pub fn wake_now(&mut self) {
        let m = self.moment_at(self.now_mono);
        let out = self.core.step(Input::Wake(m));
        self.handle(out);
    }

    /// A person deletes the data of a local day. The store deletes the rows and the totals of the day (data-format
    /// 5.4); the core is told to forget its running state and opens new rows from now.
    pub fn forget_today(&mut self, day: i64) {
        self.sink.rows.retain(|r| r.day != day);
        self.sink.screen_ms.remove(&day);
        self.sink.segs.remove(&day);
        self.sink.app_ms.retain(|(d, _), _| *d != day);
        self.sink.app_n.retain(|(d, _), _| *d != day);
        let m = self.moment_at(self.now_mono);
        let out = self.core.step(Input::ForgetToday(m));
        self.handle(out);
    }

    /// The open rows of one table.
    pub fn open_of(&self, table: RowTable) -> Vec<OpenRowView> {
        self.core.open_rows().into_iter().filter(|r| r.table == table).collect()
    }

    /// Stop the core at the monotonic time that the rig has run to.
    pub fn stop(&mut self) {
        let m = self.moment_at(self.now_mono);
        let out = self.core.step(Input::Stop(m));
        self.handle(out);
    }

    /// The service dies: the core is gone, nothing is written, and the events of the system part are lost until
    /// `restart`.
    pub fn crash(&mut self) {
        self.core = Core::new();
        self.wake_at = None;
    }

    /// A new service starts at `m`: it closes the rows that the crash left open, then starts counting.
    pub fn restart(&mut self, m: Moment) {
        self.history_to(m.mono_ms);
        self.anchor = (m.mono_ms, m.utc_ms);
        let stale = self.sink.stale_rows();
        let out = self.core.recover(&stale);
        out.apply(&mut self.sink);
        self.begin(m);
    }

    /// Today so far, as the live view gives it, at the monotonic time that the rig has run to.
    pub fn today(&mut self, day: i64) -> pulse_core::live::TodayView {
        let m = self.moment_at(self.now_mono);
        let live: Vec<pulse_core::live::LiveRow> = self.core.open_rows().iter().map(Into::into).collect();
        let persisted_apps: Vec<pulse_core::live::PersistedApp> = self
            .sink
            .app_ms
            .iter()
            .filter(|((d, _), _)| *d == day)
            .map(|((_, key), ms)| {
                let info = self
                    .sink
                    .rows
                    .iter()
                    .filter_map(|r| r.app.as_ref())
                    .find(|a| a.key.as_str() == key)
                    .cloned()
                    .expect("an app with time has a row");
                pulse_core::live::PersistedApp { app: info, ms: *ms }
            })
            .collect();
        pulse_core::live::today_so_far(day, m.offset_min, self.now_mono, self.sink.screen_of(day), &persisted_apps, &live)
    }
}

// ---- time helpers for the tests: all times are local time of 2026-12-12 in Berlin (+01:00) ------------------------

/// The offset of the test day.
pub const OFF: i32 = 60;
/// 2026-12-12 00:00:00 +01:00, in UTC milliseconds.
pub const D0: i64 = 1_797_030_000_000;
/// The local day number of 2026-12-12.
pub const DAY0: i64 = 20_799;
/// The monotonic time of local midnight of the test day. Large, so that tests can use times before midnight.
pub const MONO0: u64 = 1_000_000_000;

/// Milliseconds from a clock time.
pub const fn hms(h: i64, m: i64, s: i64) -> i64 {
    ((h * 60 + m) * 60 + s) * 1000
}

/// A moment, `ms` after local midnight of the test day.
pub fn mo(ms: i64) -> Moment {
    Moment { mono_ms: (MONO0 as i64 + ms) as u64, utc_ms: D0 + ms, offset_min: OFF }
}

/// The monotonic time `ms` after local midnight of the test day.
pub fn mono(ms: i64) -> u64 {
    (MONO0 as i64 + ms) as u64
}

/// One script line at `ms` after local midnight of the test day, with `rest` as the step.
pub fn line(ms: i64, rest: &str) -> String {
    format!("at {} wall {} off {} {}", MONO0 as i64 + ms, D0 + ms, OFF, rest)
}

/// A front app line: `key` is the app key, `name` the display name.
pub fn front(ms: i64, key: &str, name: &str) -> String {
    line(ms, &format!("front {key} \"{name}\""))
}

/// A clock jump line: at the monotonic time `ms` (and the wall time `ms`) the wall clock goes to `to_ms`, which is
/// also counted from local midnight of the test day.
pub fn jump(ms: i64, to_ms: i64) -> String {
    line(ms, &format!("clockjump {}", D0 + to_ms))
}

/// A jump line whose wall clock before the jump is not the monotonic time (a second jump at the same moment).
pub fn jump_from(ms: i64, wall_before_ms: i64, to_ms: i64) -> String {
    format!("at {} wall {} off {} clockjump {}", MONO0 as i64 + ms, D0 + wall_before_ms, OFF, D0 + to_ms)
}

/// UTC milliseconds of `ms` after local midnight of the test day.
pub fn utc(ms: i64) -> i64 {
    D0 + ms
}

/// The local day number of `n` days after the test day.
pub fn day(n: i64) -> i64 {
    DAY0 + n
}

/// The UTC moment of local midnight of day `d` with the test offset.
pub fn midnight(d: i64) -> i64 {
    local_midnight_utc(d, OFF)
}

pub const DAY_MS: i64 = MS_PER_DAY;

/// Join script lines.
pub fn script(lines: &[String]) -> String {
    lines.join("\n")
}
