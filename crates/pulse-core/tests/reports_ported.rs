//! The tests of Pulse 2.6.0 that an earlier step ports (`spec/checklist.md`). Each test keeps the numbers of the
//! old test; the old name is in the doc comment. The old tests ran on a data file with `DateTime.Today`; here the
//! rows are plain values and "today" is the day 2026-12-13.
//!
//! 30 rows: ReportServiceTests (8), AppUsageMetricsTests (2), TimeFormatHelperTests (2), WeekNavigationHelperTests (1),
//! AppNameServiceTests (3), CategoryRuleServiceTests (7), GoalServiceTests (7).

mod reports_common;

mod reports {
    mod report_service {
        use crate::reports_common::*;
        use pulse_core::live::combine_today_active_time;
        use pulse_core::reports::calendar::{day_of_week_dotnet, week_end, week_start};
        use pulse_core::reports::{daily_trend, focus_vs_leisure, top_apps, week_report, CategoryLookup, TodayScreen};
        use pulse_types::model::Category;

        /// Old: `GetWeekStart_ReturnsMonday`. January 31, 2026 is a Saturday.
        #[test]
        fn get_week_start_returns_monday() {
            let date = d(2026, 1, 31);
            assert_eq!(day_of_week_dotnet(date), 6, "2026-01-31 is a Saturday");
            let start = week_start(date);
            assert_eq!(day_of_week_dotnet(start), 1, "the start is a Monday");
            assert!(start <= date);
            assert!((date - start) < 7);
        }

        /// Old: `GetWeekEnd_ReturnsSunday`.
        #[test]
        fn get_week_end_returns_sunday() {
            let date = d(2026, 1, 31);
            let end = week_end(date);
            assert_eq!(day_of_week_dotnet(end), 0, "the end is a Sunday");
            assert!(end >= date);
        }

        /// Old: `GetWeekStart_MondayIsItself`. 2026-01-26 is a Monday.
        #[test]
        fn get_week_start_monday_is_itself() {
            let monday = d(2026, 1, 26);
            assert_eq!(day_of_week_dotnet(monday), 1);
            assert_eq!(week_start(monday), monday);
        }

        /// Old: `GetDailyScreenTimeTrend_ReturnsCorrectDayCount`. Seven days from `today - 6` to today.
        #[test]
        fn get_daily_screen_time_trend_returns_correct_day_count() {
            let end = d(2026, 12, 13);
            let start = end - 6;
            let trend = daily_trend(&[], start, end, None);
            assert_eq!(trend.len(), 7);
            assert_eq!(trend[0].day, start);
            assert_eq!(trend[6].day, end);
        }

        /// Old: `GetFocusVsLeisureTime_AttributesByCategory_DespitePathVsProcessNameKeys`. The category rows carry the
        /// process names `devenv` and `vlc`; the sessions carry full paths.
        #[test]
        fn get_focus_vs_leisure_time_attributes_by_category_despite_path_vs_process_name_keys() {
            let week_start = d(2020, 6, 1);
            let week_end = week_start + 6;
            let categories =
                CategoryLookup::new(&[cat("devenv", Category::Work), cat("vlc", Category::Entertainment)]);
            let rows = [
                app(week_start, r"C:\VS\Common7\IDE\devenv.exe", "devenv", 60 * 60), // 1h work
                app(week_start, r"C:\Program Files\VideoLAN\VLC\vlc.exe", "vlc", 30 * 60), // 30m leisure
            ];
            let result = focus_vs_leisure(&rows, week_start, week_end, &categories);
            // The old test checks the minutes to one decimal; the values are exact here.
            assert_eq!(result.work_ms, 60 * 60_000);
            assert_eq!(result.entertainment_ms, 30 * 60_000);
            assert_eq!(result.other_ms, 0);
        }

        /// Old: `GetTopAppsForPeriod_AssignsCategory_NotUncategorized`.
        #[test]
        fn get_top_apps_for_period_assigns_category_not_uncategorized() {
            let week_start = d(2020, 9, 7);
            let week_end = week_start + 6;
            let categories = CategoryLookup::new(&[cat("photoshop", Category::Work)]);
            let rows = [app(week_start + 1, r"C:\Adobe\photoshop.exe", "photoshop", 45 * 60)];
            let apps = top_apps(&rows, week_start, week_end, &categories, 10);
            let photoshop = apps.iter().find(|a| a.path == r"C:\Adobe\photoshop.exe").expect("photoshop is in the list");
            assert_eq!(photoshop.category, Category::Work);
        }

