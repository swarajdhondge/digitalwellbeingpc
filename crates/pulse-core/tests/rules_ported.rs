//! The tests of Pulse 2.6.0 that an earlier step ports (`spec/checklist.md`). Each test keeps the expected
//! numbers of the old test; the old name is in the doc comment. A test marked "CHANGED" says what the new design
//! forces and why the expected numbers stay.
//!
//! All times are local times of 2026-12-12 in Berlin (+01:00), as `tests/common` has them. `hms(h, m, s)` is a time of
//! that day; a negative value is before its midnight.

mod common;
mod rules_common;

mod rules {
    mod goal {
        use crate::common::*;
        use crate::rules_common::*;
        use pulse_core::rules::goal::{self, Goal};
        use pulse_core::rules::Save;
        use pulse_types::change::GoalSetParams;

        /// 2026-11-24 12:00:00 local, Berlin (+01:00), as UTC ms. The old tests use `new DateTime(2026,11,24,12,0,0)`.
        const NOON: i64 = 1_795_518_000_000;
        const HOUR: i64 = 3_600_000;
        const MIN: i64 = 60_000;

        fn due(enabled: bool, every: u32, last: Option<i64>, now: i64) -> bool {
            Goal::is_reminder_due(enabled, every, last, now, OFF)
        }

        /// Old: `Reminder_SwitchOff_IsNeverDue`.
        #[test]
        fn reminder_switch_off_is_never_due() {
            assert!(!due(false, 0, None, NOON));
            assert!(!due(false, 15, Some(NOON - 5 * HOUR), NOON));
        }

        /// Old: `Reminder_FirstTimeToday_IsDue`.
        #[test]
        fn reminder_first_time_today_is_due() {
            assert!(due(true, 0, None, NOON));
        }

        /// Old: `Reminder_OnceADay_DoesNotRepeatSameDay`.
        #[test]
        fn reminder_once_a_day_does_not_repeat_same_day() {
            assert!(!due(true, 0, Some(NOON - 3 * HOUR), NOON));
        }

        /// Old: `Reminder_RepeatsAfterChosenInterval`.
        #[test]
        fn reminder_repeats_after_chosen_interval() {
            assert!(!due(true, 30, Some(NOON - 29 * MIN), NOON));
            assert!(due(true, 30, Some(NOON - 30 * MIN), NOON));
        }

        /// Old: `Reminder_NewDay_IsDueAgain`. 23:55 the day before and 00:05 after midnight.
        #[test]
        fn reminder_new_day_is_due_again() {
            let late_yesterday = NOON - 12 * HOUR - 5 * MIN; // 2026-11-23 23:55
            let just_after_midnight = NOON - 12 * HOUR + 5 * MIN; // 2026-11-24 00:05
            assert!(due(true, 0, Some(late_yesterday), just_after_midnight));
            assert!(due(true, 60, Some(late_yesterday), just_after_midnight));
        }

        /// Old: `ChangingGoal_ReArmsReminder`.
        #[test]
        fn changing_goal_re_arms_reminder() {
            let fx = Fx::new();
            let mut g = Goal::new(goal::default_rule(), None);
            g.set(&GoalSetParams { minutes: 60, notify: None, remind_every_minutes: None }, &fx.ctx(hms(10, 0, 0)));
            g.mark_reminded(NOON);
            assert!(g.last_reminder_ms().is_some());

            let (_, out) = g.set(&GoalSetParams { minutes: 90, notify: None, remind_every_minutes: None }, &fx.ctx(hms(10, 0, 0)));
            assert!(g.last_reminder_ms().is_none());
            // The change tells the service to delete the saved time.
            assert!(out.saves.contains(&Save::GoalLastReminder(None)));
        }

        /// Old: `ReminderSettings_DefaultOnceADayAndOn_ThenRoundTrip`.
        #[test]
        fn reminder_settings_default_once_a_day_and_on_then_round_trip() {
            let fx = Fx::new();
            let mut g = Goal::new(goal::default_rule(), None);
            assert!(g.rule().notify);
            assert_eq!(g.rule().remind_every_minutes, goal::DEFAULT_REMIND_EVERY_MINUTES);
            assert_eq!(g.rule().remind_every_minutes, 0);

            let (rule, _) = g.set(&GoalSetParams { minutes: 0, notify: Some(false), remind_every_minutes: Some(30) }, &fx.ctx(0));
            assert_eq!(rule.remind_every_minutes, 30);
            assert!(!rule.notify);
            // The door writes the rule as JSON and reads it back (the saved form).
            let back: pulse_types::model::GoalRule = serde_json::from_str(&serde_json::to_string(&rule).unwrap()).unwrap();
            assert_eq!(back, rule);
        }
    }

    mod limits {
        use crate::common::*;
        use crate::rules_common::*;
        use pulse_core::live::{today_so_far, PersistedApp};
        use pulse_core::counting::AppInfo;
        use pulse_core::rules::limits::{is_due_again, is_limit_reached, Limits};
        use pulse_core::rules::RulesError;
        use pulse_types::change::LimitPutParams;
        use pulse_types::model::{Enforcement, LimitRule, Stamp, TimeWindow};

        /// `MakeLimit`. A schedule that is not enabled is `schedule: None` (its hours are not kept).
        fn make_limit(app: &str, daily: u32, schedule: Option<(u32, u32)>) -> LimitRule {
            LimitRule {
                app: key(app),
                name: "TestApp".to_string(),
                enabled: true,
                daily_minutes: daily,
                schedule: schedule.map(|(s, e)| TimeWindow { start_minute: s, end_minute: e }),
                enforcement: Enforcement::Warn,
                remind_every_minutes: None,
                used_seconds_today: 0,
                updated: Stamp { utc_ms: utc(0), offset_min: OFF },
            }
        }

        fn put_params(app: &str, daily: u32) -> LimitPutParams {
            LimitPutParams {
                app: key(app),
                daily_minutes: daily,
                name: Some("TestApp".to_string()),
                enabled: None,
                schedule: None,
                enforcement: None,
                remind_every_minutes: None,
            }
        }

        /// The app time of today, as the live view gives it: the saved totals of the apps and no open row.
        fn used_today(apps: &[(&str, i64)], app: &str) -> i64 {
            let persisted: Vec<PersistedApp> = apps
                .iter()
                .map(|(k, ms)| PersistedApp { app: AppInfo { key: key(k), name: (*k).to_string(), path: None }, ms: *ms })
                .collect();
            let today = today_so_far(DAY0, OFF, mono(0), 0, &persisted, &[]);
            let fx = Fx { usage: TestUsage { apps: today.apps.iter().map(|a| (a.app.key.as_str().to_string(), a.ms)).collect(), ..Fx::new().usage }, ..Fx::new() };
            use pulse_core::rules::UsageView;
            fx.usage.app_ms_today(&key(app))
        }

