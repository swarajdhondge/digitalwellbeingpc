//!: the five simple controls. The view, the change call that each control makes and "5 more minutes". Limits are
//! on apps only: a key of a category or a site is refused. The stage 1 tables (`rules_tables`, `rules_ported`) run unchanged and prove that a limit on an app,
//! with or without a schedule, fires as before (D3).

mod common;
mod rules_common;

mod controls {
    use crate::common::*;
    use crate::rules_common::*;
    use pulse_core::controls::{plan_set, view, ControlError, Step};
    use pulse_core::rules::alerts::{AlertEvent, SequentialIds};
    use pulse_core::rules::engine::{EngineOut, Engines, HelperCmd};
    use pulse_core::rules::limits::refused_key_reason;
    use pulse_core::rules::RulesError;
    use pulse_types::change::*;
    use pulse_types::controls::*;
    use pulse_types::insights::InsightControl;
    use pulse_types::model::*;

    fn rules_with(limits: Vec<LimitRule>) -> Rules {
        let mut r = Engines::default_rules();
        r.limits = limits;
        r
    }

    fn limit(app: &str, minutes: u32, level: Enforcement) -> LimitRule {
        LimitRule {
            app: key(app),
            name: app.to_string(),
            enabled: true,
            daily_minutes: minutes,
            schedule: None,
            enforcement: level,
            remind_every_minutes: None,
            used_seconds_today: 0,
            updated: Stamp { utc_ms: 0, offset_min: 0 },
        }
    }

    fn set(control: InsightControl, enabled: Option<bool>, number: Option<u32>, target: Option<&str>) -> ControlsSetParams {
        ControlsSetParams { control, enabled, number, target: target.map(key) }
    }

    fn no_status(_: &AppKey) -> (bool, bool) {
        (false, false)
    }

    // ---- the view: one switch and one number for each control ----

    #[test]
    fn controls_view_sorts_the_limits_into_time_limits_and_blocks() {
        let mut rules = rules_with(vec![
            limit("discord", 60, Enforcement::Block),
            limit("chrome", 120, Enforcement::Warn),
            limit("firefox", 90, Enforcement::Warn),
            limit("steam", 30, Enforcement::Hide),
        ]);
        rules.break_reminder = BreakRule { enabled: true, interval_minutes: 30, sound: false };
        rules.winddown.enabled = true;
        rules.winddown.start_minute = 22 * 60;
        let v = view(&rules, true, &|k| (k.as_str() == "chrome", k.as_str() == "chrome"));
        let names = |l: &[LimitControl]| l.iter().map(|c| (c.target.as_str().to_string(), c.minutes, c.target_kind)).collect::<Vec<_>>();
        assert_eq!(
            names(&v.time_limits),
            [("chrome".to_string(), 120, LimitTarget::App), ("firefox".to_string(), 90, LimitTarget::App)]
        );
        assert_eq!(names(&v.blocks), [("discord".to_string(), 60, LimitTarget::App), ("steam".to_string(), 30, LimitTarget::App)]);
        assert!(v.time_limits.iter().all(|c| c.control == InsightControl::TimeLimit));
        assert!(v.blocks.iter().all(|c| c.control == InsightControl::Block));
        assert!(v.time_limits[0].reached && v.time_limits[0].more_time_available && !v.time_limits[1].reached);
        assert_eq!(v.bedtime, BedtimeControl { enabled: true, start_minute: 22 * 60, end_minute: 7 * 60, lock: true });
        assert_eq!(v.focus_session, FocusControl { enabled: true, minutes: 25 });
        assert_eq!(v.break_reminder, BreakControl { enabled: true, minutes: 30 });
    }

    #[test]
    fn controls_view_of_the_defaults_has_no_limit_and_everything_off() {
        let v = view(&Engines::default_rules(), false, &no_status);
        assert!(v.time_limits.is_empty() && v.blocks.is_empty());
        assert!(!v.bedtime.enabled && !v.focus_session.enabled && !v.break_reminder.enabled);
    }

    // ---- controls.set: the one change call of each control ----

