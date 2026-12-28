//! The facts card of the main screen: breaks taken, app switches, average and longest focus. The rules are
//! those of 2.6.0 (`ScreenViewModel.UpdateQuickStats` for the breaks, `AppUsageMetrics.Calculate` for the rest; the old
//! tests of `AppUsageMetrics` are in `reports_ported.rs`, and their expected values are used again here through
//! `today_facts`).

mod facts {
    use pulse_core::reports::metrics::{breaks_taken, screen_sessions, AppSpan};
    use pulse_core::reports::today_facts;

    const MIN: i64 = 60_000;
    const START: i64 = 1_785_488_400_000;

    fn app(name: &str, from: i64, to: i64) -> AppSpan {
        AppSpan { executable_path: format!(r"C:\{name}.exe"), app_name: name.to_string(), start_ms: START + from * MIN, end_ms: START + to * MIN }
    }

    fn screen(from: i64, to: i64) -> (i64, i64) {
        (START + from * MIN, START + to * MIN)
    }

    /// 2.x: a gap of 15 minutes or more between two sessions is a break (`gap >= 15`).
    #[test]
    fn a_gap_of_15_minutes_is_a_break_and_14_is_not() {
        assert_eq!(breaks_taken(&[screen(0, 10), screen(25, 40)]), 1);
        assert_eq!(breaks_taken(&[screen(0, 10), screen(24, 40)]), 0);
        assert_eq!(breaks_taken(&[screen(0, 10), screen(10, 40)]), 0);
    }

    #[test]
    fn breaks_count_each_gap_and_take_the_rows_in_order_of_start() {
        // Given out of order; sorted by start: 0-10, 30-40, 60-70: two gaps of 20 minutes.
        assert_eq!(breaks_taken(&[screen(60, 70), screen(0, 10), screen(30, 40)]), 2);
        assert_eq!(breaks_taken(&[]), 0);
        assert_eq!(breaks_taken(&[screen(0, 10)]), 0);
    }

    /// 2.x measures a gap from the end of the row before (start plus duration), not from the latest end so far.
    #[test]
    fn the_gap_is_measured_from_the_end_of_the_row_before() {
        // Row 2 lies inside row 1 and ends early: the gap to row 3 is 20 minutes from row 2's end.
        assert_eq!(breaks_taken(&[screen(0, 60), screen(10, 20), screen(40, 50)]), 1);
    }

    /// Old: `PeriodicChunksForSameApp_AreOneFocusStretch`.
    #[test]
    fn periodic_chunks_are_one_stretch_in_the_facts() {
        let apps = [app("code", 0, 5), app("code", 5, 10), app("code", 10, 15)];
        let f = today_facts(&[screen(0, 15)], &apps);
        assert_eq!(f.app_switches, 0);
        assert_eq!(f.average_focus_seconds, 900.0);
        assert_eq!(f.longest_focus_seconds, 900);
        assert_eq!(f.breaks_taken, 0);
    }

    /// Old: `DifferentApps_CountOnlyRealTransitions`.
    #[test]
    fn different_apps_count_only_real_transitions_in_the_facts() {
        let apps = [app("code", 0, 5), app("code", 5, 10), app("chrome", 10, 14)];
        let f = today_facts(&[screen(0, 14)], &apps);
        assert_eq!(f.app_switches, 1);
        assert_eq!(f.average_focus_seconds, 420.0);
        assert_eq!(f.longest_focus_seconds, 600);
    }

    /// 2.x `UpdateQuickStats`: rows less than 5 minutes apart are one session; the length is the active time, not the gaps.
    #[test]
    fn rows_less_than_5_minutes_apart_are_one_session() {
        let ms = |m: i64| m * MIN;
        // 0-10 and 14-20 (gap 4): one session of 16 minutes of use. 40-50 (gap 20): a second one.
        assert_eq!(screen_sessions(&[screen(0, 10), screen(14, 20), screen(40, 50)]), (2, ms(16)));
        // A gap of exactly 5 minutes splits (2.x `gap < 5`).
        assert_eq!(screen_sessions(&[screen(0, 10), screen(15, 20)]), (2, ms(10)));
        assert_eq!(screen_sessions(&[screen(0, 10), screen(14, 20)]).0, 1);
        // Out of order, and a row that ends at its start is left out.
        assert_eq!(screen_sessions(&[screen(40, 50), screen(0, 10), screen(12, 12)]), (2, ms(10)));
        assert_eq!(screen_sessions(&[]), (0, 0));
    }

    #[test]
    fn the_facts_hold_the_sessions_and_the_longest_in_whole_seconds() {
        let f = today_facts(&[screen(0, 10), screen(10, 20), screen(60, 65)], &[]);
        assert_eq!((f.screen_sessions, f.longest_session_seconds), (2, 1200));
    }

    #[test]
    fn a_day_with_no_rows_gives_zero() {
        let f = today_facts(&[], &[]);
        assert_eq!((f.breaks_taken, f.app_switches, f.average_focus_seconds, f.longest_focus_seconds), (0, 0, 0.0, 0));
    }

    #[test]
    fn the_longest_stretch_is_cut_to_whole_seconds() {
        let a = AppSpan { executable_path: r"C:\code.exe".into(), app_name: "code".into(), start_ms: START, end_ms: START + 90_999 };
        assert_eq!(today_facts(&[], &[a]).longest_focus_seconds, 90);
    }
}