        /// Old: `SaveAppLimit_Insert_ThenGetReturnsIt`.
        #[test]
        fn save_app_limit_insert_then_get_returns_it() {
            let fx = Fx::new();
            let mut l = Limits::new(vec![]);
            l.put(&put_params("chrome", 60), "TestApp", &fx.ctx(0)).unwrap();
            let saved = l.get(&key("chrome")).expect("the limit is there");
            assert_eq!(saved.daily_minutes, 60);
            assert_eq!(saved.name, "TestApp");
        }

        /// Old: `SaveAppLimit_ExistingIdentifier_UpdatesInPlace`.
        #[test]
        fn save_app_limit_existing_identifier_updates_in_place() {
            let fx = Fx::new();
            let mut l = Limits::new(vec![]);
            l.put(&put_params("steam", 30), "TestApp", &fx.ctx(0)).unwrap();
            l.put(&put_params("steam", 90), "TestApp", &fx.ctx(0)).unwrap();
            let all = l.all();
            assert_eq!(all.len(), 1);
            assert_eq!(all[0].daily_minutes, 90);
        }

        /// Old: `DeleteAppLimit_RemovesRow`.
        #[test]
        fn delete_app_limit_removes_row() {
            let fx = Fx::new();
            let mut l = Limits::new(vec![]);
            l.put(&put_params("discord", 10), "TestApp", &fx.ctx(0)).unwrap();
            let (had, _) = l.delete(&key("discord"), &fx.ctx(0));
            assert!(had);
            assert!(l.get(&key("discord")).is_none());
            assert!(l.all().is_empty());
        }

        /// Old: `GetAppUsageSecondsForDate_SumsOnlyMatchingApp`. CHANGED: the sum over the rows of an app is the
        /// store's `day_app` row; the rule reads it through the live view. Two rows of 10 and 5
        /// minutes are one app time of 15 minutes; the other app does not count.
        #[test]
        fn get_app_usage_seconds_for_date_sums_only_matching_app() {
            let ms = used_today(&[("testapp", 10 * 60_000 + 5 * 60_000), ("otherapp", 20 * 60_000)], "testapp");
            assert_eq!(ms / 1000, 15 * 60);
        }

        /// Old: `GetAppUsageSecondsForDate_NoSessions_ReturnsZero`.
        #[test]
        fn get_app_usage_seconds_for_date_no_sessions_returns_zero() {
            assert_eq!(used_today(&[], "nosuchapp"), 0);
        }

        /// Old: `IsLimitExceeded_DailyCapReached_ReturnsTrue`. 15 minutes used, cap 10.
        #[test]
        fn is_limit_exceeded_daily_cap_reached_returns_true() {
            let limit = make_limit("cappedapp", 10, None);
            assert!(is_limit_reached(&limit, utc(hms(12, 0, 0)), OFF, used_today(&[("cappedapp", 15 * 60_000)], "cappedapp")));
        }

        /// Old: `IsLimitExceeded_DailyCapNotReached_ReturnsFalse`. 10 minutes used, cap 60.
        #[test]
        fn is_limit_exceeded_daily_cap_not_reached_returns_false() {
            let limit = make_limit("underused", 60, None);
            assert!(!is_limit_reached(&limit, utc(hms(12, 0, 0)), OFF, used_today(&[("underused", 10 * 60_000)], "underused")));
        }

        /// Old: `IsLimitExceeded_IncludesUnflushedLiveUsage`. 8 minutes saved and 120 s live, cap 10.
        #[test]
        fn is_limit_exceeded_includes_unflushed_live_usage() {
            let limit = make_limit("liveapp", 10, None);
            let used = used_today(&[("liveapp", 8 * 60_000)], "liveapp") + 120_000;
            assert!(is_limit_reached(&limit, utc(hms(12, 0, 0)), OFF, used));
        }

        /// Old: `IsLimitExceeded_SameDaySchedule_ActiveWithinWindow`. 9:00 to 17:00.
        #[test]
        fn is_limit_exceeded_same_day_schedule_active_within_window() {
            let limit = make_limit("testapp", 0, Some((9 * 60, 17 * 60)));
            assert!(is_limit_reached(&limit, utc(hms(12, 0, 0)), OFF, 0));
            assert!(!is_limit_reached(&limit, utc(hms(20, 0, 0)), OFF, 0));
        }

        /// Old: `IsLimitExceeded_OvernightSchedule_WrapsPastMidnight`. 22:00 to 6:00.
        #[test]
        fn is_limit_exceeded_overnight_schedule_wraps_past_midnight() {
            let limit = make_limit("testapp", 0, Some((22 * 60, 6 * 60)));
            assert!(is_limit_reached(&limit, utc(hms(23, 0, 0)), OFF, 0));
            assert!(is_limit_reached(&limit, utc(hms(3, 0, 0)), OFF, 0));
            assert!(!is_limit_reached(&limit, utc(hms(14, 0, 0)), OFF, 0));
        }

        /// Old: `IsLimitExceeded_ScheduleDisabled_IgnoresTimeOfDay`. CHANGED: a schedule that is off is
        /// `schedule: None`, so the hours of the old row (0:00 to 23:59) do not exist; the result is the same.
        #[test]
        fn is_limit_exceeded_schedule_disabled_ignores_time_of_day() {
            let limit = make_limit("testapp", 0, None);
            for h in 0..24 {
                assert!(!is_limit_reached(&limit, utc(hms(h, 30, 0)), OFF, 0));
            }
        }

        fn warn_limit(every: Option<u32>) -> LimitRule {
            LimitRule { remind_every_minutes: every, ..make_limit("testapp", 0, Some((9 * 60, 17 * 60))) }
        }

        /// Old: `Reminder_RepeatsAtTheChosenInterval` (6 rows: null 14 false, null 15 true, 5/4 false, 5/5 true,
        /// 60/59 false, 60/60 true).
        #[test]
        fn reminder_repeats_at_the_chosen_interval() {
            let last = utc(hms(10, 0, 0));
            for (every, minutes_later, expected) in [
                (None, 14, false),
                (None, 15, true),
                (Some(5), 4, false),
                (Some(5), 5, true),
                (Some(60), 59, false),
                (Some(60), 60, true),
            ] {
                let limit = warn_limit(every);
                assert_eq!(
                    is_due_again(&limit, Some(last), last + minutes_later * 60_000, OFF),
                    expected,
                    "every {every:?}, {minutes_later} min later"
                );
            }
        }