    fn limit_step(s: Result<Step, ControlError>) -> LimitPutParams {
        match s {
            Ok(Step::LimitPut(p)) => p,
            other => panic!("a limit put was expected, got {other:?}"),
        }
    }

    #[test]
    fn controls_set_a_new_time_limit_and_a_new_block() {
        let rules = Engines::default_rules();
        let p = limit_step(plan_set(&rules, &set(InsightControl::TimeLimit, None, Some(60), Some("chrome"))));
        assert_eq!((p.app.as_str(), p.daily_minutes, p.enabled, p.enforcement), ("chrome", 60, Some(true), Some(Enforcement::Warn)));
        assert!(p.schedule.is_none() && p.remind_every_minutes.is_none());
        let p = limit_step(plan_set(&rules, &set(InsightControl::Block, None, Some(45), Some("game.exe"))));
        assert_eq!((p.app.as_str(), p.daily_minutes, p.enforcement), ("game.exe", 45, Some(Enforcement::Block)));
    }

    #[test]
    fn controls_set_keeps_what_a_2x_limit_has() {
        let mut old = limit("discord", 60, Enforcement::Hide);
        old.schedule = Some(TimeWindow { start_minute: 9 * 60, end_minute: 17 * 60 });
        old.remind_every_minutes = Some(30);
        let rules = rules_with(vec![old]);
        // The switch alone: the number, the schedule, the reminder and the level "hide" stay.
        let p = limit_step(plan_set(&rules, &set(InsightControl::Block, Some(false), None, Some("Discord"))));
        assert_eq!(p.daily_minutes, 60);
        assert_eq!(p.enabled, Some(false));
        assert_eq!(p.enforcement, Some(Enforcement::Hide));
        assert_eq!(p.schedule, Some(TimeWindow { start_minute: 540, end_minute: 1020 }));
        assert_eq!(p.remind_every_minutes, Some(30));
        // The number alone.
        let p = limit_step(plan_set(&rules, &set(InsightControl::Block, None, Some(90), Some("discord"))));
        assert_eq!((p.daily_minutes, p.enabled), (90, Some(true)));
        // A time limit on a block makes it a warning: that is what the person chose.
        let p = limit_step(plan_set(&rules, &set(InsightControl::TimeLimit, Some(true), None, Some("discord"))));
        assert_eq!(p.enforcement, Some(Enforcement::Warn));
    }

    #[test]
    fn controls_set_the_other_three_controls() {
        let rules = Engines::default_rules();
        match plan_set(&rules, &set(InsightControl::Bedtime, Some(true), Some(22 * 60 + 30), None)) {
            Ok(Step::WinddownSet(w)) => assert_eq!((w.enabled, w.start_minute, w.end_minute), (Some(true), Some(1350), None)),
            other => panic!("{other:?}"),
        }
        match plan_set(&rules, &set(InsightControl::Break, Some(true), Some(45), None)) {
            Ok(Step::BreakSet(b)) => assert_eq!((b.enabled, b.interval_minutes, b.sound), (Some(true), Some(45), None)),
            other => panic!("{other:?}"),
        }
        match plan_set(&rules, &set(InsightControl::FocusSession, Some(true), Some(50), None)) {
            Ok(Step::FocusStart(f)) => assert_eq!((f.minutes, f.enforcement), (Some(50), None)),
            other => panic!("{other:?}"),
        }
        assert_eq!(plan_set(&rules, &set(InsightControl::FocusSession, Some(false), None, None)), Ok(Step::FocusStop));
    }

