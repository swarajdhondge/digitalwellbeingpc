//! The tests of Pulse 2.6.0 that an earlier step ports (`spec/checklist.md`). Each test keeps the numbers of
//! the old test. The old name is in the doc comment. A test marked "replaced by" is the new wording that table A of
//! the plan names; its numbers are the old numbers.
//!
//! All times are local times of 2026-12-12 in Berlin (+01:00) unless a test says otherwise. A core under test runs
//! in the rig of `tests/common`, which feeds the fake system part, plays the timer, and records the sink calls.

mod common;

mod counting {
    mod screen_time {
        use crate::common::*;
        use pulse_core::counting::{RowTable, TrackingState};

        fn rig(lines: &[String], lost: &[usize], start_ms: i64) -> Rig {
            let mut r = Rig::with_anchor(&script(lines), lost);
            r.start(mo(start_ms));
            r
        }

        /// Old: `ForgetToday_StartsFromZeroAndKeepsSaving`. One hour of time is saved; the person deletes today; the
        /// tracker starts from zero and keeps saving.
        #[test]
        fn forget_today_starts_from_zero_and_keeps_saving() {
            // A lock and an unlock at 11:00:00 close the first hour (3600 s are saved) and open a new row.
            let lines = [line(hms(11, 0, 0), "session locked"), line(hms(11, 0, 0), "session unlocked")];
            let mut r = rig(&lines, &[], hms(10, 0, 0));
            r.run_until(mono(hms(11, 0, 0)));
            let before = r.today(DAY0).screen_ms;
            assert!(before >= 59 * 60 * 1000, "the hour must be there before the delete: {before}");
            assert_eq!(before, 3_600_000);

            // The person deletes today; the store removes the rows and the totals, and the core starts over.
            r.forget_today(DAY0);
            assert!(r.today(DAY0).screen_ms < 5_000);
            assert_eq!(r.today(DAY0).screen_ms, 0);
            assert_eq!(r.sink.screen_of(DAY0), 0);

            // It keeps saving: five more minutes are counted from the delete.
            r.run_until(mono(hms(11, 5, 0)));
            r.stop();
            assert_eq!(r.sink.screen_of(DAY0), 300_000);
        }

        /// Old: `State_ReflectsCurrentTracking`.
        #[test]
        fn state_reflects_current_tracking() {
            let lines = [line(hms(10, 1, 0), "session locked"), line(hms(10, 2, 0), "session unlocked")];
            let mut r = rig(&lines, &[], hms(10, 0, 0));
            // After start the state is Active or Idle (here Active: nobody is idle).
            assert_eq!(r.core.state(), TrackingState::Active);
            r.run_until(mono(hms(10, 1, 0)));
            assert_eq!(r.core.state(), TrackingState::Paused);
            r.run_until(mono(hms(10, 2, 0)));
            assert_ne!(r.core.state(), TrackingState::Paused);
            assert_eq!(r.core.state(), TrackingState::Active);
            r.stop();
        }

        /// Old: `ReturningToPreviouslyRecordedDate_PreservesItsTotal`. The day has 3600 s. The clock goes to the next
        /// day and back to the first day, with no time passing. The total of the first day is still 3600 s.
        #[test]
        fn returning_to_previously_recorded_date_preserves_its_total() {
            let lines = [
                // 12:00 -> next day 01:00
                jump(hms(12, 0, 0), DAY_MS + hms(1, 0, 0)),
                // next day 01:00 -> 13:00 of the first day
                jump_from(hms(12, 0, 0), DAY_MS + hms(1, 0, 0), hms(13, 0, 0)),
            ];
            let mut r = Rig::with_anchor(&script(&lines), &[]);
            r.sink.screen_ms.insert(DAY0, 3_600_000); // the store holds one hour for the day
            r.start(mo(hms(12, 0, 0)));
            r.run_until(mono(hms(12, 0, 0)));
            // The tracker's own total is the saved hour (and no more).
            assert_eq!(r.today(DAY0).screen_ms, 3_600_000);
            // The row on the database is unchanged: still 3600 s.
            assert_eq!(r.sink.screen_of(DAY0), 3_600_000);
            r.stop();
            assert_eq!(r.sink.screen_of(DAY0), 3_600_000);
            assert_eq!(r.sink.screen_of(day(1)), 0);
        }

        /// Old: `IdleThresholdBeforeMidnight_DoesNotCreditTheIdleGap`. The last input was at 23:54:50, so the threshold
        /// passes at 23:59:50. The tracker started at 23:59:49: one second counts for the old day, and nothing counts
        /// for the new day.
        #[test]
        fn idle_threshold_before_midnight_does_not_credit_the_idle_gap() {
            let lines = [line(hms(23, 54, 50), "input")];
            let mut r = rig(&lines, &[], hms(23, 59, 49));
            r.run_until(mono(DAY_MS + hms(0, 0, 20)));
            let prior = r.sink.screen_of(DAY0);
            assert_eq!(prior, 1_000); // old: (int)before == 1 s
            assert_eq!(r.today(day(1)).screen_ms, 0); // old: CurrentActiveTime == 0 on the new day
            assert_eq!(r.sink.screen_of(day(1)), 0);
            assert_eq!(r.core.state(), TrackingState::Idle);
        }

