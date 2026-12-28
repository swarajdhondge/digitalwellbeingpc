//! The helper bridge of the tests: it plays the helper program. It drives a `FakeSystemPart` and talks to the service
//! through the door with `sys.*` calls, and it obeys the `do.*` commands of the service by calling the fake. The
//! helper that an earlier step builds does the same for a real system.

use super::{Loc, Rig, Wire};
use pulse_service::clock::{Clock, TestClock};
use pulse_service::os::Identity;
use pulse_service::Running;
use pulse_sys::fake::FakeSystemPart;
use pulse_sys::{FrontApp, SessionKind, SysEvent, SysEventKind, SystemPart};
use pulse_sys::{Capability, CapabilityList, SysItem};
use pulse_types::helper::*;
use pulse_types::model::*;
use serde_json::{json, Value};
use std::sync::Arc;

pub struct Bridge {
    pub conn: Loc,
    pub fake: FakeSystemPart,
    clock: Arc<TestClock>,
    pub session_id: String,
    /// The answer to a `sound` poll. None: the bridge sends no sample.
    pub sound: Option<pulse_sys::SoundSample>,
    /// false: the helper does not answer `safety_check` polls (a hung helper).
    pub answer_safety: bool,
    /// false: the helper answers every command with `failed`.
    pub commands_work: bool,
    /// false: the helper never answers a command (a hung helper): the service waits 5 s and counts it as failed.
    pub answer_commands: bool,
    /// A screen action works (the Windows helper of stage 4). Off by default: the fake of stage 1 says `not_supported`.
    pub screen_works: bool,
    /// Every `do.*` command that came, in order.
    pub seen: Vec<Value>,
    pub safety_polls: u32,
    pub sound_polls: u32,
    /// The last `do.os_focus_watch` the service sent (`on`).
    pub os_focus_watch: Option<bool>,
    /// The last `do.site_watch` the service sent (`on`).
    pub site_watch: Option<bool>,
    pub idle_counter: Option<u32>,
    /// The mono time of the last input of the person: the safety check then answers the idle time from it.
    pub last_input_mono: Option<u64>,
    /// true: the safety check answers the idle time from the `input` lines of the script (the scripted hour of the test machines). false: from
    /// `last_input_mono`, else `idle_counter`, which is 1 s, so a safety check always says "the person is here".
    pub idle_from_script: bool,
    /// The steps of the script: the mono time, and whether the step is an input.
    steps: Vec<(u64, bool)>,
    /// The idle thresholds that the service registered.
    thresholds: Vec<u32>,
    /// The `helper.hello` request that was sent and the answer to it.
    pub hello_sent: Value,
    pub hello_reply: Value,
    /// What the safety check answers instead of the fake (a test that moves the front app by hand).
    pub front_override: Option<FrontApp>,
}

fn to_value<T: serde::Serialize>(v: &T) -> Value {
    serde_json::to_value(v).expect("serialize")
}

impl Bridge {
    /// Connect as a helper: `hello`, `helper.hello` with a start token, `sys.capabilities`. The fake starts with the
    /// script text (steps for the fake; may be empty).
    pub fn connect(rig: &Rig, script: &str, session_id: &str, caps: CapabilityList) -> Bridge {
        Bridge::connect_as(rig, rig.me(), "en-GB", script, session_id, caps)
    }

    /// `connect` as a given user of the PC (system mode: each user has a helper of their own), with the language tag that the helper
    /// tells in `helper.hello`.
    pub fn connect_as(rig: &Rig, who: Identity, language: &str, script: &str, session_id: &str, caps: CapabilityList) -> Bridge {
        let svc = rig.svc();
        let mut conn = Loc::new(svc.attach_local(who.clone()));
        let r = conn.hello(svc, "helper");
        assert!(r.get("result").is_some(), "hello of the helper: {r}");
        let token = svc.issue_start_token_for(&who.sys_id, session_id).expect("a start token");
        let sent = json!({ "jsonrpc": "2.0", "id": 100, "method": "helper.hello",
            "params": { "proof": "start_token", "start_token": token, "session_id": session_id, "helper_version": "3.0.0", "language": language } });
        let r = conn.raw(svc, &sent.to_string());
        assert!(r.get("result").is_some(), "helper.hello: {r}");
        let parsed = pulse_sys::fake::script::Script::parse(script).expect("the script of the fake");
        let steps = parsed
            .steps
            .iter()
            .map(|s| (s.mono_ms, matches!(s.action, pulse_sys::fake::script::Action::Input)))
            .collect();
        let mut fake = FakeSystemPart::new(parsed);
        fake.set_capabilities(caps.clone());
        // The first event of the fake is the list of the capabilities: a real helper sends it at start.
        let mut b = Bridge {
            conn,
            fake,
            clock: rig.clock.clone(),
            session_id: session_id.to_string(),
            sound: None,
            answer_safety: true,
            commands_work: true,
            answer_commands: true,
            screen_works: false,
            seen: Vec::new(),
            safety_polls: 0,
            sound_polls: 0,
            os_focus_watch: None,
            site_watch: None,
            idle_counter: Some(1),
            last_input_mono: None,
            idle_from_script: false,
            steps,
            thresholds: Vec::new(),
            hello_sent: sent,
            hello_reply: r,
            front_override: None,
        };
        b.fake.advance_to(0);
        let _ = b.fake.start();
        b
    }

