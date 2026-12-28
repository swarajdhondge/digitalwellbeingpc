//! Checks of the engines that the old tests cannot show because the old code had no such outputs: the wakes that the
//! engines ask for ("wrong way": no polling), the alert events in the shape of the door, the facade,
//! and some rules that the plan names (daylight saving, the passive sound rule).

mod common;
mod rules_common;

mod rules {
    use crate::common::*;
    use crate::rules_common::*;
    use pulse_core::counting::Moment;
    use pulse_core::rules::alerts::{AlertBook, AlertEvent, IdSource};
    use pulse_core::rules::engine::{Engines, HelperCmd};
    use pulse_core::rules::winddown::WindDown;
    use pulse_core::rules::zone::StepZone;
    use pulse_core::rules::{AlertDraft, AlertOp, Ctx, RowCall};
    use pulse_sys::{EventTimes, FrontApp, SoundSample, SysEvent, SysEventKind};
    use pulse_types::change::*;
    use pulse_types::events::AlertRaised;
    use pulse_types::model::*;
    use std::collections::BTreeMap;

    struct FixedId(&'static str);
    impl IdSource for FixedId {
        fn next_alert_id(&mut self) -> String {
            self.0.to_string()
        }
    }

    fn engines(fx: &Fx, at: i64) -> Engines {
        Engines::new(&Engines::default_rules(), None, vec![], Box::new(pulse_core::rules::alerts::SequentialIds::default()), &fx.ctx(at))
    }

    fn event(ms: i64, kind: SysEventKind) -> SysEvent {
        SysEvent { at: EventTimes { wall: Stamp { utc_ms: utc(ms), offset_min: OFF }, mono_ms: mono(ms) }, kind }
    }

    /// A quiet hour with every rule at its default: no engine asks for a wake, at any step ("wrong way").
    #[test]
    fn a_quiet_hour_with_default_rules_asks_for_no_wake() {
        let mut fx = Fx::new();
        let t0 = hms(10, 0, 0);
        let mut e = engines(&fx, t0);
        assert_eq!(e.start(&fx.ctx(t0)).next_wake_mono_ms, None);
        let front = FrontApp::App { app: key("code"), name: "Visual Studio Code".into(), fullscreen: false, path: None };
        fx.usage.current = Some((key("code"), "Visual Studio Code".into()));
        let mut steps = 0;
        // 720 steps of 5 s: the safety check of the counting core, plus events of every kind.
        for i in 1..=720i64 {
            let t = t0 + i * 5_000;
            fx.usage.screen_ms = i * 5_000;
            let out = match i % 4 {
                0 => e.on_event(&fx.ctx(t), &event(t, SysEventKind::FrontAppChanged(front.clone()))),
                1 => e.on_wake(&fx.ctx(t)),
                2 => e.on_event(&fx.ctx(t), &event(t, SysEventKind::InputReturned)),
                _ => e.on_front_answer(&fx.ctx(t), &pulse_sys::Timed { at: EventTimes { wall: Stamp { utc_ms: utc(t), offset_min: OFF }, mono_ms: mono(t) }, value: front.clone() }),
            };
            assert_eq!(out.next_wake_mono_ms, None, "step {i}");
            assert!(out.alert_events.is_empty() && out.helper.is_empty() && out.rows.is_empty(), "step {i}");
            steps += 1;
        }
        assert_eq!(steps, 720);
    }

    /// Every rule is set, nothing is due inside the hour: the wakes that the engines ask for are due moments, and
    /// none is inside the hour. The first due moment is the break at 11:00:00; the next ones are far later.
    #[test]
    fn a_quiet_hour_with_rules_set_asks_only_for_due_moments() {
        let mut fx = Fx::new();
        let t0 = hms(10, 0, 0);
        let mut e = engines(&fx, t0);
        fx.usage.current = Some((key("code"), "Visual Studio Code".into()));
        e.goal_set(&fx.ctx(t0), &GoalSetParams { minutes: 480, notify: None, remind_every_minutes: None });
        e.limit_put(
            &fx.ctx(t0),
            &LimitPutParams { app: key("code"), daily_minutes: 480, name: None, enabled: None, schedule: None, enforcement: None, remind_every_minutes: None },
            "Code",
        )
        .unwrap();
        e.break_set(&fx.ctx(t0), &BreakSetParams { enabled: Some(true), interval_minutes: Some(60), sound: None });
        e.winddown_set(&fx.ctx(t0), &WindDownSetParams { enabled: Some(true), start_minute: None, end_minute: None, show_notification: None, show_visual_cue: None, visual_style: None, visual_opacity: None, lock: None });
        let mut wakes = std::collections::BTreeSet::new();
        for i in 1..=719i64 {
            let t = t0 + i * 5_000;
            fx.usage.screen_ms = i * 5_000;
            let out = e.on_wake(&fx.ctx(t));
            assert!(out.alert_events.is_empty(), "nothing fires inside the hour (step {i})");
            if let Some(w) = out.next_wake_mono_ms {
                wakes.insert(w);
            }
        }
        // Only the break (11:00:00) is a candidate before the goal (8 h), the cap (8 h) and the wind-down (21:00).
        let first = *wakes.iter().next().expect("a wake is asked for");
        assert_eq!(first, mono(hms(11, 0, 0)));
        assert_eq!(wakes.len(), 1, "one due moment, not a rhythm: {wakes:?}");
    }

    /// The alert that the limit engine makes serializes into the `alert.raised` event of `spec/door.md` E.5, byte for
    /// byte as JSON values: the example is read from the spec file.
    #[test]
    fn the_alert_event_has_the_shape_of_the_door() {
        let spec = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../spec/door.md")).expect("the door spec");
        let after = spec.split("Example: alert.raised event").nth(1).expect("the example is in the spec");
        let json = after.split("```json").nth(1).and_then(|b| b.split("```").next()).expect("a json block");
        let expected: serde_json::Value = serde_json::from_str(json.trim()).expect("the example is JSON");

        let mut fx = Fx::new();
        let now = Moment { mono_ms: 9_150_230, utc_ms: 1_797_150_600_000, offset_min: 60 };
        fx.usage.current = Some((key("discord"), "Discord".into()));
        fx.usage.apps = vec![("discord".into(), 3_600_000)];
        let ctx = Ctx { now, zone: &fx.zone, usage: &fx.usage };
        let mut e = Engines::new(&Engines::default_rules(), None, vec![], Box::new(FixedId("9b27d4e86a105c3f")), &ctx);
        let (_, out) = e
            .limit_put(
                &ctx,
                &LimitPutParams { app: key("discord"), daily_minutes: 60, name: None, enabled: None, schedule: None, enforcement: None, remind_every_minutes: None },
                "Discord",
            )
            .unwrap();
        let alert = match &out.alert_events[0] {
            AlertEvent::Raised(a) => a.clone(),
            other => panic!("a raised alert was expected: {other:?}"),
        };
        let event = serde_json::json!({ "jsonrpc": "2.0", "method": "alert.raised", "params": AlertRaised { alert } });
        assert_eq!(event, expected);
        // It is also sent to the helper as a toast, with the same id.
        assert!(out.helper.iter().any(|h| matches!(h, HelperCmd::ShowAlert { alert, .. } if alert.id == "9b27d4e86a105c3f")));
    }

    /// `alert.cleared` has the shape of the door (reason and time), read from the spec too.
    #[test]
    fn the_cleared_event_has_the_shape_of_the_door() {
        let spec = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../spec/door.md")).unwrap();
        let after = spec.split("Example: alert.cleared event").nth(1).unwrap();
        let json = after.split("```json").nth(1).and_then(|b| b.split("```").next()).unwrap();
        let expected: serde_json::Value = serde_json::from_str(json.trim()).unwrap();
        let mut book = AlertBook::new();
        let t0 = Moment { mono_ms: 1, utc_ms: 1_797_150_540_000, offset_min: 60 };
        let draft = AlertDraft {
            kind: AlertKind::Limit,
            title_key: "Notify_AppLimitTitle",
            body_key: "Notify_AppLimitWarn",
            args: BTreeMap::new(),
            click: ClickTarget::Limits,
            toast: true,
            sound: true,
            buttons: Vec::new(),
        };
        book.apply(vec![AlertOp::Raise(draft)], t0, &mut FixedId("9b27d4e86a105c3f"));
        let t1 = Moment { mono_ms: 61_000, utc_ms: 1_797_150_660_000, offset_min: 60 };
        let out = book.clicked("9b27d4e86a105c3f", t1);
        let ev = match &out.events[0] {
            AlertEvent::Cleared { id, reason, at } => pulse_types::events::AlertCleared { id: id.clone(), reason: *reason, at: at.clone() },
            other => panic!("{other:?}"),
        };
        assert_eq!(serde_json::json!({ "jsonrpc": "2.0", "method": "alert.cleared", "params": ev }), expected);
    }

    /// The wind-down start follows a clock change: the window starts at 07:00 local on 2026-03-29 in Berlin, which is
    /// 05:00 UTC (+02:00 after the change at 01:00 UTC), not 06:00 UTC.
    #[test]
    fn the_wind_down_start_follows_a_daylight_saving_change() {
        let change = 1_774_746_000_000; // 2026-03-29T01:00:00Z
        let zone = StepZone { initial: 60, steps: vec![(change, 120)] };
        let usage = TestUsage::default();
        let now = Moment { mono_ms: 5_000, utc_ms: change - 3 * 3_600_000, offset_min: 60 }; // 23:00 local on the 28th
        let ctx = Ctx { now, zone: &zone, usage: &usage };
        let mut w = WindDown::new(WindDownRule { enabled: true, start_minute: 420, end_minute: 480, ..pulse_core::rules::winddown::default_rule() });
        let out = w.start(&ctx);
        assert_eq!(out.next_wake_mono_ms, Some(5_000 + 7 * 3_600_000)); // 05:00Z is 7 hours after 22:00Z
        assert!(out.alerts.is_empty());
    }

    /// The passive-use rule of screen time reads "a sound session exists" (`SoundExposureMgr.CurrentSession != null`):
    /// it is true from a sample with sound until the next silent sample.
    #[test]
    fn a_sound_session_exists_from_a_sample_with_sound_until_a_silent_one() {
        let fx = Fx::new();
        let mut e = engines(&fx, hms(10, 0, 0));
        e.start(&fx.ctx(hms(10, 0, 0)));
        assert!(!e.sound_session_exists());
        let sample = |playing: bool| SoundSample { level: 0.5, playing, device_name: "Speakers".into(), device_kind: DeviceKind::Speakers, playing_apps: vec![] };
        let t = hms(10, 0, 10);
        e.on_event(&fx.ctx(t), &event(t, SysEventKind::Sound(sample(true))));
        assert!(e.sound_session_exists());
        let t = hms(10, 0, 20);
        e.on_event(&fx.ctx(t), &event(t, SysEventKind::Sound(sample(false))));
        assert!(!e.sound_session_exists());
    }

    /// 2.x saves an empty row at every silent poll. This port writes none, unless asked.
    #[test]
    fn empty_sound_rows_are_not_written_unless_asked() {
        let fx = Fx::new();
        let sample = SoundSample { level: 0.5, playing: false, device_name: "Speakers".into(), device_kind: DeviceKind::Speakers, playing_apps: vec![] };
        let mut quiet = pulse_core::rules::sound::Sound::new(pulse_core::rules::sound::default_settings());
        quiet.start(&fx.ctx(hms(10, 0, 0)));
        assert!(quiet.on_sample(&fx.ctx(hms(10, 0, 10)), &sample).rows.is_empty());
        let mut old = pulse_core::rules::sound::Sound::new(pulse_core::rules::sound::default_settings());
        old.write_empty_rows = true;
        old.start(&fx.ctx(hms(10, 0, 0)));
        let rows = old.on_sample(&fx.ctx(hms(10, 0, 10)), &sample).rows;
        assert!(matches!(rows.as_slice(), [RowCall::Open { .. }, RowCall::Close { .. }]), "{rows:?}");
    }

    /// The click target of an alert follows the state now (`NotificationRouting`): a break that is not pending any
    /// more opens nothing.
    #[test]
    fn the_click_target_follows_the_break_state() {
        let fx = Fx::new();
        let t0 = hms(10, 0, 0);
        let mut e = engines(&fx, t0);
        e.break_set(&fx.ctx(t0), &BreakSetParams { enabled: Some(true), interval_minutes: Some(15), sound: None });
        assert_eq!(e.click_target(AlertKind::Break), ClickTarget::ShowOnly);
        e.on_wake(&fx.ctx(t0 + 15 * 60_000));
        assert_eq!(e.click_target(AlertKind::Break), ClickTarget::BreakOverlay);
        assert_eq!(e.click_target(AlertKind::Goal), ClickTarget::Today);
        assert_eq!(e.click_target(AlertKind::Hearing), ClickTarget::Sound);
    }

    /// Gate: every 2.x toast has the system sound. The flag of the break rule only adds a sound to the
    /// overlay, so the toast of the break alert has the sound with the flag off too.
    #[test]
    fn the_break_toast_has_the_sound_when_the_break_sound_flag_is_off() {
        let fx = Fx::new();
        let t0 = hms(10, 0, 0);
        let mut e = engines(&fx, t0);
        e.break_set(&fx.ctx(t0), &BreakSetParams { enabled: Some(true), interval_minutes: Some(15), sound: Some(false) });
        let out = e.on_wake(&fx.ctx(t0 + 15 * 60_000));
        let sounds: Vec<bool> = out
            .helper
            .iter()
            .filter_map(|h| match h {
                HelperCmd::ShowAlert { alert, sound, .. } if alert.kind == AlertKind::Break => Some(*sound),
                _ => None,
            })
            .collect();
        assert_eq!(sounds, vec![true]);
    }

    /// Gate: the used time comes from the monotonic clock, the stored due moment from the wall clock. If
    /// the wall clock is 2 s behind at the cap moment (a clock set back with no event, or a repair that credits
    /// seconds at once), the engine still acts at the wake: the cap is reached and no action was made for the app.
    #[test]
    fn a_daily_cap_is_not_missed_when_the_wall_clock_is_behind_the_monotonic_clock() {
        let mut fx = Fx::new();
        let t0 = hms(10, 0, 0);
        let mut e = engines(&fx, t0);
        fx.usage.current = Some((key("code"), "Visual Studio Code".into()));
        fx.usage.apps = vec![("code".into(), 9 * 60_000)];
        e.limit_put(
            &fx.ctx(t0),
            &LimitPutParams { app: key("code"), daily_minutes: 10, name: None, enabled: None, schedule: None, enforcement: Some(Enforcement::Warn), remind_every_minutes: None },
            "Code",
        )
        .unwrap();
        let out = e.on_wake(&fx.ctx(t0));
        let due = out.next_wake_mono_ms.expect("the cap moment is asked for");
        assert_eq!(due, mono(t0) + 60_000);
        // At the wake the monotonic clock is on time, the wall clock is 2 s behind.
        fx.usage.apps = vec![("code".into(), 10 * 60_000)];
        let behind = Ctx { now: Moment { mono_ms: due, utc_ms: utc(t0) + 58_000, offset_min: OFF }, zone: &fx.zone, usage: &fx.usage };
        let out = e.on_wake(&behind);
        assert!(
            out.alert_events.iter().any(|a| matches!(a, AlertEvent::Raised(al) if al.kind == AlertKind::Limit)),
            "the limit alert is raised at the cap moment"
        );
    }

    /// The door errors of the change calls.
    #[test]
    fn the_change_calls_refuse_what_the_door_refuses() {
        let fx = Fx::new();
        let mut e = engines(&fx, 0);
        assert_eq!(e.break_snooze(&fx.ctx(0)).unwrap_err().reason(), "no_break_pending");
        assert_eq!(e.break_dismiss(&fx.ctx(0)).unwrap_err().reason(), "no_break_pending");
        assert_eq!(e.focus_stop(&fx.ctx(0)).unwrap_err().reason(), "no_focus_session");
        assert_eq!(e.focus_allow_app(&fx.ctx(0), &key("x")).unwrap_err().reason(), "no_focus_session");
        assert_eq!(e.focus_back_to_work(&fx.ctx(0), &key("x")).unwrap_err().reason(), "no_focus_session");
    }
}