        /// Old: `DelayedTimer_CountsElapsedTimeInsteadOfCallbacks`. Replaced by A1: time is credited between events
        /// on the monotonic clock, not per timer call. The timer is off, as if it was late: 10 s are credited at the
        /// pause; nothing counts while paused.
        #[test]
        fn delayed_timer_counts_elapsed_time_instead_of_callbacks() {
            let lines = [line(hms(10, 0, 10), "session locked")];
            let mut r = Rig::with_anchor(&script(&lines), &[]);
            r.timer_on = false;
            r.start(mo(hms(10, 0, 0)));
            r.run_until(mono(hms(10, 0, 10)));
            assert_eq!(r.sink.screen_of(DAY0), 10_000);
            assert_eq!(r.core.state(), TrackingState::Paused);
            // An hour later: nothing was added while paused.
            r.run_until(mono(hms(11, 0, 10)));
            r.wake_now();
            assert_eq!(r.sink.screen_of(DAY0), 10_000);
        }

        /// Old: `IdleTransition_StopsAtThresholdUnlessMediaIsPlaying` (Theory: `(false, 10)` and `(true, 20)`). The
        /// last input was 310 s before the check at +20 s, so the threshold passed at +10 s.
        #[test]
        fn idle_transition_stops_at_threshold_unless_media_is_playing() {
            for (media, expected_seconds) in [(false, 10), (true, 20)] {
                // Last input at 09:55:10: the threshold passes at 10:00:10.
                let mut lines = vec![line(hms(9, 55, 10), "input")];
                if media {
                    lines.push(line(hms(10, 0, 1), "sound 0.5 1 speakers"));
                }
                let mut r = rig(&lines, &[], hms(10, 0, 0));
                r.run_until(mono(hms(10, 0, 20)));
                assert_eq!(r.today(DAY0).screen_ms, expected_seconds * 1000, "media {media}");
                let want = if media { TrackingState::Active } else { TrackingState::Idle };
                assert_eq!(r.core.state(), want, "media {media}");
            }
        }

        /// Old: `Start_Accumulates_Time`. After a start, time accumulates (2 s here).
        #[test]
        fn start_accumulates_time() {
            let mut r = rig(&[], &[], hms(10, 0, 0));
            r.run_until(mono(hms(10, 0, 2)));
            r.stop();
            assert!(r.sink.screen_of(DAY0) > 0, "active time must increase after start and stop");
            assert_eq!(r.sink.screen_of(DAY0), 2_000);
        }

        /// Old: `ScreenTracker_HandleTimeChanged_PreservesDayTotal_AndRestartsSegment`. After 1.1 s a clock change:
        /// the day total does not go down, and a fresh segment starts.
        #[test]
        fn screen_tracker_handle_time_changed_preserves_day_total_and_restarts_segment() {
            let change_at = hms(10, 0, 1) + 100;
            let lines = [jump(change_at, change_at + 3_600_000)];
            let mut r = rig(&lines, &[], hms(10, 0, 0));
            r.run_until(mono(change_at));
            let after = r.today(DAY0).screen_ms;
            assert!(after >= 1_100, "the day total must not be reset by a clock change: {after}");
            assert_eq!(after, 1_100);
            // A fresh segment was started, at the new wall clock; the old one is closed with the clock flag.
            let open = r.open_of(RowTable::ScreenSeg);
            assert_eq!(open.len(), 1);
            assert_eq!(open[0].start_ms, utc(change_at + 3_600_000));
            assert_eq!(r.sink.screen_rows()[0].flags, pulse_core::counting::flags::CLOCK);
            r.stop();
        }

        /// Old: `ScreenTime_ForwardClockJump_CreditsOneTickNotTheJump`. Replaced by A4: the jump is found by the
        /// wall clock against the monotonic clock, and the rows close. One second passed on the monotonic clock
        /// while the clock went forward one hour: 1 s is credited (at most 1 s, as A4 says), not the hour.
        #[test]
        fn screen_time_forward_clock_jump_credits_one_tick_not_the_jump() {
            let lines = [jump(hms(10, 0, 1), hms(11, 0, 1))];
            let mut r = rig(&lines, &[], hms(10, 0, 0));
            r.run_until(mono(hms(10, 0, 1)));
            r.stop();
            let credited = r.sink.screen_of(DAY0);
            assert_eq!(credited, 1_000); // old: TimeSpan.FromSeconds(1)
            assert!(credited <= 1_000, "A4: at most 1 s for the jump");
        }