    pub fn all_yes() -> CapabilityList {
        CapabilityList::all_yes()
    }

    /// A list as the Windows helper will give it for the tests of the door: close, lock and grey are `no`.
    pub fn stage1_caps() -> CapabilityList {
        let mut l = CapabilityList::all_yes();
        l.set(SysItem::CloseApp, Capability::No);
        l.set(SysItem::LockScreen, Capability::No);
        l.set(SysItem::GreyScreen, Capability::No);
        l
    }

    pub fn send_caps(&mut self, svc: &Running, list: &CapabilityList) {
        let items = list.to_door();
        let r = self.conn.call(svc, "sys.capabilities", json!({ "items": to_value(&items), "mono_ms": self.clock.mono_ms() }));
        assert!(r.get("result").is_some(), "sys.capabilities: {r}");
    }

    fn stamp(&self) -> Stamp {
        Stamp { utc_ms: self.clock.utc_ms(), offset_min: super::OFF }
    }

    fn call(&mut self, svc: &Running, method: &str, params: Value) {
        let r = self.conn.call(svc, method, params);
        assert!(r.get("result").is_some(), "{method} failed: {r}");
    }

    /// One event of the fake as a call of the door.
    fn send_event(&mut self, svc: &Running, ev: SysEvent) {
        let at = ev.at.wall.clone();
        let mono_ms = ev.at.mono_ms;
        match ev.kind {
            SysEventKind::FrontAppChanged(f) => {
                let front = front_report(&f);
                let p = SysFrontAppParams { at, mono_ms, front_app: front };
                self.call(svc, "sys.front_app", to_value(&p));
            }
            SysEventKind::IdleThresholdPassed { seconds } => {
                let p = SysIdleNoticeParams { threshold_s: seconds, state: IdleState::Idle, at, mono_ms };
                self.call(svc, "sys.idle_notice", to_value(&p));
            }
            SysEventKind::InputReturned => {
                let p = SysIdleNoticeParams { threshold_s: 0, state: IdleState::Active, at, mono_ms };
                self.call(svc, "sys.idle_notice", to_value(&p));
            }
            SysEventKind::Session(k) => {
                let (event, delta) = match k {
                    SessionKind::Locked => (SessionEvent::Lock, None),
                    SessionKind::Unlocked => (SessionEvent::Unlock, None),
                    SessionKind::GoingToSleep => (SessionEvent::Sleep, None),
                    SessionKind::WokeUp => (SessionEvent::Wake, None),
                    SessionKind::SigningOut => (SessionEvent::SignOut, None),
                    SessionKind::ClockChanged { delta_ms } => (SessionEvent::ClockChange, delta_ms),
                    SessionKind::TimeZoneChanged => (SessionEvent::ZoneChange, None),
                    SessionKind::RemoteConnected => (SessionEvent::RemoteConnect, None),
                    SessionKind::RemoteDisconnected => (SessionEvent::RemoteDisconnect, None),
                };
                let p = SysSessionParams { event, at, mono_ms, clock_delta_ms: delta };
                self.call(svc, "sys.session", to_value(&p));
            }
            SysEventKind::Sound(s) => {
                let p = SysSoundParams {
                    level: s.level,
                    playing: s.playing,
                    device_name: s.device_name,
                    device_kind: s.device_kind,
                    playing_apps: s.playing_apps,
                    at,
                    mono_ms,
                };
                self.call(svc, "sys.sound", to_value(&p));
            }
            SysEventKind::AlertClicked { alert_id, kind, click, button } => {
                let p = SysAlertClickedParams { alert_id, kind, click, at, mono_ms, button };
                self.call(svc, "sys.alert_clicked", to_value(&p));
            }
            SysEventKind::TrayAction { action, confirm_id } => {
                let p = SysTrayActionParams { action, mono_ms, confirm_id };
                self.call(svc, "sys.tray_action", to_value(&p));
            }
            SysEventKind::TrayOpen | SysEventKind::TrayOpenAt(_) => {}
            SysEventKind::CommandResult { command_id, outcome, detail } => {
                if !self.answer_commands {
                    return;
                }
                let outcome = if self.commands_work { outcome } else { CommandOutcome::Failed };
                let p = SysCommandResultParams {
                    command_id,
                    outcome,
                    mono_ms,
                    detail: (!detail.is_empty()).then_some(detail),
                };
                self.call(svc, "sys.command_result", to_value(&p));
            }
            SysEventKind::Error { item, text } => {
                let p = SysErrorParams { item: item.door_item(), text, at, mono_ms };
                self.call(svc, "sys.error", to_value(&p));
            }
            SysEventKind::OsFocus { active } => {
                let p = SysOsFocusParams { active, at, mono_ms };
                self.call(svc, "sys.os_focus", to_value(&p));
            }
            SysEventKind::Site { browser, host } => {
                let p = SysSiteParams { browser, at, mono_ms, host };
                self.call(svc, "sys.site", to_value(&p));
            }
            SysEventKind::CapabilitiesChanged(list) => self.send_caps(svc, &list),
        }
    }

