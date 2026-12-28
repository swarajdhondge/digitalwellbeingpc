//! The rig of the rules tables: it drives the counting core and all rule engines from the fake system part and
//! plays the one timer. It is the loop that the service will own.
//!
//! The counting core gives the usage (screen time today, an app's time, the app of the open row, whether screen time
//! counts). The engines get every event of the system part and the calls of the door (`call` lines of the table).
//! The timer has two sources that fire on their own: the counting core and the engines. Only the wake that the
//! ENGINES ask for is given to the engines; the rig counts those wakes (`wakes N` of a table).
#![allow(dead_code)]

use crate::common::*;
use pulse_core::counting::{Core, Input, Moment, RowTable};
use pulse_core::live::{today_so_far, LiveRow, PersistedApp, TodayView};
use pulse_core::rules::alerts::{AlertEvent, SequentialIds};
use pulse_core::rules::engine::{EngineOut, Engines, HelperCmd};
use pulse_core::rules::focus::{recover_orphans, OrphanFocus};
use pulse_core::rules::zone::StepZone;
use pulse_core::rules::{Ctx, RowCall, RowDetail, RuleRow, SoundCue, UsageView};
use pulse_core::time::{format_local, local_day};
use pulse_sys::fake::script::{Action, Script};
use pulse_sys::fake::FakeSystemPart;
use pulse_sys::{SysEvent, SystemPart};
use pulse_types::change::*;
use pulse_types::model::*;
use std::collections::{BTreeMap, HashMap};

/// A call of the door, from a `call` line of a table.
#[derive(Debug, Clone)]
pub struct Call {
    pub mono_ms: u64,
    pub verb: String,
    pub args: BTreeMap<String, String>,
}

impl Call {
    fn text(&self, k: &str) -> Option<&str> {
        self.args.get(k).map(String::as_str)
    }
    fn num(&self, k: &str) -> Option<u32> {
        self.args.get(k).map(|v| v.parse().unwrap_or_else(|_| panic!("call {}: `{k}` is not a number", self.verb)))
    }
    fn flag(&self, k: &str) -> Option<bool> {
        self.args.get(k).map(|v| match v.as_str() {
            "1" | "on" => true,
            "0" | "off" => false,
            other => panic!("call {}: `{k}` must be 0 or 1, found `{other}`", self.verb),
        })
    }
    fn app(&self) -> AppKey {
        AppKey::new(self.text("app").unwrap_or_else(|| panic!("call {}: `app` is missing", self.verb))).unwrap()
    }
}

/// One thing that the rules did, with the moment and the words of the table.
#[derive(Debug, Clone, PartialEq)]
pub struct Obs {
    /// `alert`, `clear`, `minimize`, `sound_row`, `focus_row`, `focus_note`, `cue` or `save`.
    pub what: &'static str,
    /// The kind of the alert, for `alert` and `clear`.
    pub kind: String,
    pub utc_ms: i64,
    pub text: String,
}

/// What the rig gives to the engines as the usage of the day.
pub struct Snap {
    pub today: TodayView,
    pub counting: bool,
    pub current: Option<(AppKey, String)>,
}

impl UsageView for Snap {
    fn screen_ms_today(&self) -> i64 {
        self.today.screen_ms
    }
    fn screen_counting(&self) -> bool {
        self.counting
    }
    fn app_ms_today(&self, app: &AppKey) -> i64 {
        self.today.apps.iter().filter(|a| a.app.key.as_str().eq_ignore_ascii_case(app.as_str())).map(|a| a.ms).sum()
    }
    fn current_app(&self) -> Option<(AppKey, String)> {
        self.current.clone()
    }
}

#[derive(Debug, Clone)]
struct OpenRule {
    start_ms: i64,
    off_min: i32,
    last_seen_ms: i64,
    detail: RowDetail,
    sound: Option<pulse_core::rules::SoundStats>,
    focus: Option<pulse_core::rules::FocusStats>,
}

pub struct RulesRig {
    pub fake: FakeSystemPart,
    pub core: Core,
    pub sink: RecordingSink,
    pub eng: Engines,
    zone: StepZone,
    steps: Vec<(u64, bool)>,
    steps_done: usize,
    calls: Vec<Call>,
    calls_done: usize,
    core_wake: Option<u64>,
    eng_wake: Option<u64>,
    anchor: (u64, i64),
    idle_pending: Option<u64>,
    pub now_mono: u64,
    /// What the rules did, in order.
    pub obs: Vec<Obs>,
    /// How many wakes of the engines the rig has given.
    pub wakes: usize,
    /// Log the notes ("last seen") of focus rows.
    pub log_notes: bool,
    alert_kinds: HashMap<String, String>,
    minimize_cmds: Vec<(u64, AppKey)>,
    open: HashMap<RuleRow, OpenRule>,
    categories: Vec<(AppKey, Category)>,
}