        /// Old: `ScreenTimeTracker_SimulatedSevenDayRun_RolloverAtEachDayBoundary_NoCorruption`. 140 simulated hours
        /// (35 steps of 4 h, as the old loop does), twice: once with the timer that the core asks for, once with a
        /// timer that only fires every 4 h. No panic, every day has its own row, the final day agrees with the clock.
        #[test]
        fn screen_time_tracker_simulated_seven_day_run_rollover_at_each_day_boundary_no_corruption() {
            let start = hms(8, 0, 0);
            let end = start + 140 * 3_600_000;
            for late_timer in [false, true] {
                let mut r = Rig::with_anchor("", &[]);
                r.timer_on = !late_timer;
                r.start(mo(start));
                if late_timer {
                    for k in 1..=35 {
                        r.run_until(mono(start + k * 4 * 3_600_000));
                        r.wake_now();
                    }
                } else {
                    r.run_until(mono(end));
                }
                // The bookkeeping agrees with the final simulated date, not with a stale one.
                let last_day = pulse_core::time::local_day(utc(end), OFF);
                let open = r.open_of(RowTable::ScreenSeg);
                assert_eq!(open.len(), 1);
                assert_eq!(open[0].day, last_day);
                r.stop();
                // Several distinct days (old: at least 2), and every row has its own name (no overwritten id).
                let days: Vec<i64> = r.sink.screen_ms.keys().copied().collect();
                assert_eq!(days.len(), 7, "late timer {late_timer}: {days:?}");
                assert!(days.len() >= 2);
                let mut refs: Vec<u64> = r.sink.rows.iter().map(|x| x.row.0).collect();
                let n = refs.len();
                refs.sort();
                refs.dedup();
                assert_eq!(refs.len(), n, "row names must be distinct");
                if late_timer {
                    // A wake every 4 h is a silence of over 60 s each time: 2.x counts 1 s for each tick gap
                    // (MaxTickGap), so the days hold only those seconds. The old test checks days and rows only.
                    continue;
                }
                // The time of each day is exact: the first day has 16 h, five days have 24 h, the last day 4 h.
                assert_eq!(r.sink.screen_of(DAY0), 16 * 3_600_000);
                for d in 1..=5 {
                    assert_eq!(r.sink.screen_of(day(d)), 24 * 3_600_000, "day {d}");
                }
                assert_eq!(r.sink.screen_of(day(6)), 4 * 3_600_000);
            }
        }

        /// Old: `ScreenTimeTracker_CheckDayRollover_AcrossThreeDays_CreatesThreeDistinctRows`. Three days give three
        /// distinct day totals and three distinct rows.
        #[test]
        fn screen_time_tracker_check_day_rollover_across_three_days_creates_three_distinct_rows() {
            let mut r = rig(&[], &[], hms(12, 0, 0));
            r.run_until(mono(2 * DAY_MS + hms(12, 0, 0)));
            r.stop();
            assert_eq!(r.sink.screen_ms.len(), 3); // distinct dates
            let mut refs: Vec<u64> = r.sink.screen_rows().iter().map(|x| x.row.0).collect();
            refs.sort();
            refs.dedup();
            assert_eq!(refs.len(), 3); // each day is its own row, not one row written again
            assert_eq!(r.sink.screen_of(DAY0), 12 * 3_600_000);
            assert_eq!(r.sink.screen_of(day(1)), 24 * 3_600_000);
            assert_eq!(r.sink.screen_of(day(2)), 12 * 3_600_000);
        }

        /// Old: `ScreenTimeTracker_Rollover_PersistsFinalSecondsToPreviousDay`. The seconds before midnight stay in
        /// the day before.
        #[test]
        fn screen_time_tracker_rollover_persists_final_seconds_to_previous_day() {
            let mut r = rig(&[], &[], hms(23, 59, 0));
            r.run_until(mono(DAY_MS + hms(0, 0, 1)));
            r.stop();
            let prior = r.sink.screen_of(DAY0);
            assert!(prior >= 1_000, "The last active seconds before midnight must remain in the previous day's bucket.");
            // Pulse 3 counts the monotonic time that passed: 60 s before midnight, 1 s after.
            assert_eq!(prior, 60_000);
            assert_eq!(r.sink.screen_of(day(1)), 1_000);
        }
    }

    mod app_usage {
        use crate::common::*;
        use pulse_core::counting::RowTable;

        fn rig(lines: &[String], lost: &[usize], start_ms: i64) -> Rig {
            let mut r = Rig::with_anchor(&script(lines), lost);
            r.start(mo(start_ms));
            r
        }

        fn key_of(r: &pulse_core::counting::OpenRowView) -> String {
            r.app.as_ref().map(|a| a.key.as_str().to_string()).unwrap_or_default()
        }