        /// Old: `Reminder_OnceADay_WaitsForTomorrow`.
        #[test]
        fn reminder_once_a_day_waits_for_tomorrow() {
            let limit = warn_limit(Some(0));
            let last = utc(hms(10, 0, 0));
            assert!(is_due_again(&limit, None, last, OFF));
            assert!(!is_due_again(&limit, Some(last), last + 13 * 3_600_000, OFF));
            // The next day at 00:01.
            assert!(is_due_again(&limit, Some(last), utc(DAY_MS + hms(0, 1, 0)), OFF));
        }

        /// Old: `Minimize_RepeatsAfterTheShortCooldown_WhateverTheReminderSetting`.
        #[test]
        fn minimize_repeats_after_the_short_cooldown_whatever_the_reminder_setting() {
            let limit = LimitRule { enforcement: Enforcement::Block, remind_every_minutes: Some(0), ..warn_limit(Some(0)) };
            let last = utc(hms(10, 0, 0));
            assert!(!is_due_again(&limit, Some(last), last + 3_000, OFF));
            assert!(is_due_again(&limit, Some(last), last + 5_000, OFF));
        }

        /// Old: `SaveAppLimit_KeepsTheReminderSetting`. 30 stays 30 and 0 stays 0 (not null).
        #[test]
        fn save_app_limit_keeps_the_reminder_setting() {
            let fx = Fx::new();
            let mut l = Limits::new(vec![]);
            let mut p = put_params("remindapp", 30);
            p.remind_every_minutes = Some(30);
            l.put(&p, "TestApp", &fx.ctx(0)).unwrap();
            assert_eq!(l.get(&key("remindapp")).unwrap().remind_every_minutes, Some(30));
            p.remind_every_minutes = Some(0);
            l.put(&p, "TestApp", &fx.ctx(0)).unwrap();
            assert_eq!(l.get(&key("remindapp")).unwrap().remind_every_minutes, Some(0));
        }

        /// The door rule that 2.x has in its editor: a cap of 0 with no schedule is refused.
        #[test]
        fn a_limit_with_no_cap_and_no_schedule_is_refused() {
            let fx = Fx::new();
            let mut l = Limits::new(vec![]);
            let e = l.put(&put_params("x", 0), "X", &fx.ctx(0)).unwrap_err();
            assert_eq!(e, RulesError::NoCapNoSchedule);
        }
    }

    mod breaks {
        use crate::common::*;
        use crate::rules_common::*;
        use pulse_core::rules::breaks::{self, Breaks};
        use pulse_types::change::BreakSetParams;
        use pulse_types::model::{AlertKind, BreakRule};

        fn enabled(interval: u32) -> BreakRule {
            BreakRule { enabled: true, interval_minutes: interval, sound: true }
        }

        /// `CreateEnabledService`: a service made at 10:00:00 with the rule on.
        fn service(interval: u32) -> (Fx, Breaks) {
            let fx = Fx::new();
            let b = Breaks::new(enabled(interval), &fx.ctx(hms(10, 0, 0)));
            (fx, b)
        }

        const T0: i64 = hms(10, 0, 0);
        const MIN: i64 = 60_000;

        /// Old: `Snooze_ReturnsTrue_WhenUnderMax`.
        #[test]
        fn snooze_returns_true_when_under_max() {
            let (fx, mut b) = service(1);
            b.max_snoozes = 2;
            b.start(&fx.ctx(T0));
            assert!(b.snooze(&fx.ctx(T0)).0.snoozed);
            assert!(b.snooze(&fx.ctx(T0)).0.snoozed);
            assert!(!b.snooze(&fx.ctx(T0)).0.snoozed); // max reached
        }

        /// Old: `CanSnooze_ReflectsSnoozeAvailability`.
        #[test]
        fn can_snooze_reflects_snooze_availability() {
            let (fx, mut b) = service(1);
            b.max_snoozes = 1;
            b.start(&fx.ctx(T0));
            assert!(b.can_snooze());
            b.snooze(&fx.ctx(T0));
            assert!(!b.can_snooze());
        }

        /// Old: `Dismiss_ResetsBreakState`. The old event `BreakDismissed` is the clear of the break alert.
        #[test]
        fn dismiss_resets_break_state() {
            let (fx, mut b) = service(1);
            b.start(&fx.ctx(T0));
            let out = b.dismiss(&fx.ctx(T0));
            assert_eq!(cleared(&out, AlertKind::Break), 1);
            assert!(!b.is_pending());
        }

        /// Old: `Dismiss_ResetsSnoozeCount`.
        #[test]
        fn dismiss_resets_snooze_count() {
            let (fx, mut b) = service(1);
            b.start(&fx.ctx(T0));
            b.snooze(&fx.ctx(T0));
            b.snooze(&fx.ctx(T0));
            assert_eq!(b.snooze_count(), 2);
            b.dismiss(&fx.ctx(T0));
            assert_eq!(b.snooze_count(), 0);
        }

        /// Old: `TimeUntilNextBreak_IsPositive_WhenRunning`. 20 minutes.
        #[test]
        fn time_until_next_break_is_positive_when_running() {
            let (fx, mut b) = service(20);
            b.start(&fx.ctx(T0));
            assert!(b.time_until_next_break_ms(&fx.ctx(T0)) > 0);
            assert_eq!(b.time_until_next_break_ms(&fx.ctx(T0)), 20 * 60_000);
        }

        /// Old: `SaveAndLoadSettings_Persists`. The saved form is the rule as JSON; a new engine made from it has the
        /// same settings.
        #[test]
        fn save_and_load_settings_persists() {
            let fx = Fx::new();
            let mut b = Breaks::new(breaks::default_rule(), &fx.ctx(T0));
            b.max_snoozes = 5;
            let (saved, _) = b.set(
                &BreakSetParams { enabled: Some(true), interval_minutes: Some(30), sound: Some(false) },
                &fx.ctx(T0),
            );
            let text = serde_json::to_string(&saved).unwrap();
            let loaded: BreakRule = serde_json::from_str(&text).unwrap();
            let b2 = Breaks::new(loaded, &fx.ctx(T0));
            assert!(b2.rule().enabled);
            assert_eq!(b2.rule().interval_minutes, 30);
            assert!(!b2.rule().sound);
            // The defaults of 2.x: off, 20, sound on.
            let d = breaks::default_rule();
            assert_eq!((d.enabled, d.interval_minutes, d.sound), (false, 20, true));
        }