fn kind_name(k: AlertKind) -> String {
    k.wire_name().to_string()
}

impl RulesRig {
    /// `script_text` is the text for the fake (only `at` lines). `calls` are the door calls of the table.
    pub fn new(script_text: &str, calls: Vec<Call>, start: Moment) -> RulesRig {
        let script = Script::parse(script_text).unwrap_or_else(|e| panic!("{e}"));
        let steps: Vec<(u64, bool)> = script.steps.iter().map(|s| (s.mono_ms, matches!(s.action, Action::Input))).collect();
        // The offsets of the zone: the offset of each line, from the first moment that it is seen.
        let mut zone = StepZone { initial: start.offset_min, steps: Vec::new() };
        let mut last = start.offset_min;
        for s in &script.steps {
            if s.off_min != last {
                zone.steps.push((s.wall_utc_ms, s.off_min));
                last = s.off_min;
            }
        }
        let fake = FakeSystemPart::new(script);
        let ctx_now = start;
        let eng = {
            let snap = Snap { today: empty_today(), counting: false, current: None };
            let ctx = Ctx { now: ctx_now, zone: &zone, usage: &snap };
            Engines::new(&Engines::default_rules(), None, vec![], Box::new(SequentialIds::default()), &ctx)
        };
        RulesRig {
            fake,
            core: Core::new(),
            sink: RecordingSink::default(),
            eng,
            zone,
            steps,
            steps_done: 0,
            calls,
            calls_done: 0,
            core_wake: None,
            eng_wake: None,
            anchor: (0, 0),
            idle_pending: None,
            now_mono: 0,
            obs: Vec::new(),
            wakes: 0,
            log_notes: false,
            alert_kinds: HashMap::new(),
            minimize_cmds: Vec::new(),
            open: HashMap::new(),
            categories: Vec::new(),
        }
    }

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

    fn history_to(&mut self, mono: u64) {
        let upto = mono.saturating_sub(1);
        self.fake.advance_to(upto);
        while self.fake.poll_event().is_some() {}
        self.book_steps(upto);
        self.now_mono = mono;
        while self.calls_done < self.calls.len() && self.calls[self.calls_done].mono_ms < mono {
            self.calls_done += 1;
        }
    }

    /// The moment at a monotonic time: the wall clock follows the last known pair, the offset is the PC's own.
    pub fn moment_at(&mut self, mono: u64) -> Moment {
        let utc_ms = self.anchor.1 + (mono as i64 - self.anchor.0 as i64);
        let offset_min = self.fake.local_offset(utc_ms).expect("the fake gives the offset");
        Moment { mono_ms: mono, utc_ms, offset_min }
    }

    fn snapshot(&self, m: Moment) -> Snap {
        let day = local_day(m.utc_ms, m.offset_min);
        let live: Vec<LiveRow> = self.core.open_rows().iter().map(Into::into).collect();
        let persisted: Vec<PersistedApp> = self
            .sink
            .app_ms
            .iter()
            .filter(|((d, _), _)| *d == day)
            .map(|((_, k), ms)| {
                let info = self
                    .sink
                    .rows
                    .iter()
                    .filter_map(|r| r.app.as_ref())
                    .find(|a| a.key.as_str() == k)
                    .cloned()
                    .expect("an app with time has a row");
                PersistedApp { app: info, ms: *ms }
            })
            .collect();
        let today = today_so_far(day, m.offset_min, m.mono_ms, self.sink.screen_of(day), &persisted, &live);
        let current = self
            .core
            .open_rows()
            .into_iter()
            .find(|r| r.table == RowTable::AppUse)
            .and_then(|r| r.app)
            .map(|a| (a.key, a.name));
        Snap { today, counting: self.core.state() == pulse_core::counting::TrackingState::Active, current }
    }

    /// Run one call of the engines with a context at `m`.
    fn with_engines<T>(&mut self, m: Moment, f: impl FnOnce(&mut Engines, &Ctx) -> T) -> T {
        let snap = self.snapshot(m);
        let ctx = Ctx { now: m, zone: &self.zone, usage: &snap };
        f(&mut self.eng, &ctx)
    }