        /// Old: `Away_ClosesSessionUnlessForegroundIsBeingConsumed` (Theory: `(false, 0)` and `(true, 1)`). Replaced
        /// by A3: the row ends at last input + 300 s (here 10:00:00; 2.x ends it at its next tick, 10:00:01).
        #[test]
        fn away_closes_session_unless_foreground_is_being_consumed() {
            for (consuming, open_sessions) in [(false, 0usize), (true, 1usize)] {
                // The row of explorer is open since 09:50:00. The last input was at 09:55:00.
                let mut lines = vec![line(hms(9, 55, 0), "input"), front(hms(9, 50, 0), "explorer", "Windows Explorer")];
                if consuming {
                    lines.push(line(hms(9, 59, 0), "sound 0.5 1 speakers explorer"));
                }
                // Script lines must not go back in time: sort by the time of the line.
                lines.sort_by_key(|l| l.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap());
                let mut r = rig(&lines, &[], hms(9, 50, 0));
                r.run_until(mono(hms(10, 0, 1)));
                assert_eq!(r.open_of(RowTable::AppUse).len(), open_sessions, "consuming {consuming}");
                if !consuming {
                    let rows = r.sink.app_rows();
                    assert_eq!(rows.len(), 1);
                    assert_eq!(rows[0].end_ms, utc(hms(10, 0, 0)));
                    // The screen time of the same stretch ends at the same point (A3).
                    assert_eq!(r.sink.screen_of(DAY0), 10 * 60_000);
                }
            }
        }

        /// Old: `Away_IgnoresFocusChangesUntilTheUserReturns`. The user was idle for 10 minutes at the start. A focus
        /// change does not open a row. The return opens the row of the app that is in front then.
        #[test]
        fn away_ignores_focus_changes_until_the_user_returns() {
            let lines = [
                line(hms(9, 50, 0), "input"),
                front(hms(10, 0, 5), "code", "Visual Studio Code"),
                line(hms(10, 1, 0), "input"),
                line(hms(10, 4, 0), "input"),
            ];
            let mut r = rig(&lines, &[], hms(10, 0, 0));
            assert!(r.core.is_away());
            r.run_until(mono(hms(10, 0, 30)));
            assert!(r.open_of(RowTable::AppUse).is_empty(), "no row while away");
            assert!(r.sink.app_rows().is_empty());
            r.run_until(mono(hms(10, 1, 0)));
            let open = r.open_of(RowTable::AppUse);
            assert_eq!(open.len(), 1);
            assert_eq!(key_of(&open[0]), "code");
            assert_eq!(open[0].start_ms, utc(hms(10, 1, 0)));
        }

        /// Old: `Tick_RecoversForegroundApp_WhenSessionWasEndedByShellWindow`. The app event, then a shell window
        /// event that ends the row; the real front app is the app again (that event is lost). The next check opens
        /// the row again with the name of the app.
        #[test]
        fn tick_recovers_foreground_app_when_session_was_ended_by_shell_window() {
            let lines = [
                front(hms(10, 0, 1), "code", "Code"),
                line(hms(10, 0, 2), "front none"),
                front(hms(10, 0, 2), "code", "Code"), // line 3: lost
            ];
            let mut r = rig(&lines, &[3], hms(10, 0, 0));
            r.run_until(mono(hms(10, 0, 2)));
            assert!(r.open_of(RowTable::AppUse).is_empty(), "the shell window event ended the row");
            r.run_until(mono(hms(10, 0, 10)));
            let open = r.open_of(RowTable::AppUse);
            assert_eq!(open.len(), 1);
            assert_eq!(open[0].app.as_ref().unwrap().name, "Code");
            // The check comes every 5 s, not every second: the row starts 5 s after the shell event.
            assert_eq!(open[0].start_ms, utc(hms(10, 0, 7)));
        }

        /// Old: `Tick_DoesNotReplaceARunningSession`. A check that shows the app that runs does not replace the
        /// row: its name and its start stay. CHANGED (n): 2.x never looks while a
        /// row runs ("lookups == 0") and Pulse 3 checks every 5 s, so a check that shows ANOTHER app does replace the
        /// row (table 27). The old "0 lookups" and the other-app case therefore cannot hold.
        #[test]
        fn tick_does_not_replace_a_running_session() {
            let lines = [front(hms(9, 50, 0), "notepad", "Notepad")];
            let mut r = rig(&lines, &[], hms(9, 57, 0));
            r.run_until(mono(hms(10, 0, 0)));
            let open = r.open_of(RowTable::AppUse);
            assert_eq!(open.len(), 1);
            assert_eq!(open[0].app.as_ref().unwrap().name, "Notepad");
            assert_eq!(open[0].start_ms, utc(hms(9, 57, 0)));
            assert!(r.queries > 1, "the checks ran and found the same app");
        }

        /// Old: `Tick_DoesNotRecoverWhileAway`. While away, the check does not open a row, and does not look.
        #[test]
        fn tick_does_not_recover_while_away() {
            let lines = [front(hms(9, 50, 0), "code", "Code"), line(hms(9, 50, 0), "input")];
            let mut r = rig(&lines, &[], hms(10, 0, 0));
            r.run_until(mono(hms(10, 0, 30)));
            assert!(r.open_of(RowTable::AppUse).is_empty());
        }

        /// Old: `Tick_NothingTrackableInFront_StaysEmpty`. The desktop is in front: no row starts.
        #[test]
        fn tick_nothing_trackable_in_front_stays_empty() {
            let lines = [line(hms(9, 50, 0), "front none")];
            let mut r = rig(&lines, &[], hms(10, 0, 0));
            r.run_until(mono(hms(10, 0, 30)));
            assert!(r.open_of(RowTable::AppUse).is_empty());
            assert!(r.sink.app_rows().is_empty());
            assert!(r.queries > 1, "the check keeps looking");
        }