    fn drain_fake(&mut self, svc: &Running) {
        while let Some(ev) = self.fake.poll_event() {
            self.send_event(svc, ev);
        }
    }

    /// Move the fake to the clock of the test, send its events, and obey the commands of the service until it is quiet.
    pub fn pump(&mut self, svc: &Running) {
        for _ in 0..200 {
            self.fake.advance_to(self.clock.mono_ms());
            self.drain_fake(svc);
            let notes = self.conn.notes();
            if notes.is_empty() {
                svc.sync();
                let more = self.conn.notes();
                if more.is_empty() {
                    break;
                }
                self.handle_all(svc, more);
                continue;
            }
            self.handle_all(svc, notes);
        }
    }

    fn handle_all(&mut self, svc: &Running, notes: Vec<Value>) {
        for n in notes {
            self.handle(svc, n);
        }
        self.drain_fake(svc);
    }

    fn handle(&mut self, svc: &Running, note: Value) {
        let method = note["method"].as_str().unwrap_or("").to_string();
        if !method.starts_with("do.") {
            return;
        }
        self.seen.push(note.clone());
        let p = note["params"].clone();
        let id = p["command_id"].as_u64().unwrap_or(0);
        let mono = self.clock.mono_ms();
        let done = |b: &mut Bridge, outcome: &str| {
            b.call(svc, "sys.command_result", json!({ "command_id": id, "outcome": outcome, "mono_ms": mono }));
        };
        match method.as_str() {
            "do.watch_idle" => {
                let t: DoWatchIdle = serde_json::from_value(p).expect("do.watch_idle");
                self.thresholds = t.thresholds_s.clone();
                let ok = self.fake.register_idle_thresholds(&t.thresholds_s).is_ok();
                if self.answer_commands {
                    done(self, if ok && self.commands_work { "done" } else { "failed" });
                }
            }
            "do.poll" => {
                let t: DoPoll = serde_json::from_value(p).expect("do.poll");
                for w in t.what {
                    match w {
                        PollKind::SafetyCheck => {
                            self.safety_polls += 1;
                            if !self.answer_safety {
                                continue;
                            }
                            let ans = self.fake.front_app_now().expect("the fake answers");
                            let last_input = if self.idle_from_script {
                                self.steps.iter().filter(|(t, input)| *input && *t <= mono).map(|(t, _)| *t).max()
                            } else {
                                self.last_input_mono
                            };
                            let params = SysSafetyCheckParams {
                                at: ans.at.wall.clone(),
                                mono_ms: ans.at.mono_ms,
                                idle_seconds: last_input.map(|t| (mono.saturating_sub(t) / 1000) as u32).or(self.idle_counter),
                                front_app: front_report(self.front_override.as_ref().unwrap_or(&ans.value)),
                            };
                            self.call(svc, "sys.safety_check", to_value(&params));
                        }
                        PollKind::Sound => {
                            self.sound_polls += 1;
                            if let Some(s) = self.sound.clone() {
                                let params = SysSoundParams {
                                    level: s.level,
                                    playing: s.playing,
                                    device_name: s.device_name,
                                    device_kind: s.device_kind,
                                    playing_apps: s.playing_apps,
                                    at: self.stamp(),
                                    mono_ms: mono,
                                };
                                self.call(svc, "sys.sound", to_value(&params));
                            }
                        }
                        _ => {}
                    }
                }
            }
            "do.show_alert" => {
                let c: DoShowAlert = serde_json::from_value(p).expect("do.show_alert");
                let _ = self.fake.show_alert(c);
            }
            "do.clear_alert" => {
                let c: DoClearAlert = serde_json::from_value(p).expect("do.clear_alert");
                let _ = self.fake.clear_alert(c);
            }
            "do.play_sound" => {
                let c: pulse_types::helper::DoPlaySound = serde_json::from_value(p).expect("do.play_sound");
                let _ = self.fake.play_sound(c);
            }
            "do.minimize_app" => {
                let c: DoMinimizeApp = serde_json::from_value(p).expect("do.minimize_app");
                let _ = self.fake.minimize_app(c);
            }
            "do.tray_state" => {
                let c: DoTrayState = serde_json::from_value(p).expect("do.tray_state");
                let _ = self.fake.set_tray(c);
            }
            "do.os_focus_watch" => {
                self.os_focus_watch = Some(p["on"].as_bool().unwrap_or(false));
                if self.answer_commands {
                    done(self, if self.commands_work { "done" } else { "failed" });
                }
            }
            "do.site_watch" => {
                self.site_watch = Some(p["on"].as_bool().unwrap_or(false));
                if self.answer_commands {
                    done(self, if self.commands_work { "done" } else { "failed" });
                }
            }
            "do.screen_action" if self.screen_works => done(self, "done"),
            "do.close_app" | "do.screen_action" => done(self, "not_supported"),
            other => panic!("the service sent a command that the bridge does not know: {other}"),
        }
    }