    fn lt(&self, utc: i64, off: i32) -> String {
        format_local(utc, off)
    }

    /// Write what the engines said as observations, and keep the timer.
    fn record(&mut self, out: EngineOut, m: Moment) {
        let off = m.offset_min;
        for r in &out.rows {
            self.record_row(r, off);
        }
        for s in &out.saves {
            let text = match s {
                pulse_core::rules::Save::GoalLastReminder(Some(t)) => format!("save goal_last_reminder {}", self.lt(*t, off)),
                pulse_core::rules::Save::GoalLastReminder(None) => "save goal_last_reminder none".to_string(),
                pulse_core::rules::Save::LimitMoreTime(t) => format!("save limit_more_time {}", t.replace('\n', ";")),
            };
            self.obs.push(Obs { what: "save", kind: String::new(), utc_ms: m.utc_ms, text });
        }
        for h in &out.helper {
            if let HelperCmd::MinimizeApp(c) = h {
                self.minimize_cmds.push((c.command_id, c.app.clone()));
                self.obs.push(Obs {
                    what: "minimize",
                    kind: String::new(),
                    utc_ms: m.utc_ms,
                    text: format!("minimize {} {}", self.lt(m.utc_ms, off), c.app.as_str()),
                });
            }
        }
        for e in &out.alert_events {
            match e {
                AlertEvent::Raised(a) => {
                    let toast = out.helper.iter().any(|h| matches!(h, HelperCmd::ShowAlert { alert, .. } if alert.id == a.id));
                    let mut text = format!(
                        "alert {} {} {} {} {}",
                        self.lt(a.raised_at.utc_ms, a.raised_at.offset_min),
                        a.kind.wire_name(),
                        a.body_key,
                        a.click.wire_name(),
                        if toast { "toast" } else { "silent" }
                    );
                    for (k, v) in &a.args {
                        text.push_str(&format!(" {k}={}", v.replace(' ', "_")));
                    }
                    self.alert_kinds.insert(a.id.clone(), kind_name(a.kind));
                    self.obs.push(Obs { what: "alert", kind: kind_name(a.kind), utc_ms: a.raised_at.utc_ms, text });
                }
                AlertEvent::Cleared { id, reason, at } => {
                    let kind = self.alert_kinds.get(id).cloned().unwrap_or_else(|| "?".to_string());
                    let text = format!("clear {} {} {}", self.lt(at.utc_ms, at.offset_min), kind, reason.wire_name());
                    self.obs.push(Obs { what: "clear", kind, utc_ms: at.utc_ms, text });
                }
            }
        }
        for s in &out.sounds {
            let SoundCue::FocusCompleted = s;
            self.obs.push(Obs {
                what: "cue",
                kind: String::new(),
                utc_ms: m.utc_ms,
                text: format!("cue {} focus_completed", self.lt(m.utc_ms, off)),
            });
        }
        self.eng_wake = out.next_wake_mono_ms;
    }

    fn record_row(&mut self, r: &RowCall, off: i32) {
        match r {
            RowCall::Open { row, start_ms, off_min, detail, .. } => {
                self.open.insert(
                    *row,
                    OpenRule { start_ms: *start_ms, off_min: *off_min, last_seen_ms: *start_ms, detail: detail.clone(), sound: None, focus: None },
                );
            }
            RowCall::Note { row, end_ms, sound, focus } => {
                let o = self.open.get_mut(row).expect("a note for a row that is not open");
                o.last_seen_ms = *end_ms;
                if sound.is_some() {
                    o.sound = *sound;
                }
                if focus.is_some() {
                    o.focus = *focus;
                }
                if self.log_notes {
                    if let Some(f) = focus {
                        self.obs.push(Obs {
                            what: "focus_note",
                            kind: String::new(),
                            utc_ms: *end_ms,
                            text: format!(
                                "focus_note {} warnings={} overrides={}",
                                format_local(*end_ms, o.off_min),
                                f.warnings,
                                f.overrides
                            ),
                        });
                    }
                }
            }
            RowCall::Close { row, end_ms, flags, sound, focus } => {
                let o = self.open.remove(row).expect("a close for a row that is not open");
                let start = format_local(o.start_ms, o.off_min);
                let end = format_local(*end_ms, o.off_min);
                let crash = if *flags & pulse_core::counting::flags::CRASH != 0 { " crash" } else { "" };
                let _ = off;
                match (&o.detail, sound, focus) {
                    (RowDetail::Sound { .. }, Some(s), _) => self.obs.push(Obs {
                        what: "sound_row",
                        kind: String::new(),
                        utc_ms: *end_ms,
                        text: format!(
                            "sound_row {start} {end} listen_ms={} harm_ms={} avg={:.3} max_spl={:.1} harmful={}{crash}",
                            s.listen_ms, s.harm_ms, s.avg_vol, s.max_spl, s.was_harmful as u8
                        ),
                    }),
                    (RowDetail::Focus { planned_min, level }, _, Some(f)) => self.obs.push(Obs {
                        what: "focus_row",
                        kind: String::new(),
                        utc_ms: *end_ms,
                        text: format!(
                            "focus_row {start} {end} planned={planned_min} level={level} completed={} warnings={} overrides={}{crash}",
                            f.completed as u8, f.warnings, f.overrides
                        ),
                    }),
                    other => panic!("a row closed with the wrong numbers: {other:?}"),
                }
            }
        }
    }