        /// Old: `Evaluate_ActiveBeforeInterval_DoesNotFire`. 19 minutes.
        #[test]
        fn evaluate_active_before_interval_does_not_fire() {
            let (fx, mut b) = service(20);
            let out = b.evaluate(&fx.ctx(T0 + 19 * MIN));
            assert_eq!(raised(&out, AlertKind::Break), 0);
            assert!(!b.is_pending());
        }

        /// Old: `Evaluate_ActiveAfterInterval_FiresOnceAndStaysPending`. 21 and 22 minutes.
        #[test]
        fn evaluate_active_after_interval_fires_once_and_stays_pending() {
            let (fx, mut b) = service(20);
            let a = b.evaluate(&fx.ctx(T0 + 21 * MIN));
            let c = b.evaluate(&fx.ctx(T0 + 22 * MIN));
            assert_eq!(raised(&a, AlertKind::Break) + raised(&c, AlertKind::Break), 1);
            assert!(b.is_pending());
        }

        /// Old: `Evaluate_IdleWhilePending_ResolvesTheBreak` (replaced by A6 in the checklist). The numbers of
        /// the old test hold: not pending, one dismissed, snooze count 0. New: the idle notice (the moment the
        /// threshold is passed, minute 30) resolves it, where 2.x resolves it at the next 30 s check.
        #[test]
        fn idle_while_pending_resolves_the_break_at_the_notice() {
            let (fx, mut b) = service(20);
            b.evaluate(&fx.ctx(T0 + 21 * MIN));
            assert!(b.is_pending());
            let out = b.idle_notice(&fx.ctx(T0 + 30 * MIN));
            assert!(!b.is_pending());
            assert_eq!(cleared(&out, AlertKind::Break), 1);
            assert_eq!(b.snooze_count(), 0);
        }

        /// Old: `Evaluate_AfterIdleResolvesBreak_FiresAgainAfterNextInterval`. Away at minute 30 is "idle", the
        /// user is back right after (the old test calls `Evaluate(+45, userIdle: false)` next).
        #[test]
        fn evaluate_after_idle_resolves_break_fires_again_after_next_interval() {
            let (fx, mut b) = service(20);
            let mut fired = 0;
            fired += raised(&b.evaluate(&fx.ctx(T0 + 21 * MIN)), AlertKind::Break); // fires, pending
            b.idle_notice(&fx.ctx(T0 + 30 * MIN)); // away -> resolved, timer restarts
            b.input_returned(&fx.ctx(T0 + 30 * MIN));
            fired += raised(&b.evaluate(&fx.ctx(T0 + 45 * MIN)), AlertKind::Break); // 15 min since restart
            assert_eq!(fired, 1);
            fired += raised(&b.evaluate(&fx.ctx(T0 + 51 * MIN)), AlertKind::Break); // 21 min since restart
            assert_eq!(fired, 2);
        }

        /// Old: `Evaluate_IdleWithNothingPending_DoesNotRaiseDismissed`.
        #[test]
        fn evaluate_idle_with_nothing_pending_does_not_raise_dismissed() {
            let (fx, mut b) = service(20);
            let out = b.idle_notice(&fx.ctx(T0 + 10 * MIN));
            assert_eq!(cleared(&out, AlertKind::Break), 0);
        }

        /// Old: `Evaluate_WhenDisabled_DoesNothing`.
        #[test]
        fn evaluate_when_disabled_does_nothing() {
            let (fx, mut b) = service(20);
            b.set(&BreakSetParams { enabled: Some(false), interval_minutes: None, sound: None }, &fx.ctx(T0));
            let out = b.evaluate(&fx.ctx(T0 + 60 * MIN));
            assert_eq!(raised(&out, AlertKind::Break), 0);
            assert!(out.is_silent() && out.next_wake_mono_ms.is_none());
        }
    }

    mod winddown {
        use crate::common::*;
        use crate::rules_common::*;
        use pulse_core::rules::winddown::{self, WindDown};
        use pulse_types::model::WindDownRule;

        fn rule(enabled: bool, start_h: u32, end_h: u32) -> WindDownRule {
            WindDownRule { enabled, start_minute: start_h * 60, end_minute: end_h * 60, ..winddown::default_rule() }
        }

        /// Old: `IsWindDownActive_DetectsCurrentState`. The old test starts the window at the current hour and
        /// ends it two hours later (also across midnight). Every hour of the day is tried, at minute 17.
        #[test]
        fn is_wind_down_active_detects_current_state() {
            let fx = Fx::new();
            for h in 0..24u32 {
                let w = WindDown::new(rule(true, h, (h + 2) % 24));
                assert!(w.is_active(&fx.ctx(hms(i64::from(h), 17, 0))), "hour {h}");
            }
        }

        /// Old: `IsWindDownActive_FalseWhenDisabled`.
        #[test]
        fn is_wind_down_active_false_when_disabled() {
            let fx = Fx::new();
            for h in 0..24u32 {
                let w = WindDown::new(rule(false, h, (h + 2) % 24));
                assert!(!w.is_active(&fx.ctx(hms(i64::from(h), 17, 0))), "hour {h}");
            }
        }

        /// Old: `IsWindDownActive_FalseOutsideWindow`. The window starts 12 hours from now and ends 14 hours from now.
        #[test]
        fn is_wind_down_active_false_outside_window() {
            let fx = Fx::new();
            for h in 0..24u32 {
                let w = WindDown::new(rule(true, (h + 12) % 24, (h + 14) % 24));
                assert!(!w.is_active(&fx.ctx(hms(i64::from(h), 17, 0))), "hour {h}");
            }
        }

        /// Old: `SaveAndLoadSettings_Persists`. 23:15 to 5:45, no notice, no cue, purple, 0.5.
        #[test]
        fn save_and_load_settings_persists() {
            let fx = Fx::new();
            let mut w = WindDown::new(winddown::default_rule());
            let p = pulse_types::change::WindDownSetParams {
                enabled: Some(true),
                start_minute: Some(23 * 60 + 15),
                end_minute: Some(5 * 60 + 45),
                show_notification: Some(false),
                show_visual_cue: Some(false),
                visual_style: Some(pulse_types::model::VisualStyle::Purple),
                visual_opacity: Some(0.5),
                lock: Some(false),
            };
            let (saved, _) = w.set(&p, &fx.ctx(0));
            assert!(saved.enabled);
            assert_eq!(saved.start_minute, 23 * 60 + 15);
            assert_eq!(saved.end_minute, 5 * 60 + 45);
            assert!(!saved.show_notification);
            // A new instance made from the saved JSON.
            let loaded: WindDownRule = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
            let w2 = WindDown::new(loaded);
            assert_eq!(w2.rule().start_minute, 23 * 60 + 15);
            assert_eq!(w2.rule().visual_style, pulse_types::model::VisualStyle::Purple);
            assert_eq!(w2.rule().visual_opacity, 0.5);
            assert!(!w2.rule().lock, "the lock switch is saved");
            // The defaults of 2.x: off, 21:00 to 07:00, notice and cue on, amber, 0.3.
            let d = winddown::default_rule();
            assert_eq!((d.enabled, d.start_minute, d.end_minute), (false, 1260, 420));
            assert!(d.show_notification && d.show_visual_cue);
            assert_eq!(d.visual_opacity, 0.3);
        }