        /// Old: `PeriodicSave_DoesNotChangeTheDisplayedTotal`. Replaced by A7: no 5 minute chunks; one row per
        /// stretch with "last seen". The shown total is 300 s at 12:00:00 and 312 s at 12:00:12, and the stored row
        /// holds the same time as "last seen".
        #[test]
        fn periodic_save_does_not_change_the_displayed_total() {
            let lines = [front(hms(11, 50, 0), "notepad", "Notepad")];
            let mut r = rig(&lines, &[], hms(11, 55, 0));
            r.run_until(mono(hms(12, 0, 0)));
            // The 10 s note of 12:00:00 has been made.
            assert_eq!(r.sink.app_rows().len(), 1, "one row for the stretch");
            assert_eq!(r.sink.app_rows()[0].end_ms, utc(hms(12, 0, 0)), "the stored last seen equals the total");
            let before = r.today(DAY0).app_ms;
            assert_eq!(before, 300_000);
            r.run_until(mono(hms(12, 0, 10)));
            r.run_until(mono(hms(12, 0, 12)));
            assert_eq!(r.sink.app_rows().len(), 1, "still one row: no chunk was cut");
            assert_eq!(r.today(DAY0).app_ms, 312_000);
        }

        /// Old: `LiveRange_ClipsBothSidesOfMidnight`. A live row from 10 s before midnight, asked at 20 s after
        /// midnight: 10 s for the day before, 20 s for the day, nothing for the next day.
        #[test]
        fn live_range_clips_both_sides_of_midnight() {
            use pulse_core::live::{live_app_rows_for_range, LiveRow};
            let m0 = midnight(DAY0);
            let row = LiveRow {
                table: RowTable::AppUse,
                app: Some(pulse_core::counting::AppInfo {
                    key: pulse_types::model::AppKey::new("notepad").unwrap(),
                    name: "notepad".to_string(),
                    path: None,
                }),
                start_mono_ms: 5_000,
                start_ms: m0 - 10_000,
                closed: false,
            };
            let now_mono = 5_000 + 30_000; // 20 s after midnight
            let yesterday = live_app_rows_for_range(std::slice::from_ref(&row), now_mono, DAY0 - 1, DAY0 - 1, OFF);
            assert_eq!(yesterday.len(), 1);
            assert_eq!(yesterday[0].end_ms - yesterday[0].start_ms, 10_000);
            let today = live_app_rows_for_range(std::slice::from_ref(&row), now_mono, DAY0, DAY0, OFF);
            assert_eq!(today.len(), 1);
            assert_eq!(today[0].end_ms - today[0].start_ms, 20_000);
            let tomorrow = live_app_rows_for_range(std::slice::from_ref(&row), now_mono, DAY0 + 1, DAY0 + 1, OFF);
            assert!(tomorrow.is_empty());
        }

        /// Old: `StopAfterMidnight_KeepsUsageInEachDay`. A row from 10 s before midnight; the stop comes at 20 s after
        /// midnight with no timer in between: 10 s in the day before, 20 s in the day.
        #[test]
        fn stop_after_midnight_keeps_usage_in_each_day() {
            let lines = [front(hms(23, 59, 50), "notepad", "notepad")];
            let mut r = Rig::with_anchor(&script(&lines), &[]);
            r.timer_on = false;
            r.start(mo(hms(23, 59, 50)));
            r.run_until(mono(DAY_MS + hms(0, 0, 20)));
            r.stop();
            assert_eq!(r.sink.app_of(DAY0, "notepad"), 10_000);
            assert_eq!(r.sink.app_of(day(1), "notepad"), 20_000);
        }

        /// Old: `Start_DoesNotThrow_RegardlessOfForegroundOrIdleState`. A start never fails, whatever is in front and
        /// whatever the idle state is.
        #[test]
        fn start_does_not_throw_regardless_of_foreground_or_idle_state() {
            let fronts = [
                line(hms(9, 50, 0), "front none"),
                front(hms(9, 50, 0), "code", "Code"),
                line(hms(9, 50, 0), "front code \"Code\" fullscreen"),
            ];
            for f in &fronts {
                for idle in [false, true] {
                    let mut lines = vec![f.clone()];
                    if idle {
                        lines.push(line(hms(9, 51, 0), "input")); // idle for 9 minutes at the start
                    } else {
                        lines.push(line(hms(9, 59, 30), "input"));
                    }
                    let mut r = rig(&lines, &[], hms(10, 0, 0));
                    r.run_until(mono(hms(10, 0, 30)));
                    r.stop();
                }
            }
        }