    #[test]
    fn controls_set_refuses_what_it_cannot_do() {
        let rules = Engines::default_rules();
        let why = |p: ControlsSetParams| plan_set(&rules, &p).unwrap_err().0;
        assert_eq!(why(set(InsightControl::TimeLimit, None, None, None)), "nothing_to_set");
        assert_eq!(why(set(InsightControl::TimeLimit, Some(true), None, None)), "needs_target");
        assert_eq!(why(set(InsightControl::TimeLimit, Some(true), None, Some("chrome"))), "needs_number");
        assert_eq!(why(set(InsightControl::TimeLimit, None, Some(1441), Some("chrome"))), "out_of_range");
        assert_eq!(why(set(InsightControl::Block, None, Some(10), Some("category:games"))), "unknown_category");
        assert_eq!(why(set(InsightControl::Block, None, Some(10), Some("category:work"))), "unknown_category", "limits are on apps only");
        assert_eq!(why(set(InsightControl::TimeLimit, None, Some(10), Some("site:news.example.com"))), "unknown_site", "limits are on apps only");
        assert_eq!(why(set(InsightControl::Bedtime, None, Some(1290 + 1), None)), "out_of_range");
        assert_eq!(why(set(InsightControl::Bedtime, None, Some(1440), None)), "out_of_range");
        assert_eq!(why(set(InsightControl::Break, None, Some(25), None)), "out_of_range");
        assert_eq!(why(set(InsightControl::FocusSession, None, Some(25), None)), "needs_enabled");
        assert_eq!(why(set(InsightControl::FocusSession, Some(true), Some(241), None)), "out_of_range");
        assert_eq!(why(set(InsightControl::Unknown, Some(true), None, None)), "unknown_word");
    }

    // ---- the engine ----

    fn engines(fx: &Fx, at: i64, cats: Vec<(AppKey, Category)>) -> Engines {
        Engines::new(&Engines::default_rules(), None, cats, Box::new(SequentialIds::default()), &fx.ctx(at))
    }

    fn put(e: &mut Engines, fx: &Fx, at: i64, app: &str, minutes: u32, level: Enforcement) -> EngineOut {
        let p = LimitPutParams { app: key(app), daily_minutes: minutes, name: None, enabled: None, schedule: None, enforcement: Some(level), remind_every_minutes: None };
        e.limit_put(&fx.ctx(at), &p, "Entertainment").unwrap().1
    }

    fn raised(out: &EngineOut) -> usize {
        out.alert_events.iter().filter(|a| matches!(a, AlertEvent::Raised(_))).count()
    }

    fn minimized(out: &EngineOut) -> Vec<String> {
        out.helper.iter().filter_map(|h| if let HelperCmd::MinimizeApp(c) = h { Some(c.app.as_str().to_string()) } else { None }).collect()
    }

    #[test]
    fn controls_a_category_or_site_key_is_no_app() {
        assert_eq!(refused_key_reason("Category:Work"), Some("unknown_category"));
        assert_eq!(refused_key_reason("site:news.example.com"), Some("unknown_site"));
        assert_eq!(refused_key_reason("chrome.exe"), None);
    }

    // ---- 5 more minutes ----

    fn reached_engine(fx: &mut Fx, t0: i64) -> Engines {
        let mut e = engines(fx, t0, vec![]);
        fx.usage.apps = vec![("game.exe".into(), 60 * 60_000)];
        fx.usage.current = Some((key("game.exe"), "Game".into()));
        let out = put(&mut e, fx, t0, "game.exe", 60, Enforcement::Block);
        assert_eq!((raised(&out), minimized(&out).len()), (1, 1));
        e
    }

    #[test]
    fn controls_more_time_sets_the_limit_aside_for_5_minutes_then_it_acts_again() {
        let mut fx = Fx::new();
        let t0 = hms(20, 0, 0);
        let mut e = reached_engine(&mut fx, t0);
        let k = key("game.exe");
        assert_eq!(e.limits.status(&k, &fx.ctx(t0 + 1_000)), (true, true));
        let (until, out) = e.limit_more_time(&fx.ctx(t0 + 60_000), &k).unwrap();
        assert_eq!(until, utc(t0 + 60_000 + 5 * 60_000));
        assert_eq!(out.next_wake_mono_ms, Some(mono(t0 + 6 * 60_000)), "the engine wakes when the 5 minutes end");
        assert_eq!(e.limits.status(&k, &fx.ctx(t0 + 120_000)), (false, false));
        // The limit is quiet for the 5 minutes, even at an app switch.
        for ms in [t0 + 2 * 60_000, t0 + 5 * 60_000 + 59_000] {
            let out = e.on_wake(&fx.ctx(ms));
            assert_eq!((raised(&out), minimized(&out).len()), (0, 0), "at {ms}");
        }
        // The 5 minutes end: the limit acts at once.
        let out = e.on_wake(&fx.ctx(t0 + 6 * 60_000));
        assert_eq!((raised(&out), minimized(&out)), (1, vec!["game.exe".to_string()]));
        // It can be asked again: the first 5 minutes are not the only ones.
        assert_eq!(e.limits.status(&k, &fx.ctx(t0 + 7 * 60_000)), (true, true));
    }