        /// Old: `MarkNotificationShown_SetsFlag`.
        #[test]
        fn mark_notification_shown_sets_flag() {
            let fx = Fx::new();
            let mut w = WindDown::new(winddown::default_rule());
            assert!(!w.has_notification_been_shown(&fx.ctx(hms(10, 0, 0))));
            w.mark_notification_shown(&fx.ctx(hms(10, 0, 0)));
            assert!(w.has_notification_been_shown(&fx.ctx(hms(10, 0, 0))));
        }
    }

    mod focus {
        use crate::common::*;
        use crate::rules_common::*;
        use pulse_core::rules::focus::{self, recover_orphans, Focus, OrphanFocus};
        use pulse_core::rules::{RowCall, RuleRow, RuleTable};
        use pulse_types::model::Category;

        fn new_focus() -> Focus {
            Focus::new(focus::default_settings(), vec![])
        }

        fn closed(out: &pulse_core::rules::Out) -> Vec<(bool, i64)> {
            out.rows
                .iter()
                .filter_map(|r| match r {
                    RowCall::Close { focus: Some(f), end_ms, .. } => Some((f.completed, *end_ms)),
                    _ => None,
                })
                .collect()
        }

        /// Old: `StartSession_EntersFocusMode`. The old event `SessionStarted` is the open of the row.
        #[test]
        fn start_session_enters_focus_mode() {
            let fx = Fx::new();
            let mut f = new_focus();
            let (snap, out) = f.start(Some(25), None, &fx.ctx(hms(10, 0, 0)));
            assert!(f.is_in_focus_mode());
            assert!(f.current(&fx.ctx(hms(10, 0, 0))).is_some());
            assert_eq!(snap.planned_minutes, 25);
            assert!(out.rows.iter().any(|r| matches!(r, RowCall::Open { .. })));
        }

        /// Old: `OnWindowsFocusActiveChanged_True_StartsASession`. The session has the length and the level of the
        /// settings. The old `StartSession` reads the default length the same way.
        #[test]
        fn on_windows_focus_active_changed_true_starts_a_session() {
            let fx = Fx::new();
            let mut f = new_focus();
            let (snap, out) = f.os_focus_changed(true, &fx.ctx(hms(10, 0, 0))).expect("a session starts");
            assert!(f.is_in_focus_mode());
            assert_eq!(snap.planned_minutes, 25);
            assert!(out.rows.iter().any(|r| matches!(r, RowCall::Open { .. })));
        }

        /// Old: `OnWindowsFocusActiveChanged_False_DoesNothing`.
        #[test]
        fn on_windows_focus_active_changed_false_does_nothing() {
            let fx = Fx::new();
            let mut f = new_focus();
            assert!(f.os_focus_changed(false, &fx.ctx(hms(10, 0, 0))).is_none());
            assert!(!f.is_in_focus_mode());
            // It does not end a session that runs either.
            f.start(Some(25), None, &fx.ctx(hms(10, 1, 0)));
            assert!(f.os_focus_changed(false, &fx.ctx(hms(10, 2, 0))).is_none());
            assert!(f.is_in_focus_mode());
        }

        /// Old: `OnWindowsFocusActiveChanged_True_DoesNotClobberAnInProgressSession`. The start time stays the same.
        #[test]
        fn on_windows_focus_active_changed_true_does_not_clobber_an_in_progress_session() {
            let fx = Fx::new();
            let mut f = new_focus();
            f.start(Some(25), None, &fx.ctx(hms(10, 0, 0)));
            let original = f.current(&fx.ctx(hms(10, 0, 0))).expect("a session runs").start;
            assert!(f.os_focus_changed(true, &fx.ctx(hms(10, 5, 0))).is_none());
            assert!(f.is_in_focus_mode());
            assert_eq!(f.current(&fx.ctx(hms(10, 5, 0))).expect("it still runs").start, original);
        }

        /// New: the setting of the link turns the start off, and `focus.set` cuts the length to 1 to 240.
        #[test]
        fn the_link_setting_decides_and_the_length_is_cut() {
            use pulse_types::change::FocusSetParams;
            let fx = Fx::new();
            let mut f = new_focus();
            let only = |link: Option<bool>, minutes: Option<u32>| FocusSetParams {
                enforcement: None,
                default_minutes: minutes,
                block_entertainment: None,
                allow_work_apps: None,
                sound_on_complete: None,
                os_focus_integration: link,
            };
            let kept = f.set(&only(Some(false), Some(999)));
            assert!(!kept.os_focus_integration);
            assert_eq!(kept.default_minutes, 240);
            assert!(f.os_focus_changed(true, &fx.ctx(hms(10, 0, 0))).is_none());
            assert!(!f.is_in_focus_mode());
            f.set(&only(Some(true), None));
            let (snap, _) = f.os_focus_changed(true, &fx.ctx(hms(10, 0, 0))).expect("the link is on");
            assert_eq!(snap.planned_minutes, 240);
        }

        /// Old: `EndSession_ExitsFocusMode`. Ended by hand: not completed.
        #[test]
        fn end_session_exits_focus_mode() {
            let fx = Fx::new();
            let mut f = new_focus();
            f.start(Some(25), None, &fx.ctx(hms(10, 0, 0)));
            let (done, out) = f.stop(&fx.ctx(hms(10, 5, 0))).unwrap();
            assert!(!f.is_in_focus_mode());
            assert!(!done.completed);
            assert_eq!(closed(&out), vec![(false, utc(hms(10, 5, 0)))]);
        }

        /// Old: `Progress_IsZeroAtStart`. Near 0 (under 5) at the start.
        #[test]
        fn progress_is_zero_at_start() {
            let fx = Fx::new();
            let mut f = new_focus();
            f.start(Some(25), None, &fx.ctx(hms(10, 0, 0)));
            assert!(f.progress(&fx.ctx(hms(10, 0, 0))) < 5.0);
            assert_eq!(f.progress(&fx.ctx(hms(10, 0, 0))), 0.0);
        }