        /// Old: `ReportTodayScreenBucket_EqualsLiveTodayActiveTime`. The saved row of today holds 7200 s; there is no
        /// live source, so the live value is the saved one.
        #[test]
        fn report_today_screen_bucket_equals_live_today_active_time() {
            let today = d(2026, 12, 13);
            let rows = [totals(today, 7200)];
            let live = combine_today_active_time(None, rows[0].screen_ms);
            let trend = daily_trend(&rows, today, today, Some(TodayScreen { day: today, live_ms: None }));
            assert_eq!(trend.len(), 1);
            assert_eq!(trend[0].day, today);
            assert_eq!(live / 1000, trend[0].seconds);
            assert_eq!(trend[0].seconds, 7200);
        }

        /// Old: `CurrentWeekComparison_EqualsWeeklyTrendTotal`. Today holds 5432 s.
        #[test]
        fn current_week_comparison_equals_weekly_trend_total() {
            let today = d(2026, 12, 10);
            let rows = [totals(today, 5432)];
            let screen = Some(TodayScreen { day: today, live_ms: None });
            let start = week_start(today);
            let trend_total: i64 = daily_trend(&rows, start, start + 6, screen).iter().map(|d| d.seconds).sum();
            let comparison = week_report(start, &rows, screen);
            assert_eq!(trend_total, 5432);
            assert_eq!(i64::from(comparison.result.total_seconds), trend_total);
        }
    }

    mod app_usage_metrics {
        use pulse_core::reports::metrics::{calculate, AppSpan};

        const MIN: i64 = 60_000;
        // 2026-07-31 09:00:00 as a plain number of ms; only the differences matter.
        const START: i64 = 1_785_488_400_000;

        /// The old helper: `ExecutablePath = $@"C:\\{app}.exe"` (two backslashes).
        fn session(app: &str, start: i64, end: i64) -> AppSpan {
            AppSpan { executable_path: format!(r"C:\\{app}.exe"), app_name: app.to_string(), start_ms: start, end_ms: end }
        }

        /// Old: `PeriodicChunksForSameApp_AreOneFocusStretch`.
        #[test]
        fn periodic_chunks_for_same_app_are_one_focus_stretch() {
            let sessions = [
                session("code", START, START + 5 * MIN),
                session("code", START + 5 * MIN, START + 10 * MIN),
                session("code", START + 10 * MIN, START + 15 * MIN),
            ];
            let result = calculate(&sessions, None, START + 15 * MIN);
            assert_eq!(result.switch_count, 0);
            assert_eq!(result.average_focus_seconds, 15.0 * 60.0);
            assert_eq!(result.longest_focus_ms, 15 * MIN);
        }

        /// Old: `DifferentApps_CountOnlyRealTransitions`.
        #[test]
        fn different_apps_count_only_real_transitions() {
            let sessions = [
                session("code", START, START + 5 * MIN),
                session("code", START + 5 * MIN, START + 10 * MIN),
                session("chrome", START + 10 * MIN, START + 14 * MIN),
            ];
            let result = calculate(&sessions, None, START + 14 * MIN);
            assert_eq!(result.switch_count, 1);
            assert_eq!(result.average_focus_seconds, 7.0 * 60.0);
            assert_eq!(result.longest_focus_ms, 10 * MIN);
        }
    }

    mod time_format_helper {
        use pulse_core::reports::format::format_focus_metric;

        /// Old: `FormatFocusMetric_SubMinuteDuration_RetainsSeconds`. Rows: 0 -> "0s", 20 -> "20s", 59.6 -> "60s".
        #[test]
        fn format_focus_metric_sub_minute_duration_retains_seconds() {
            for (ms, expected) in [(0, "0s"), (20_000, "20s"), (59_600, "60s")] {
                assert_eq!(format_focus_metric(ms), expected, "{ms} ms");
            }
        }

        /// Old: `FormatFocusMetric_AtLeastOneMinute_UsesCompactFormat`.
        #[test]
        fn format_focus_metric_at_least_one_minute_uses_compact_format() {
            assert_eq!(format_focus_metric(60_000), "1m");
        }
    }

    mod week_navigation_helper {
        use crate::reports_common::*;
        use pulse_core::reports::calendar::{day_of_week_dotnet, week_start};
        use pulse_core::time::civil_from_days;