    /// How many commands of one name came.
    pub fn count(&self, method: &str) -> usize {
        self.seen.iter().filter(|n| n["method"] == method).count()
    }

    /// The commands of one name.
    pub fn commands(&self, method: &str) -> Vec<&Value> {
        self.seen.iter().filter(|n| n["method"] == method).collect()
    }
}

pub fn front_report(f: &FrontApp) -> Option<FrontAppReport> {
    match f {
        FrontApp::Nothing => None,
        FrontApp::App { app, name, fullscreen, path } => {
            Some(FrontAppReport { app: app.clone(), name: name.clone(), path: path.clone(), fullscreen: *fullscreen })
        }
    }
}

impl Rig {
    /// Run the clock to `utc`, stopping at every moment that the one timer of the service asks for, and at every step
    /// of the script of the bridge. At each stop: the clock moves, the service runs what is due, the fake sends its
    /// events, the helper obeys the commands. This is the loop that a real clock and a real helper make.
    pub fn run_to(&self, bridge: &mut Bridge, utc: i64) {
        self.run_to_with(bridge, utc, &mut || {});
    }

    /// `run_to`, and after each stop `on_step` runs (a test that listens drains its connection there, so that its queue of
    /// 256 events does not fill up).
    pub fn run_to_with(&self, bridge: &mut Bridge, utc: i64, on_step: &mut dyn FnMut()) {
        let svc = self.svc();
        for _ in 0..100_000 {
            let now = self.mono();
            let target = super::mono_of(utc);
            if now >= target {
                break;
            }
            let timer = svc.info().and_then(|i| i.wake.timer);
            let step = match timer {
                Some(t) if t > now && t < target => t,
                _ => target,
            };
            // Script steps of the fake come at their own times: stop there too.
            let step = bridge.next_script_time(now).filter(|t| *t < step).unwrap_or(step);
            self.clock.set(step, utc_of_mono(step));
            svc.sync();
            bridge.pump(svc);
            on_step();
        }
        // The last moment: run what is due once more.
        self.clock.set(super::mono_of(utc), utc);
        svc.sync();
        bridge.pump(svc);
        on_step();
    }
}

pub fn utc_of_mono(mono: u64) -> i64 {
    super::T0_UTC + (mono as i64 - super::M0 as i64)
}

impl Bridge {
    /// The time of the next script step of the fake that is after `now` (the fake's own list of steps).
    fn next_script_time(&self, now: u64) -> Option<u64> {
        let step = self.steps.iter().map(|(t, _)| *t).find(|t| *t > now);
        let last_input = self.steps.iter().filter(|(t, input)| *input && *t <= now).map(|(t, _)| *t).max();
        let idle = last_input.and_then(|l| self.thresholds.iter().map(|n| l + u64::from(*n) * 1000).filter(|t| *t > now).min());
        [step, idle].into_iter().flatten().min()
    }
}