        /// Old: `SetAppCategory_PersistsCategory`. The store keeps the category; the rule reads it.
        #[test]
        fn set_app_category_persists_category() {
            let mut f = new_focus();
            f.set_category(&key("test_app_123"), Category::Entertainment);
            assert_eq!(f.category(&key("test_app_123")), Category::Entertainment);
            f.set_category(&key("test_app_123"), Category::Uncategorized);
            assert_eq!(f.category(&key("test_app_123")), Category::Uncategorized);
        }

        /// Old: `IsDistractingApp_DetectsEntertainment`.
        #[test]
        fn is_distracting_app_detects_entertainment() {
            let mut f = new_focus();
            f.set_category(&key("distracting_test"), Category::Entertainment);
            assert!(f.is_distracting(&key("distracting_test")));
        }

        ///: the programs of Pulse 3 are never a distraction, also when a person sets them to Entertainment.
        #[test]
        fn the_own_programs_of_pulse_3_are_never_distracting() {
            let mut f = new_focus();
            for id in ["pulse-shell", "pulse-helper", "pulse-service", "pulse", "Pulse-Shell"] {
                f.set_category(&key(id), Category::Entertainment);
                assert!(!f.is_distracting(&key(id)), "{id}");
            }
        }

        /// Old: `AllowAppForSession_OverridesDistraction`.
        #[test]
        fn allow_app_for_session_overrides_distraction() {
            let fx = Fx::new();
            let mut f = new_focus();
            f.set_category(&key("override_test"), Category::Entertainment);
            f.start(Some(25), None, &fx.ctx(hms(10, 0, 0)));
            f.allow_app(&key("override_test"), &fx.ctx(hms(10, 1, 0))).unwrap();
            assert!(f.is_allowed_for_session(&key("override_test")));
            assert!(!f.is_distracting(&key("override_test")));
            f.stop(&fx.ctx(hms(10, 2, 0))).unwrap();
        }

        fn orphan(start: i64, planned: u32, last_seen: Option<i64>) -> OrphanFocus {
            OrphanFocus {
                row: RuleRow { table: RuleTable::FocusSession, n: 1 },
                start_ms: start,
                planned_min: planned,
                last_seen_ms: last_seen,
                warnings: 0,
                overrides: 0,
            }
        }

        /// Old: `RecoverOrphanedSessions_EndsAtLastHeartbeat_NotPlannedDuration`. A 60 minute session from 08:00,
        /// last seen at 08:15: it ends at 08:15, not at 09:00.
        #[test]
        fn recover_orphaned_sessions_ends_at_last_heartbeat_not_planned_duration() {
            let start = utc(hms(8, 0, 0));
            let calls = recover_orphans(&[orphan(start, 60, Some(start + 15 * 60_000))]);
            match &calls[0] {
                RowCall::Close { end_ms, focus: Some(f), .. } => {
                    assert_eq!(*end_ms, utc(hms(8, 15, 0)));
                    assert!(*end_ms < start + 60 * 60_000);
                    assert!(!f.completed);
                }
                other => panic!("a close was expected: {other:?}"),
            }
        }

        /// Old: `RecoverOrphanedSessions_LegacyRowWithoutHeartbeat_FallsBackToPlanned`. 45 minutes from 06:00.
        #[test]
        fn recover_orphaned_sessions_legacy_row_without_heartbeat_falls_back_to_planned() {
            let start = utc(hms(6, 0, 0));
            let calls = recover_orphans(&[orphan(start, 45, None)]);
            match &calls[0] {
                RowCall::Close { end_ms, focus: Some(f), .. } => {
                    assert_eq!(*end_ms, start + 45 * 60_000);
                    assert!(!f.completed);
                }
                other => panic!("a close was expected: {other:?}"),
            }
        }

        /// The rule "never before its start" of `RecoverOrphanedSessions`: a last seen time before the start
        /// gives the start.
        #[test]
        fn recover_orphaned_sessions_never_ends_before_the_start() {
            let start = utc(hms(8, 0, 0));
            let calls = recover_orphans(&[orphan(start, 60, Some(start - 5_000))]);
            assert!(matches!(&calls[0], RowCall::Close { end_ms, .. } if *end_ms == start));
        }

        /// Old: `EverySession_IsKept`. Three sessions: 25 (runs to its end), 15 (ended by hand), 45 (runs to its
        /// end). Three rows open with the planned minutes 25, 15, 45, with three different names.
        #[test]
        fn every_session_is_kept() {
            let fx = Fx::new();
            let mut f = new_focus();
            let mut rows: Vec<RowCall> = Vec::new();
            let mut at = hms(9, 0, 0);
            let (_, out) = f.start(Some(25), None, &fx.ctx(at));
            rows.extend(out.rows);
            at += 25 * 60_000;
            rows.extend(f.evaluate(&fx.ctx(at)).rows); // the end of the countdown: completed
            let (_, out) = f.start(Some(15), None, &fx.ctx(at));
            rows.extend(out.rows);
            at += 60_000;
            let (_, out) = f.stop(&fx.ctx(at)).unwrap();
            rows.extend(out.rows);
            let (_, out) = f.start(Some(45), None, &fx.ctx(at));
            rows.extend(out.rows);
            at += 45 * 60_000;
            rows.extend(f.evaluate(&fx.ctx(at)).rows);
            let opened: Vec<(RuleRow, u32)> = rows
                .iter()
                .filter_map(|r| match r {
                    RowCall::Open { row, detail: pulse_core::rules::RowDetail::Focus { planned_min, .. }, .. } => Some((*row, *planned_min)),
                    _ => None,
                })
                .collect();
            assert_eq!(opened.iter().map(|(_, p)| *p).collect::<Vec<_>>(), vec![25, 15, 45]);
            let mut names: Vec<u64> = opened.iter().map(|(r, _)| r.n).collect();
            names.dedup();
            assert_eq!(names.len(), 3);
            let completed: Vec<bool> = rows
                .iter()
                .filter_map(|r| match r {
                    RowCall::Close { focus: Some(f), .. } => Some(f.completed),
                    _ => None,
                })
                .collect();
            assert_eq!(completed, vec![true, false, true]);
            assert!(!f.is_in_focus_mode());
        }
    }

    mod routing {
        use pulse_core::rules::alerts::resolve_click;
        use pulse_types::model::ClickTarget;