    // ---- start, run, stop -----------------------------------------------------------------------------------

    pub fn start(&mut self, m: Moment) {
        self.history_to(m.mono_ms);
        self.anchor = (m.mono_ms, m.utc_ms);
        self.begin(m);
    }

    fn begin(&mut self, m: Moment) {
        self.fake.start().expect("the fake starts");
        let thresholds: Vec<u32> = self.core.idle_thresholds().to_vec();
        assert_eq!(thresholds, self.eng.idle_thresholds().to_vec(), "the counting core and the rules need the same idle thresholds");
        self.fake.register_idle_thresholds(&thresholds).expect("register idle thresholds");
        let mut early: Vec<SysEvent> = Vec::new();
        while let Some(ev) = self.fake.poll_event() {
            let _ = self.core.step(Input::Event { event: &ev, offset_min: ev.at.wall.offset_min });
            early.push(ev);
        }
        let out = self.core.step(Input::Start(m));
        self.handle_core(out);
        // The engines start; the idle notices that came before the start tell them that the user is idle.
        let out = self.with_engines(m, |e, c| e.start(c));
        self.record(out, m);
        for ev in early {
            let em = Moment { mono_ms: ev.at.mono_ms.max(m.mono_ms), utc_ms: ev.at.wall.utc_ms, offset_min: ev.at.wall.offset_min };
            let out = self.with_engines(em, |e, c| e.on_event(c, &ev));
            self.record(out, em);
        }
    }

    fn handle_core(&mut self, out: pulse_core::counting::Output) {
        out.apply(&mut self.sink);
        self.core_wake = out.next_wake_mono_ms;
        if out.query_front {
            let answer = self.fake.front_app_now().expect("the fake answers the front app query");
            self.anchor = (answer.at.mono_ms, answer.at.wall.utc_ms);
            let out2 = self.core.step(Input::FrontAnswer { answer: &answer, offset_min: answer.at.wall.offset_min });
            let am = Moment { mono_ms: answer.at.mono_ms, utc_ms: answer.at.wall.utc_ms, offset_min: answer.at.wall.offset_min };
            self.handle_core(out2);
            let eout = self.with_engines(am, |e, c| e.on_front_answer(c, &answer));
            self.record(eout, am);
        }
    }

    fn feed(&mut self, ev: SysEvent) {
        if ev.at.mono_ms >= self.anchor.0 {
            self.anchor = (ev.at.mono_ms, ev.at.wall.utc_ms);
        }
        let out = self.core.step(Input::Event { event: &ev, offset_min: ev.at.wall.offset_min });
        self.handle_core(out);
        let m = Moment { mono_ms: ev.at.mono_ms, utc_ms: ev.at.wall.utc_ms, offset_min: ev.at.wall.offset_min };
        let eout = self.with_engines(m, |e, c| e.on_event(c, &ev));
        self.record(eout, m);
    }