        /// Old: `Start_WhenSessionIsSynthesized_StartTimeIsRecent`. The row made at the start begins at the start,
        /// not when the app came to the front.
        #[test]
        fn start_when_session_is_synthesized_start_time_is_recent() {
            let lines = [front(hms(8, 0, 0), "code", "Code")];
            let r = rig(&lines, &[], hms(10, 0, 0));
            let open = r.open_of(RowTable::AppUse);
            assert_eq!(open.len(), 1);
            assert_eq!(open[0].start_ms, utc(hms(10, 0, 0))); // old: InRange(before - 1 s, after + 1 s)
        }

        /// Old: `AppTracker_RoutineDayRollover_FlushesStaleOvernightSession`. A row left open overnight is cut at the
        /// day boundary: a new row for the same app starts at midnight, and the old one is closed.
        #[test]
        fn app_tracker_routine_day_rollover_flushes_stale_overnight_session() {
            let lines = [front(hms(23, 0, 0), "overnight_test_app", "overnight_test_app")];
            let mut r = rig(&lines, &[], hms(23, 0, 0));
            r.run_until(mono(hms(23, 0, 0)));
            let before = r.open_of(RowTable::AppUse)[0].row;
            r.run_until(mono(DAY_MS + hms(0, 5, 0)));
            let after = r.open_of(RowTable::AppUse);
            assert_eq!(after.len(), 1);
            assert_ne!(after[0].row, before, "a fresh segment replaced the stale one");
            assert_eq!(key_of(&after[0]), "overnight_test_app");
            assert_eq!(after[0].start_ms, midnight(day(1)));
            assert_eq!(after[0].day, day(1));
            assert_eq!(r.sink.app_of(DAY0, "overnight_test_app"), 3_600_000);
        }

        /// Old: `AppTracker_CheckDayRollover_SameDaySession_DoesNotFlush`. A row that started at the start of the day
        /// is not cut during the day.
        #[test]
        fn app_tracker_check_day_rollover_same_day_session_does_not_flush() {
            let lines = [front(hms(0, 0, 0), "sameday_test_app", "sameday_test_app")];
            let mut r = rig(&lines, &[], hms(0, 0, 0));
            r.run_until(mono(hms(0, 0, 0)));
            let before = r.open_of(RowTable::AppUse)[0].clone();
            r.run_until(mono(hms(0, 5, 0)));
            let after = r.open_of(RowTable::AppUse);
            assert_eq!(after.len(), 1);
            assert_eq!(after[0].row, before.row, "the same row, untouched");
            assert_eq!(after[0].start_ms, utc(hms(0, 0, 0)));
            assert!(r.sink.app_rows().iter().all(|x| x.open), "no row was closed");
        }

        /// Old: `AppUsage_ForwardClockJump_IsNotCreditedToTheRunningApp`. Replaced by A4: 2 min before the jump,
        /// 30 s after it, the hour in between is not credited: 150 s in all.
        #[test]
        fn app_usage_forward_clock_jump_is_not_credited_to_the_running_app() {
            // The row of notepad begins at 09:58:00 (the core starts then; notepad is in front since 09:50).
            let lines = [front(hms(9, 50, 0), "notepad", "notepad"), jump(hms(10, 0, 0), hms(11, 0, 0))];
            let mut r = Rig::with_anchor(&script(&lines), &[]);
            r.start(mo(hms(9, 58, 0)));
            r.run_until(mono(hms(10, 0, 30)));
            let total = r.today(DAY0).app_ms;
            assert_eq!(total, 150_000);
        }

        /// Old: `AppUsageTracker_Rollover_CutsAtExactMidnight`. A row from 23:59:40 is found at 00:00:30 by a late
        /// check: the old row ends at exactly midnight, the new row starts at exactly midnight. CHANGED: 2.x calls
        /// the check 5 minutes late; now a silence over 60 s is a gap (2.x tick gap), so the late check is 50 s late.
        #[test]
        fn app_usage_tracker_rollover_cuts_at_exact_midnight() {
            let lines = [front(hms(23, 50, 0), "code", "code")];
            let mut r = Rig::with_anchor(&script(&lines), &[]);
            r.timer_on = false;
            r.start(mo(hms(23, 59, 40)));
            r.run_until(mono(DAY_MS + hms(0, 0, 30)));
            r.wake_now();
            let rows = r.sink.app_rows();
            assert_eq!(rows.len(), 2);
            assert!(!rows[0].open);
            assert_eq!(rows[0].end_ms, midnight(day(1))); // old: prior.EndTime == day.AddDays(1)
            let live = r.open_of(RowTable::AppUse);
            assert_eq!(live[0].start_ms, midnight(day(1))); // old: live.StartTime == day.AddDays(1)
        }
    }

    mod focus {
        use pulse_core::identity::is_trackable_window;

        /// Old: `ExplorerShellIsNotFileExplorer` (Theory, 7 rows). The system part uses this rule to decide whether a
        /// window is an app. The core only sees the result ("nothing trackable").
        #[test]
        fn explorer_shell_is_not_file_explorer() {
            let rows = [
                ("explorer", "Progman", false),
                ("explorer", "WorkerW", false),
                ("explorer", "Shell_TrayWnd", false),
                ("explorer", "", false),
                ("explorer", "CabinetWClass", true),
                ("EXPLORER", "ExploreWClass", true),
                ("notepad", "Notepad", true),
            ];
            for (process, class, expected) in rows {
                assert_eq!(is_trackable_window(process, class), expected, "{process} {class}");
            }
        }
    }