        /// Old: `Resolve_MapsAlertToPage` (8 rows). The 2.x target Dashboard is `today`.
        #[test]
        fn resolve_maps_alert_to_page() {
            for (action, expected) in [
                (Some("goal"), ClickTarget::Today),
                (Some("limit"), ClickTarget::Limits),
                (Some("winddown"), ClickTarget::Settings),
                (Some("update"), ClickTarget::Settings),
                (Some("hearing"), ClickTarget::Sound),
                (Some("hint"), ClickTarget::ShowOnly),
                (Some("something-else"), ClickTarget::ShowOnly),
                (None, ClickTarget::ShowOnly),
            ] {
                assert_eq!(resolve_click(action, false, false), expected, "{action:?}");
            }
        }

        /// Old: `Break_OpensOverlayOnlyWhilePending`.
        #[test]
        fn break_opens_overlay_only_while_pending() {
            assert_eq!(resolve_click(Some("break"), true, false), ClickTarget::BreakOverlay);
            assert_eq!(resolve_click(Some("break"), false, false), ClickTarget::ShowOnly);
        }

        /// Old: `Focus_OpensOverlayOnlyWhileADistractionIsActive`.
        #[test]
        fn focus_opens_overlay_only_while_a_distraction_is_active() {
            assert_eq!(resolve_click(Some("focus"), false, true), ClickTarget::FocusOverlay);
            assert_eq!(resolve_click(Some("focus"), false, false), ClickTarget::ShowOnly);
        }
    }

    mod sound {
        use crate::common::*;
        use crate::rules_common::*;
        use pulse_core::rules::sound::{guess_device_kind, device_label, Sound};
        use pulse_core::rules::{Out, RowCall};
        use pulse_types::model::{AlertKind, DeviceKind, DeviceKindOverride};

        fn mgr() -> Sound {
            Sound::new(pulse_core::rules::sound::default_settings())
        }

        const HP: DeviceKind = DeviceKind::Headphones;

        /// Old: `HandleVolumeChange_UsesProvidedElapsedTime_NotAHardcodedConstant`.
        #[test]
        fn handle_volume_change_uses_provided_elapsed_time_not_a_hardcoded_constant() {
            let fx = Fx::new();
            let mut m = mgr();
            m.handle_volume_change(&fx.ctx(hms(9, 0, 0)), 0.3, "TestDevice", HP, 0.5, 10_000);
            let s = m.current_session().expect("a session exists");
            assert_eq!(s.stats.listen_ms, 10_000);
        }

        /// Old: `HandleVolumeChange_AccumulatesElapsedAcrossMultipleCalls`.
        #[test]
        fn handle_volume_change_accumulates_elapsed_across_multiple_calls() {
            let fx = Fx::new();
            let mut m = mgr();
            m.handle_volume_change(&fx.ctx(hms(9, 0, 10)), 0.3, "TestDevice", HP, 0.5, 10_000);
            m.handle_volume_change(&fx.ctx(hms(9, 0, 17)), 0.3, "TestDevice", HP, 0.5, 7_000);
            m.handle_volume_change(&fx.ctx(hms(9, 0, 29)), 0.3, "TestDevice", HP, 0.5, 12_000);
            assert_eq!(m.current_session().unwrap().stats.listen_ms, 29_000);
        }

        /// Old: `HandleVolumeChange_SilentPeak_DoesNotAccumulateDuration`. The session exists, with no listening.
        #[test]
        fn handle_volume_change_silent_peak_does_not_accumulate_duration() {
            let fx = Fx::new();
            let mut m = mgr();
            m.handle_volume_change(&fx.ctx(hms(9, 0, 10)), 0.3, "TestDevice", HP, 0.0, 10_000);
            let s = m.current_session().expect("a session exists");
            assert_eq!(s.stats.listen_ms, 0);
        }

        /// Old: `HandleVolumeChange_HarmfulDuration_UsesElapsedTime_NotAHardcodedConstant`. Headphones base 100,
        /// volume 0.9 gives 90, over 75.
        #[test]
        fn handle_volume_change_harmful_duration_uses_elapsed_time_not_a_hardcoded_constant() {
            let fx = Fx::new();
            let mut m = mgr();
            m.handle_volume_change(&fx.ctx(hms(9, 0, 15)), 0.9, "TestDevice", HP, 0.8, 15_000);
            let s = m.current_session().unwrap();
            assert!(s.stats.was_harmful);
            assert_eq!(s.stats.harm_ms, 15_000);
        }

        /// Old: `HandleVolumeChange_QuietVolume_DoesNotAccumulateHarmfulDuration`. Volume 0.1 gives 10.
        #[test]
        fn handle_volume_change_quiet_volume_does_not_accumulate_harmful_duration() {
            let fx = Fx::new();
            let mut m = mgr();
            m.handle_volume_change(&fx.ctx(hms(9, 0, 10)), 0.1, "TestDevice", HP, 0.5, 10_000);
            let s = m.current_session().unwrap();
            assert!(!s.stats.was_harmful);
            assert_eq!(s.stats.harm_ms, 0);
        }

        /// Old: `HarmfulThreshold_ContinuesAcrossCrashSafetyChunks`. CHANGED: 2.x splits the session every 5
        /// minutes for a crash safety save (via reflection in the old test). Pulse 3 has no chunks: one
        /// session is one row. The six samples of 5 minutes at volume 0.9 on Headphones give one alert, as before.
        #[test]
        fn harmful_threshold_continues_across_crash_safety_chunks() {
            let fx = Fx::new();
            let mut m = mgr();
            let mut alerts = 0;
            for i in 1..=6i64 {
                let out = m.handle_volume_change(&fx.ctx(hms(9, 0, 0) + i * 300_000), 0.9, "TestDevice", HP, 0.8, 300_000);
                alerts += raised(&out, AlertKind::Hearing);
                // Not before the 30 minutes are complete.
                assert_eq!(alerts, if i < 6 { 0 } else { 1 }, "after sample {i}");
            }
            assert_eq!(alerts, 1);
        }

        /// Old: `AverageVolume_IsWeightedByListeningDuration`. 0.2 for 10 s and 0.8 for 30 s give 0.65.
        #[test]
        fn average_volume_is_weighted_by_listening_duration() {
            let fx = Fx::new();
            let mut m = mgr();
            m.handle_volume_change(&fx.ctx(hms(9, 0, 10)), 0.2, "TestDevice", HP, 0.5, 10_000);
            m.handle_volume_change(&fx.ctx(hms(9, 0, 40)), 0.8, "TestDevice", HP, 0.5, 30_000);
            assert!((m.current_session().unwrap().stats.avg_vol - 0.65).abs() < 1e-6);
        }