    /// Run to the monotonic time `t_end`.
    pub fn run_until(&mut self, t_end: u64) {
        loop {
            let mut t: Option<u64> = None;
            let mut want = |c: Option<u64>| {
                if let Some(c) = c.filter(|c| *c <= t_end) {
                    t = Some(t.map_or(c, |x| x.min(c)));
                }
            };
            want(self.steps.get(self.steps_done).map(|s| s.0));
            want(self.calls.get(self.calls_done).map(|c| c.mono_ms));
            want(self.core_wake);
            want(self.eng_wake);
            want(self.idle_pending);
            let Some(t) = t else { break };
            let t = t.max(self.now_mono);
            self.fake.advance_to(t);
            self.now_mono = t;
            self.book_steps(t);
            while let Some(ev) = self.fake.poll_event() {
                self.feed(ev);
            }
            while self.calls_done < self.calls.len() && self.calls[self.calls_done].mono_ms <= t {
                let c = self.calls[self.calls_done].clone();
                self.calls_done += 1;
                self.door_call(&c, t);
            }
            if self.core_wake.is_some_and(|w| w <= t) {
                let m = self.moment_at(t);
                let out = self.core.step(Input::Wake(m));
                self.handle_core(out);
            }
            if self.eng_wake.is_some_and(|w| w <= t) {
                let m = self.moment_at(t);
                self.wakes += 1;
                let out = self.with_engines(m, |e, c| e.on_wake(c));
                self.record(out, m);
            }
        }
        self.fake.advance_to(t_end);
        self.now_mono = self.now_mono.max(t_end);
    }

    fn door_call(&mut self, c: &Call, t: u64) {
        let m = self.moment_at(t);
        let out = match c.verb.as_str() {
            "goal.set" => {
                let p = GoalSetParams { minutes: c.num("minutes").unwrap_or(0), notify: c.flag("notify"), remind_every_minutes: c.num("every") };
                self.with_engines(m, |e, ctx| e.goal_set(ctx, &p).1)
            }
            "limit.put" => {
                let app = c.app();
                let p = LimitPutParams {
                    app: app.clone(),
                    daily_minutes: c.num("minutes").unwrap_or(0),
                    name: c.text("name").map(|n| n.replace('_', " ")),
                    enabled: c.flag("enabled"),
                    schedule: c.text("schedule").map(|s| {
                        let (a, b) = s.split_once('-').expect("schedule is start-end in minutes");
                        TimeWindow { start_minute: a.parse().unwrap(), end_minute: b.parse().unwrap() }
                    }),
                    enforcement: c.text("enforce").map(parse_enforcement),
                    remind_every_minutes: c.num("remind"),
                };
                let name = app.as_str().to_string();
                self.with_engines(m, |e, ctx| e.limit_put(ctx, &p, &name).expect("a good limit").1)
            }
            "limit.delete" => {
                let app = c.app();
                self.with_engines(m, |e, ctx| e.limit_delete(ctx, &app).1)
            }
            "break.set" => {
                let p = BreakSetParams { enabled: c.flag("enabled"), interval_minutes: c.num("interval"), sound: c.flag("sound") };
                self.with_engines(m, |e, ctx| e.break_set(ctx, &p).1)
            }
            "break.snooze" => self.with_engines(m, |e, ctx| e.break_snooze(ctx).expect("a break waits").1),
            "break.dismiss" => self.with_engines(m, |e, ctx| e.break_dismiss(ctx).expect("a break waits")),
            "winddown.set" => {
                let p = WindDownSetParams {
                    enabled: c.flag("enabled"),
                    start_minute: c.num("start"),
                    end_minute: c.num("end"),
                    show_notification: c.flag("notice"),
                    show_visual_cue: c.flag("cue"),
                    visual_style: None,
                    visual_opacity: None,
                    lock: None,
                };
                self.with_engines(m, |e, ctx| e.winddown_set(ctx, &p).1)
            }
            "focus.start" => {
                let p = FocusStartParams { minutes: c.num("minutes"), enforcement: c.text("enforce").map(parse_enforcement) };
                self.with_engines(m, |e, ctx| e.focus_start(ctx, &p).1)
            }
            "focus.stop" => self.with_engines(m, |e, ctx| e.focus_stop(ctx).expect("a session runs").1),
            "focus.allow" => {
                let app = c.app();
                self.with_engines(m, |e, ctx| e.focus_allow_app(ctx, &app).expect("a session runs").1)
            }
            "focus.back" => {
                let app = c.app();
                self.with_engines(m, |e, ctx| e.focus_back_to_work(ctx, &app).expect("a session runs"))
            }
            "category.set" => {
                let app = c.app();
                let cat = match c.text("category").expect("category is missing") {
                    "work" => Category::Work,
                    "entertainment" => Category::Entertainment,
                    _ => Category::Uncategorized,
                };
                self.categories.push((app.clone(), cat));
                self.with_engines(m, |e, ctx| e.category_set(ctx, &app, cat))
            }
            "hearing.set" => {
                let p = HearingSetParams {
                    alerts_enabled: c.flag("alerts"),
                    threshold_db: c.text("threshold").map(|v| v.parse().unwrap()),
                    device_kind_override: c.text("kind").map(|k| match k {
                        "headphones" => DeviceKindOverride::Headphones,
                        "earphones" => DeviceKindOverride::Earphones,
                        "headsets" => DeviceKindOverride::Headsets,
                        "speakers" => DeviceKindOverride::Speakers,
                        _ => DeviceKindOverride::Auto,
                    }),
                };
                self.with_engines(m, |e, ctx| e.hearing_set(ctx, &p).1)
            }
            // The helper tells that it could not minimize the window of an app (the answer to the last minimize).
            "minimize.failed" => {
                let app = c.app();
                let id = self.minimize_cmds.iter().rev().find(|(_, a)| *a == app).map(|(i, _)| *i).expect("no minimize command for the app");
                let ev = SysEvent {
                    at: pulse_sys::EventTimes { wall: Stamp { utc_ms: m.utc_ms, offset_min: m.offset_min }, mono_ms: m.mono_ms },
                    kind: pulse_sys::SysEventKind::CommandResult { command_id: id, outcome: pulse_types::helper::CommandOutcome::Failed, detail: String::new() },
                };
                self.with_engines(m, |e, ctx| e.on_event(ctx, &ev))
            }
            other => panic!("unknown call `{other}`"),
        };
        self.record(out, m);
    }