    #[test]
    fn controls_more_time_stops_at_1_hour_in_all_for_a_limit_and_a_day() {
        let mut fx = Fx::new();
        let t0 = hms(8, 0, 0);
        let mut e = reached_engine(&mut fx, t0);
        let k = key("game.exe");
        // 12 steps of 5 minutes make the hour. Each is asked when the limit is reached again.
        let mut now = t0 + 1_000;
        for step in 0..12 {
            assert_eq!(e.limits.status(&k, &fx.ctx(now)), (true, true), "step {step}");
            e.limit_more_time(&fx.ctx(now), &k).unwrap();
            now += 5 * 60_000 + 1_000;
            e.on_wake(&fx.ctx(now));
        }
        // The hour is used: the limit holds, the face is told it is not available, and the call is refused.
        assert_eq!(e.limits.status(&k, &fx.ctx(now)), (true, false));
        assert_eq!(e.limit_more_time(&fx.ctx(now), &k).unwrap_err(), RulesError::MoreTimeUsed);
        // The next local day it can be taken again.
        let next = t0 + DAY_MS;
        assert_eq!(e.limits.status(&k, &fx.ctx(next)).1, true);
        assert!(e.limit_more_time(&fx.ctx(next), &k).is_ok());
    }

    #[test]
    fn controls_more_time_refuses_a_limit_that_is_not_reached_or_not_there() {
        let mut fx = Fx::new();
        let t0 = hms(20, 0, 0);
        let mut e = engines(&fx, t0, vec![]);
        fx.usage.apps = vec![("chrome".into(), 10 * 60_000)];
        fx.usage.current = Some((key("chrome"), "Chrome".into()));
        assert_eq!(e.limit_more_time(&fx.ctx(t0), &key("chrome")).unwrap_err(), RulesError::NoLimit);
        put(&mut e, &fx, t0, "chrome", 60, Enforcement::Warn);
        assert_eq!(e.limit_more_time(&fx.ctx(t0 + 1_000), &key("chrome")).unwrap_err(), RulesError::LimitNotReached);
    }

    #[test]
    fn controls_more_time_is_kept_across_a_restart_for_the_day_only() {
        let mut fx = Fx::new();
        let t0 = hms(20, 0, 0);
        let mut e = reached_engine(&mut fx, t0);
        let k = key("game.exe");
        let (_, out) = e.limit_more_time(&fx.ctx(t0 + 1_000), &k).unwrap();
        let text = out
            .saves
            .iter()
            .find_map(|s| if let pulse_core::rules::Save::LimitMoreTime(t) = s { Some(t.clone()) } else { None })
            .expect("the engine asks to save the day");
        assert_eq!(text, format!("{}:{} game.exe", pulse_core::time::local_day(utc(t0), OFF), 5 * 60_000));
        // A new engine that reads the text keeps the 5 minutes taken today (the hour counts on), and starts new the next day.
        let mut again = engines(&fx, t0, vec![]);
        again.limits.restore_more_time(&text);
        let p = LimitPutParams { app: k.clone(), daily_minutes: 60, name: None, enabled: None, schedule: None, enforcement: Some(Enforcement::Warn), remind_every_minutes: None };
        again.limit_put(&fx.ctx(t0 + 2_000), &p, "Entertainment").unwrap();
        assert_eq!(again.limits.more_time_text(pulse_core::time::local_day(utc(t0), OFF)), text, "the 5 minutes taken are kept");
        // An old line of the once-a-day rule counts as one step.
        let mut old = engines(&fx, t0, vec![]);
        old.limits.restore_more_time(&format!("{} game.exe", pulse_core::time::local_day(utc(t0), OFF)));
        assert_eq!(old.limits.more_time_text(pulse_core::time::local_day(utc(t0), OFF)), text);
    }
}