    mod identity {
        use pulse_core::identity::{normalize_key, normalize_key_pair, resolve_app_name};

        /// Old: `NormalizeKey_CollapsesAllShapesToProcessName` (Theory, 7 rows).
        #[test]
        fn normalize_key_collapses_all_shapes_to_process_name() {
            let rows = [
                ("chrome", "chrome"),
                ("Chrome", "chrome"),
                ("chrome.exe", "chrome"),
                ("Chrome.EXE", "chrome"),
                (r"C:\Program Files\Google\Chrome\Application\chrome.exe", "chrome"),
                ("C:/Apps/VLC/vlc.exe", "vlc"),
                ("  devenv  ", "devenv"),
            ];
            for (input, expected) in rows {
                assert_eq!(normalize_key(Some(input)), expected, "{input}");
            }
        }

        /// Old: `NormalizeKey_BlankInput_ReturnsEmpty` (Theory, 3 rows: null, "", "   ").
        #[test]
        fn normalize_key_blank_input_returns_empty() {
            assert_eq!(normalize_key(None), "");
            assert_eq!(normalize_key(Some("")), "");
            assert_eq!(normalize_key(Some("   ")), "");
        }

        /// Old: `NormalizeKey_IsIdempotent`.
        #[test]
        fn normalize_key_is_idempotent() {
            let once = normalize_key(Some(r"C:\X\Foo.exe"));
            assert_eq!(once, "foo");
            assert_eq!(normalize_key(Some(&once)), once);
        }

        /// Old: `NormalizeKey_TwoArg_PrefersPath_FallsBackToName`.
        #[test]
        fn normalize_key_two_arg_prefers_path_falls_back_to_name() {
            assert_eq!(normalize_key_pair(Some(r"C:\VLC\vlc.exe"), Some("somethingElse")), "vlc");
            assert_eq!(normalize_key_pair(Some(""), Some("Notepad")), "notepad");
            assert_eq!(normalize_key_pair(None, Some("notepad.exe")), "notepad");
        }

        /// The name rule of `AppUsageTracker.OnAppChanged` (no old test of its own; it is the rule behind table 21).
        #[test]
        fn packaged_apps_take_the_window_title_as_their_name() {
            assert_eq!(resolve_app_name("ApplicationFrameHost", "Calculator"), "Calculator");
            assert_eq!(resolve_app_name("applicationframehost", "Settings"), "Settings");
            assert_eq!(resolve_app_name("ApplicationFrameHost", "   "), "ApplicationFrameHost");
            assert_eq!(resolve_app_name("notepad", "Untitled - Notepad"), "notepad");
        }
    }

    mod live {
        use crate::common::*;
        use pulse_core::counting::{AppInfo, RowTable};
        use pulse_core::identity::normalize_key_pair;
        use pulse_core::live::*;
        use pulse_types::model::AppKey;

        fn app(path: &str, name: &str) -> AppInfo {
            let key = normalize_key_pair(Some(path), Some(name));
            AppInfo { key: AppKey::new(&key).unwrap(), name: name.to_string(), path: if path.is_empty() { None } else { Some(path.to_string()) } }
        }

        fn live_row(a: &AppInfo, start_mono_ms: u64, start_ms: i64) -> LiveRow {
            LiveRow { table: RowTable::AppUse, app: Some(a.clone()), start_mono_ms, start_ms, closed: false }
        }

        const NOON: i64 = hms(12, 0, 0);

        /// Old: `CombineTodayAppEntries_FoldsLiveSessionIntoMatchingApp`. 10 minutes saved, 5 minutes live: 15.
        #[test]
        fn combine_today_app_entries_folds_live_session_into_matching_app() {
            let chrome = app(r"C:\chrome.exe", "chrome");
            let saved = [PersistedApp { app: chrome.clone(), ms: 10 * 60_000 }];
            let live = [live_row(&chrome, 1_000, utc(NOON - 5 * 60_000))];
            let now_mono = 1_000 + 5 * 60_000;
            let entries = combine_today_app_entries(DAY0, OFF, now_mono, &saved, &live);
            let e = entries.iter().find(|e| e.app.path.as_deref() == Some(r"C:\chrome.exe")).unwrap();
            assert_eq!(e.ms, 15 * 60_000); // old: within 0.5 min of 10 + the live minutes
            assert_eq!(entries.len(), 1);
        }

        /// Old: `CombineTodayAppEntries_AddsLiveApp_NotYetPersisted`.
        #[test]
        fn combine_today_app_entries_adds_live_app_not_yet_persisted() {
            let code = app(r"C:\code.exe", "code");
            let live = [live_row(&code, 0, utc(NOON - 3 * 60_000))];
            let entries = combine_today_app_entries(DAY0, OFF, 3 * 60_000, &[], &live);
            assert!(entries.iter().any(|e| e.app.path.as_deref() == Some(r"C:\code.exe") && e.ms >= 3 * 60_000));
            assert_eq!(entries[0].ms, 3 * 60_000);
        }