    /// Stop the engines and the core at the monotonic time that the rig has run to.
    pub fn stop(&mut self) {
        let m = self.moment_at(self.now_mono);
        let out = self.with_engines(m, |e, c| e.stop(c));
        self.record(out, m);
        let out = self.core.step(Input::Stop(m));
        self.handle_core(out);
    }

    /// The service dies: nothing is written; the open rows stay as the store has them.
    pub fn crash(&mut self) {
        self.core = Core::new();
        self.core_wake = None;
        self.eng_wake = None;
    }

    /// A new service starts at `m`: the open counting rows and the open focus rows are closed at their last seen
    /// time (data-format 4.3), and the engines are made again from the saved rules.
    pub fn restart(&mut self, m: Moment, rules: &Rules) {
        self.history_to(m.mono_ms);
        self.anchor = (m.mono_ms, m.utc_ms);
        let stale = self.sink.stale_rows();
        let out = self.core.recover(&stale);
        out.apply(&mut self.sink);
        let orphans: Vec<OrphanFocus> = self
            .open
            .iter()
            .filter_map(|(row, o)| match o.detail {
                RowDetail::Focus { planned_min, .. } => Some(OrphanFocus {
                    row: *row,
                    start_ms: o.start_ms,
                    planned_min,
                    last_seen_ms: Some(o.last_seen_ms),
                    warnings: o.focus.map_or(0, |f| f.warnings),
                    overrides: o.focus.map_or(0, |f| f.overrides),
                }),
                _ => None,
            })
            .collect();
        for call in recover_orphans(&orphans) {
            self.record_row(&call, m.offset_min);
        }
        // Sound rows that the crash left open are closed by the store at their last seen time.
        let sound_rows: Vec<(RuleRow, OpenRule)> =
            self.open.iter().filter(|(_, o)| matches!(o.detail, RowDetail::Sound { .. })).map(|(r, o)| (*r, o.clone())).collect();
        for (row, o) in sound_rows {
            self.record_row(
                &RowCall::Close { row, end_ms: o.last_seen_ms, flags: pulse_core::counting::flags::CRASH, sound: o.sound, focus: None },
                m.offset_min,
            );
        }
        let snap = Snap { today: empty_today(), counting: false, current: None };
        let ctx = Ctx { now: m, zone: &self.zone, usage: &snap };
        self.eng = Engines::new(rules, None, self.categories.clone(), Box::new(SequentialIds(1000)), &ctx);
        self.begin(m);
    }

    /// The rules as the door shows them now (what the store would hold at a crash).
    pub fn rules_now(&mut self) -> Rules {
        let m = self.moment_at(self.now_mono);
        let snap = self.snapshot(m);
        let ctx = Ctx { now: m, zone: &self.zone, usage: &snap };
        self.eng.rules_get(&ctx)
    }
}

fn parse_enforcement(s: &str) -> Enforcement {
    match s {
        "warn" => Enforcement::Warn,
        "block" => Enforcement::Block,
        "hide" => Enforcement::Hide,
        other => panic!("unknown enforcement `{other}`"),
    }
}

fn empty_today() -> TodayView {
    today_so_far(0, 0, 0, 0, &[], &[])
}