        /// Old: `StartOfWeek_UsesMonday`. Rows: 2026-07-27 -> 27, 2026-07-31 -> 27, 2026-08-02 -> 27, 2026-08-03 -> 3.
        #[test]
        fn start_of_week_uses_monday() {
            for (y, m, day, expected_day) in [(2026, 7, 27, 27), (2026, 7, 31, 27), (2026, 8, 2, 27), (2026, 8, 3, 3)] {
                let start = week_start(d(y, m, day));
                assert_eq!(day_of_week_dotnet(start), 1, "{y}-{m}-{day}: a Monday");
                assert_eq!(civil_from_days(start).2, expected_day, "{y}-{m}-{day}");
            }
        }
    }

    mod app_name_service {
        use pulse_core::reports::names::display_name;

        /// Old: `GetDisplayName_KnownApps_ReturnCuratedName`. Rows: chrome, chrome.exe, Code, vlc.
        #[test]
        fn get_display_name_known_apps_return_curated_name() {
            for (process, expected) in
                [("chrome", "Google Chrome"), ("chrome.exe", "Google Chrome"), ("Code", "VS Code"), ("vlc", "VLC Player")]
            {
                assert_eq!(display_name(process), expected, "{process}");
            }
        }

        /// Old: `GetDisplayName_Empty_ReturnsUnknown`.
        #[test]
        fn get_display_name_empty_returns_unknown() {
            assert_eq!(display_name(""), "Unknown");
        }

        /// Old: `GetDisplayName_UnknownProcess_PrettifiesCamelCase`. Not in the dictionary and no path.
        #[test]
        fn get_display_name_unknown_process_prettifies_camel_case() {
            assert_eq!(display_name("myCoolApp"), "My Cool App");
        }
    }

    mod category_rule_service {
        use crate::reports_common::*;
        use pulse_core::reports::{apply_rules_to_uncategorized, suggested_category};
        use pulse_types::model::{Category, CategorySource};

        /// Old: `TryGetSuggestedCategory_ReturnsExpectedCategory_ForKnownApps`. Rows: devenv Work, spotify Entertainment.
        #[test]
        fn try_get_suggested_category_returns_expected_category_for_known_apps() {
            for (key, expected) in [("devenv", Category::Work), ("spotify", Category::Entertainment)] {
                assert_eq!(suggested_category(key), Some(expected), "{key}");
            }
        }

        /// Old: `TryGetSuggestedCategory_ReturnsFalse_ForUnmappedApps`. Rows: chrome, msedge, firefox, an unknown tool.
        #[test]
        fn try_get_suggested_category_returns_false_for_unmapped_apps() {
            for key in ["chrome", "msedge", "firefox", "some_random_unknown_tool"] {
                assert_eq!(suggested_category(key), None, "{key}");
            }
        }

        /// Old: `ApplyRulesToUncategorized_InsertsAutoSuggestedRow_ForRecentlySeenKnownApp`. devenv, one day ago, 45 min.
        #[test]
        fn apply_rules_to_uncategorized_inserts_auto_suggested_row_for_recently_seen_known_app() {
            let today = d(2026, 12, 13);
            let rows = [app(today - 1, r"C:\VS\Common7\IDE\devenv.exe", "devenv", 45 * 60)];
            let out = apply_rules_to_uncategorized(today, &rows, &[]);
            assert_eq!(out.len(), 1);
            assert_eq!(out[0].key, "devenv");
            assert_eq!(out[0].category, Category::Work);
            assert_eq!(out[0].source, CategorySource::AutoSuggested);
            assert_eq!(out[0].path, r"C:\VS\Common7\IDE\devenv.exe");
        }

        /// Old: `ApplyRulesToUncategorized_NeverOverwritesAnExistingManualRow`. The person set devenv to Entertainment
        /// before the backfill ran: the backfill gives nothing for devenv, so the manual row stays as it is.
        #[test]
        fn apply_rules_to_uncategorized_never_overwrites_an_existing_manual_row() {
            let today = d(2026, 12, 13);
            let rows = [app(today - 1, r"C:\VS\Common7\IDE\devenv.exe", "devenv", 45 * 60)];
            let out = apply_rules_to_uncategorized(today, &rows, &["devenv"]);
            assert!(out.is_empty(), "{out:?}");
        }