        /// Old: `CombineTodayAppEntries_PersistedOnly_WhenNoLiveSession`.
        #[test]
        fn combine_today_app_entries_persisted_only_when_no_live_session() {
            let notepad = app(r"C:\notepad.exe", "notepad");
            let saved = [PersistedApp { app: notepad, ms: 5 * 60_000 }];
            let entries = combine_today_app_entries(DAY0, OFF, 0, &saved, &[]);
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].ms, 5 * 60_000);
        }

        /// Old: `CombineTodayAppEntries_DoesNotCollapseDifferentAppsWithBlankPaths`.
        #[test]
        fn combine_today_app_entries_does_not_collapse_different_apps_with_blank_paths() {
            let a = app("", "Protected App A");
            let b = app("", "Protected App B");
            let saved = [PersistedApp { app: a, ms: 5 * 60_000 }, PersistedApp { app: b, ms: 7 * 60_000 }];
            let entries = combine_today_app_entries(DAY0, OFF, 0, &saved, &[]);
            assert_eq!(entries.len(), 2);
            assert!(entries.iter().any(|e| e.app.name == "Protected App A"));
            assert!(entries.iter().any(|e| e.app.name == "Protected App B"));
            // Longest first.
            assert_eq!(entries[0].app.name, "Protected App B");
        }

        /// Old: `CombineTodayActiveTime_PrefersLive_FallsBackToPersisted`.
        #[test]
        fn combine_today_active_time_prefers_live_falls_back_to_persisted() {
            assert_eq!(combine_today_active_time(Some(42 * 60_000), 7), 42 * 60_000);
            assert_eq!(combine_today_active_time(None, 1_234_000), 1_234_000);
            assert!(combine_today_active_time(None, 0) >= 0);
        }

        /// Old: `SegmentSavedDuringRefresh_IsNotCountedTwice`. The face took the open row; then a save closed it and
        /// the time went to the saved totals. The face's copy must not count again. Here the core closes the row
        /// with a front event, and the service marks the copy as closed (it takes both under one lock).
        #[test]
        fn segment_saved_during_refresh_is_not_counted_twice() {
            let lines = [front(hms(11, 55, 0), "notepad", "notepad"), front(hms(12, 0, 0), "chrome", "chrome")];
            let mut r = Rig::with_anchor(&script(&lines), &[]);
            r.start(mo(hms(11, 55, 0)));
            r.run_until(mono(hms(11, 59, 59) + 999));
            // The face holds the open row of notepad.
            let mut copy: Vec<LiveRow> = r.core.open_rows().iter().filter(|x| x.table == RowTable::AppUse).map(Into::into).collect();
            assert_eq!(copy.len(), 1);
            r.run_until(mono(hms(12, 0, 0)));
            // notepad was closed and saved: 300 s. The copy is stale now.
            assert_eq!(r.sink.app_of(DAY0, "notepad"), 300_000);
            copy[0].closed = true;
            let notepad = r.sink.app_rows()[0].app.clone().unwrap();
            let saved = [PersistedApp { app: notepad, ms: r.sink.app_of(DAY0, "notepad") }];
            let entries = combine_today_app_entries(DAY0, OFF, r.now_mono, &saved, &copy);
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].ms, 5 * 60_000);
        }

        /// Old: `LiveSessionFromYesterday_OnlyCountsTimeSinceMidnight`. A live row from 10 minutes before midnight,
        /// asked 3 minutes after midnight: 3 minutes count for today.
        #[test]
        fn live_session_from_yesterday_only_counts_time_since_midnight() {
            let notepad = app(r"C:\notepad.exe", "notepad");
            let m0 = midnight(DAY0);
            let live = [live_row(&notepad, 0, m0 - 10 * 60_000)];
            let entries = combine_today_app_entries(DAY0, OFF, 13 * 60_000, &[], &live);
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0].ms, 3 * 60_000);
        }

        /// Old: `DashboardAppTime_EqualsAppUsagePageTotal`. Both views read the same function: the total is the sum
        /// of the apps, and it is 60 + 45 = 105 minutes, exact.
        #[test]
        fn dashboard_app_time_equals_app_usage_page_total() {
            let code = app(r"C:\code.exe", "code");
            let chrome = app(r"C:\chrome.exe", "chrome");
            let saved = [PersistedApp { app: code, ms: 60 * 60_000 }, PersistedApp { app: chrome, ms: 45 * 60_000 }];
            let today = today_so_far(DAY0, OFF, 0, 0, &saved, &[]);
            let per_app_sum: i64 = today.apps.iter().map(|a| a.ms).sum();
            assert_eq!(today.app_ms, per_app_sum);
            assert_eq!(today.app_ms, 105 * 60_000); // 60 + 45, exact
        }
    }
}