        /// Old: `FlushCurrentSession_WithActiveSession_PersistsAndReopensForSameDevice`.
        #[test]
        fn flush_current_session_with_active_session_persists_and_reopens_for_same_device() {
            let fx = Fx::new();
            let mut m = mgr();
            m.handle_device_change(&fx.ctx(hms(10, 0, 0)), "TestHeadphones", HP);
            let mut rows = m.handle_volume_change(&fx.ctx(hms(10, 0, 10)), 0.5, "TestHeadphones", HP, 0.2, 10_000).rows;
            rows.extend(m.flush_current_session(&fx.ctx(hms(10, 0, 10))).rows);
            // Saved: a row for the device with its listening.
            assert!(rows.iter().any(|r| matches!(r,
                RowCall::Open { detail: pulse_core::rules::RowDetail::Sound { device_name, .. }, .. } if device_name == "TestHeadphones")));
            assert!(rows.iter().any(|r| matches!(r,
                RowCall::Close { sound: Some(s), .. } if s.listen_ms == 10_000)));
            // Reopened in memory for the same device, ready to keep accumulating.
            let s = m.current_session().expect("reopened");
            assert_eq!(s.device_name, "TestHeadphones");
            assert_eq!(device_label(s.device_kind), "Headphones");
            assert_eq!(s.stats.listen_ms, 0);
        }

        /// Old: `RoutineDayRollover_FlushesStaleOvernightSession`. A session started yesterday (with 1 minute of
        /// listening) is cut at local midnight; the new session is for the same device and starts today.
        #[test]
        fn routine_day_rollover_flushes_stale_overnight_session() {
            let fx = Fx::new();
            let mut m = mgr();
            let yesterday = hms(23, 0, 0) - DAY_MS;
            m.handle_device_change(&fx.ctx(yesterday), "OvernightDevice", DeviceKind::Speakers);
            m.handle_volume_change(&fx.ctx(yesterday + 60_000), 0.3, "OvernightDevice", DeviceKind::Speakers, 0.5, 60_000);
            let before = m.current_session().unwrap();
            let out = m.check_day_rollover(&fx.ctx(hms(0, 30, 0)));
            let after = m.current_session().expect("a session continues");
            assert_ne!(after.start_utc_ms, before.start_utc_ms);
            assert_eq!(after.device_name, "OvernightDevice");
            // The new session starts today, at exactly midnight; the old row ends there.
            assert_eq!(after.start_utc_ms, utc(0));
            assert!(out.rows.iter().any(|r| matches!(r, RowCall::Close { end_ms, .. } if *end_ms == utc(0))));
        }

        /// Old: `CheckDayRollover_SameDaySession_DoesNotFlush`.
        #[test]
        fn check_day_rollover_same_day_session_does_not_flush() {
            let fx = Fx::new();
            let mut m = mgr();
            m.handle_device_change(&fx.ctx(0), "SameDayDevice", HP);
            m.handle_volume_change(&fx.ctx(60_000), 0.3, "SameDayDevice", HP, 0.5, 60_000);
            let before = m.current_session().unwrap();
            let out = m.check_day_rollover(&fx.ctx(hms(1, 0, 0)));
            assert!(out.rows.is_empty());
            assert_eq!(m.current_session().unwrap(), before);
        }

        /// Old: `ConcurrentVolumeChangesAndPeriodicSave_NeverThrows`. REPLACED: the core has no threads and no lock;
        /// one input at a time. What the old test guards is that no order of volume samples, device changes,
        /// midnight checks and clock flushes breaks the session or the rows. 4000 inputs in a fixed pseudo random
        /// order: no panic, every close has an open, no row ends before it starts, no row stays open twice.
        #[test]
        fn never_panics_on_any_order_of_inputs() {
            let fx = Fx::new();
            let mut m = mgr();
            let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
            let mut next = move || {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed
            };
            let mut open: std::collections::HashMap<pulse_core::rules::RuleRow, i64> = Default::default();
            let mut t = hms(20, 0, 0);
            let check = |out: &Out, open: &mut std::collections::HashMap<pulse_core::rules::RuleRow, i64>| {
                for r in &out.rows {
                    match r {
                        RowCall::Open { row, start_ms, .. } => assert!(open.insert(*row, *start_ms).is_none(), "opened twice"),
                        RowCall::Note { row, end_ms, .. } => assert!(*end_ms >= open[row], "noted before its start"),
                        RowCall::Close { row, end_ms, .. } => {
                            let start = open.remove(row).expect("a close needs an open row");
                            assert!(*end_ms >= start, "closed before its start");
                        }
                    }
                }
            };
            for _ in 0..4000 {
                t += (next() % 12_000) as i64 + 1;
                if next() % 50 == 0 {
                    t += 6 * 3_600_000; // across midnight now and then
                }
                let ctx = fx.ctx(t);
                let n = next();
                let out = match n % 7 {
                    0 => m.handle_device_change(&ctx, if n % 2 == 0 { "A" } else { "B" }, HP),
                    1 => m.check_day_rollover(&ctx),
                    2 => m.flush_current_session(&ctx),
                    3 => m.check_playback_activity(&ctx, (n % 3) as f32 * 0.005),
                    4 => m.evaluate(&ctx),
                    _ => m.handle_volume_change(&ctx, (n % 100) as f64 / 100.0, "A", HP, (n % 5) as f32 * 0.01, (n % 20_000) as i64),
                };
                check(&out, &mut open);
            }
        }

        /// Old: `IdentifyDeviceType_WidenedKeywords_MatchesExpectedCategory` (11 rows).
        #[test]
        fn identify_device_type_widened_keywords_matches_expected_category() {
            for (name, expected) in [
                ("Realtek Headphones", "Headphones"),
                ("Beats Studio3", "Headphones"),
                ("Sony WH-1000XM5", "Headphones"),
                ("AirPods Pro", "Earphones"),
                ("Samsung Galaxy Buds2", "Earphones"),
                ("Generic USB Earbuds", "Earphones"),
                ("Sony WF-1000XM4", "Earphones"),
                ("Jabra Evolve Headset", "Headsets"),
                ("Logitech Z407 Speakers", "Speakers"),
                ("Yamaha YAS Soundbar", "Speakers"),
                ("Some Unrecognized Device XYZ", "Unknown"),
            ] {
                assert_eq!(device_label(guess_device_kind(name, DeviceKindOverride::Auto)), expected, "{name}");
            }
        }

        /// Old: `IdentifyDeviceType_ManualOverride_WinsOverFriendlyNameGuess`.
        #[test]
        fn identify_device_type_manual_override_wins_over_friendly_name_guess() {
            assert_eq!(device_label(guess_device_kind("Totally Generic Headphones", DeviceKindOverride::Speakers)), "Speakers");
        }
    }
}