        /// Old: `ApplyRulesToUncategorized_IsIdempotent_SecondRunChangesNothing`. spotify, two days ago, 30 min.
        #[test]
        fn apply_rules_to_uncategorized_is_idempotent_second_run_changes_nothing() {
            let today = d(2026, 12, 13);
            let rows = [app(today - 2, r"C:\Users\test\AppData\Roaming\Spotify\Spotify.exe", "spotify", 30 * 60)];
            let first = apply_rules_to_uncategorized(today, &rows, &[]);
            assert_eq!(first.len(), 1);
            assert_eq!(first[0].category, Category::Entertainment);
            // The caller stores the row; the second run then finds it and gives nothing.
            let stored: Vec<&str> = first.iter().map(|s| s.key.as_str()).collect();
            let second = apply_rules_to_uncategorized(today, &rows, &stored);
            assert!(second.is_empty(), "{second:?}");
        }

        /// Old: `ApplyRulesToUncategorized_IgnoresAppsOutsideTheLookbackWindow`. devenv 90 days ago: nothing.
        #[test]
        fn apply_rules_to_uncategorized_ignores_apps_outside_the_lookback_window() {
            let today = d(2026, 12, 13);
            let rows = [app(today - 90, r"C:\VS\Common7\IDE\devenv.exe", "devenv", 45 * 60)];
            assert!(apply_rules_to_uncategorized(today, &rows, &[]).is_empty());
        }

        /// Old: `ApplyRulesToUncategorized_IgnoresAppsNotInTheRuleMap`.
        #[test]
        fn apply_rules_to_uncategorized_ignores_apps_not_in_the_rule_map() {
            let today = d(2026, 12, 13);
            let rows = [app(today - 1, r"C:\Tools\some_random_unknown_tool.exe", "some_random_unknown_tool", 20 * 60)];
            assert!(apply_rules_to_uncategorized(today, &rows, &[]).is_empty());
        }
    }

    mod goal_service {
        use pulse_core::reports::goal::{
            goal_progress, is_over_goal, parse_goal_setting, set_goal, time_remaining_ms,
        };

        const MIN: i64 = 60_000;

        /// Old: `SetAndGetDailyGoal_RoundTrips`. The goal is saved as text and read back.
        #[test]
        fn set_and_get_daily_goal_round_trips() {
            let stored = set_goal(Some(120)).map(|m| m.to_string());
            assert_eq!(stored.as_deref(), Some("120"));
            assert_eq!(parse_goal_setting(stored.as_deref()), Some(120));
        }

        /// Old: `ClearGoal_ReturnsNull`. Set 60, then clear: nothing is stored.
        #[test]
        fn clear_goal_returns_null() {
            assert_eq!(set_goal(Some(60)), Some(60));
            let cleared = set_goal(None);
            assert_eq!(cleared, None);
            assert_eq!(parse_goal_setting(cleared.map(|m| m.to_string()).as_deref()), None);
        }

        /// Old: `SetGoal_ClampsToBounds`. 0 gives no goal; 2000 is cut to 1440.
        #[test]
        fn set_goal_clamps_to_bounds() {
            assert_eq!(set_goal(Some(0)), None);
            assert_eq!(set_goal(Some(2000)), Some(1440));
        }

        /// Old: `GetGoalProgress_ReturnsCorrectRatio`. Goal 60 minutes: 30 -> 0.5, 60 -> 1.0, 90 -> 1.5.
        #[test]
        fn get_goal_progress_returns_correct_ratio() {
            assert_eq!(goal_progress(Some(60), 30 * MIN), 0.5);
            assert_eq!(goal_progress(Some(60), 60 * MIN), 1.0);
            assert_eq!(goal_progress(Some(60), 90 * MIN), 1.5);
        }

        /// Old: `IsOverGoal_ReturnsTrueWhenExceeded`.
        #[test]
        fn is_over_goal_returns_true_when_exceeded() {
            assert!(!is_over_goal(Some(60), 30 * MIN));
            assert!(!is_over_goal(Some(60), 59 * MIN));
            assert!(is_over_goal(Some(60), 61 * MIN));
        }

        /// Old: `GetTimeRemaining_ReturnsCorrectValue`. 30 minutes left; over the goal it is negative.
        #[test]
        fn get_time_remaining_returns_correct_value() {
            assert_eq!(time_remaining_ms(Some(60), 30 * MIN), Some(30 * MIN));
            let over = time_remaining_ms(Some(60), 90 * MIN).expect("a goal is set");
            assert!(over < 0);
            assert_eq!(over, -30 * MIN);
        }

        /// Old: `NoGoal_ProgressIsZero`.
        #[test]
        fn no_goal_progress_is_zero() {
            assert_eq!(goal_progress(None, 30 * MIN), 0.0);
            assert!(!is_over_goal(None, 30 * MIN));
            assert_eq!(time_remaining_ms(None, 30 * MIN), None);
        }
    }
}
