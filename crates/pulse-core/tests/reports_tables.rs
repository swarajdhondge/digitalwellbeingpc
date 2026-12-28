//! Table tests of the reports: one test for each report, at least 10 hand-worked cases each. The
//! numbers are worked out by hand from the rules of 2.x (the project notes section 7) and written next to the
//! case. A case that holds a 2.x quirk says so. A case that differs from 2.x because of plan table A says which line.

mod reports_common;

mod reports {
    mod tables {
        use crate::reports_common::*;
        use pulse_core::reports::goal::{
            goal_progress, goal_text, goal_view, is_over_goal, parse_goal_setting, set_goal, time_remaining_ms,
        };
        use pulse_core::reports::metrics::{calculate, AppFocusMetrics, AppSpan, LiveSpan};
        use pulse_core::reports::{
            apply_rules_to_uncategorized, daily_trend, focus_vs_leisure, range_report, today_app_entries,
            today_sound_totals, top_apps, usage_apps, usage_today, week_change_line, week_report, AppDay,
            CategoryLookup, DayTotals, LiveSound, TodayScreen, WeekChangeLine,
        };
        use pulse_types::model::{Category, Stamp};

        // ---------------------------------------------------------------------------------------------
        // The week (usage.week)
        // ---------------------------------------------------------------------------------------------

        struct WeekCase {
            name: &'static str,
            date: i64,
            rows: Vec<DayTotals>,
            today: Option<TodayScreen>,
            start: &'static str,
            end: &'static str,
            days: [i64; 7],
            total: u32,
            average: f64,
            last: u32,
            change: f64,
            improved: bool,
            focus: (u32, u32),
            last_focus: (u32, u32),
        }

        fn week_rows(monday: i64, values: [i64; 7]) -> Vec<DayTotals> {
            values.iter().enumerate().filter(|(_, v)| **v != 0).map(|(i, v)| totals(monday + i as i64, *v)).collect()
        }

        #[test]
        fn week_report_table() {
            let m = d(2026, 12, 7); // a Monday
            let plain = [18000, 21600, 19800, 25200, 16200, 19800, 5400];
            let mut plain_rows = week_rows(m, plain);
            plain_rows.push(totals(m - 3, 120_000)); // last Friday
            let m_jun = d(2026, 6, 29);
            let mut jun_rows = week_rows(m_jun, [100, 200, 300, 400, 500, 600, 700]);
            jun_rows.push(totals(d(2026, 6, 22), 1200));
            jun_rows.push(totals(d(2026, 6, 28), 800));
            let m_dec = d(2026, 12, 28);
            let mut dec_rows = week_rows(m_dec, [3600, 0, 7200, 0, 1800, 0, 900]);
            dec_rows.push(totals(d(2026, 12, 27), 13_500));
            let m_leap = d(2024, 2, 26);
            let thu = m + 3; // 2026-12-10
            let mut focus_rows = vec![totals(m, 1000)];
            focus_rows[0].focus_n = 2;
            focus_rows[0].focus_ms = 3_000_000;
            let mut f2 = totals(m + 3, 0);
            f2.focus_n = 1;
            f2.focus_ms = 1_500_500;
            let mut f3 = totals(m - 4, 0);
            f3.focus_n = 4;
            f3.focus_ms = 6_000_999;
            let mut f4 = totals(m - 8, 0);
            f4.focus_n = 9;
            f4.focus_ms = 99_000_000;
            let mut f5 = totals(m + 8, 0);
            f5.focus_n = 7;
            f5.focus_ms = 77_000_000;
            focus_rows.extend([f2, f3, f4, f5]);

            let cases = vec![
                WeekCase { // 5 percent more than last week: (126000 - 120000) / 120000 * 100
                    name: "plain week", date: m + 2, rows: plain_rows.clone(), today: None,
                    start: "2026-12-07", end: "2026-12-13", days: plain, total: 126_000, average: 18_000.0,
                    last: 120_000, change: 5.0, improved: false, focus: (0, 0), last_focus: (0, 0),
                },
                WeekCase { // the date may be the Sunday
                    name: "date is the Sunday", date: m + 6, rows: plain_rows.clone(), today: None,
                    start: "2026-12-07", end: "2026-12-13", days: plain, total: 126_000, average: 18_000.0,
                    last: 120_000, change: 5.0, improved: false, focus: (0, 0), last_focus: (0, 0),
                },
                WeekCase { //... or the Monday
                    name: "date is the Monday", date: m, rows: plain_rows.clone(), today: None,
                    start: "2026-12-07", end: "2026-12-13", days: plain, total: 126_000, average: 18_000.0,
                    last: 120_000, change: 5.0, improved: false, focus: (0, 0), last_focus: (0, 0),
                },
                WeekCase { // 2800 against 2000: (2800 - 2000) / 2000 * 100 = 40
                    name: "week over a month end", date: d(2026, 7, 2), rows: jun_rows, today: None,
                    start: "2026-06-29", end: "2026-07-05", days: [100, 200, 300, 400, 500, 600, 700], total: 2800,
                    average: 400.0, last: 2000, change: 40.0, improved: false, focus: (0, 0), last_focus: (0, 0),
                },
                WeekCase { // Dec 28 to Jan 3; 13500 against 13500: no change
                    name: "week over a year end with missing days", date: d(2027, 1, 1), rows: dec_rows, today: None,
                    start: "2026-12-28", end: "2027-01-03", days: [3600, 0, 7200, 0, 1800, 0, 900], total: 13_500,
                    average: 13_500.0 / 7.0, last: 13_500, change: 0.0, improved: false, focus: (0, 0), last_focus: (0, 0),
                },
                WeekCase { // Feb 29 is in the week; no last week, so the change is 0
                    name: "week with a leap day", date: d(2024, 2, 29), rows: week_rows(m_leap, [10; 7]), today: None,
                    start: "2024-02-26", end: "2024-03-03", days: [10; 7], total: 70, average: 10.0, last: 0,
                    change: 0.0, improved: false, focus: (0, 0), last_focus: (0, 0),
                },
                WeekCase { // the average is the total over 7 also when only one day has data
                    name: "one day only", date: m, rows: vec![totals(m + 2, 3600)], today: None,
                    start: "2026-12-07", end: "2026-12-13", days: [0, 0, 3600, 0, 0, 0, 0], total: 3600,
                    average: 3600.0 / 7.0, last: 0, change: 0.0, improved: false, focus: (0, 0), last_focus: (0, 0),
                },
                WeekCase {
                    name: "no data", date: m, rows: vec![], today: None,
                    start: "2026-12-07", end: "2026-12-13", days: [0; 7], total: 0, average: 0.0, last: 0,
                    change: 0.0, improved: false, focus: (0, 0), last_focus: (0, 0),
                },
                WeekCase { // 3600 against 7200: (3600 - 7200) / 7200 * 100 = -50
                    name: "less than last week", date: m, rows: vec![totals(m, 3600), totals(m - 6, 7200)], today: None,
                    start: "2026-12-07", end: "2026-12-13", days: [3600, 0, 0, 0, 0, 0, 0], total: 3600,
                    average: 3600.0 / 7.0, last: 7200, change: -50.0, improved: true, focus: (0, 0), last_focus: (0, 0),
                },
                WeekCase { // 7200 against 3600: +100
                    name: "more than last week", date: m, rows: vec![totals(m, 7200), totals(m - 1, 3600)], today: None,
                    start: "2026-12-07", end: "2026-12-13", days: [7200, 0, 0, 0, 0, 0, 0], total: 7200,
                    average: 7200.0 / 7.0, last: 3600, change: 100.0, improved: false, focus: (0, 0), last_focus: (0, 0),
                },
                WeekCase { // same time: not improved (improved means strictly less)
                    name: "same as last week", date: m, rows: vec![totals(m, 5000), totals(m - 7, 5000)], today: None,
                    start: "2026-12-07", end: "2026-12-13", days: [5000, 0, 0, 0, 0, 0, 0], total: 5000,
                    average: 5000.0 / 7.0, last: 5000, change: 0.0, improved: false, focus: (0, 0), last_focus: (0, 0),
                },
                WeekCase { // nothing last week: the change is 0, not infinite (the old rule for 0)
                    name: "nothing last week", date: m, rows: vec![totals(m + 1, 100)], today: None,
                    start: "2026-12-07", end: "2026-12-13", days: [0, 100, 0, 0, 0, 0, 0], total: 100,
                    average: 100.0 / 7.0, last: 0, change: 0.0, improved: false, focus: (0, 0), last_focus: (0, 0),
                },
                WeekCase { // each day is cut to whole seconds first: 3599 + 3599 = 7198 (not 7199 of 7 199 998 ms)
                    name: "each day is cut to whole seconds", date: m,
                    rows: vec![totals_ms(m, 3_599_999), totals_ms(m + 1, 3_599_999)], today: None,
                    start: "2026-12-07", end: "2026-12-13", days: [3599, 3599, 0, 0, 0, 0, 0], total: 7198,
                    average: 7198.0 / 7.0, last: 0, change: 0.0, improved: false, focus: (0, 0), last_focus: (0, 0),
                },
                WeekCase { //: a second row of one day counts nowhere. 2.x: this week 1000 as well
                    // (the trend takes the first row), but last week 2000 + 3000 = 5000 (change -80 percent).
                    name: "two rows for a day (A11)", date: m,
                    rows: vec![totals(m, 1000), totals(m, 5000), totals(m - 6, 2000), totals(m - 6, 3000)], today: None,
                    start: "2026-12-07", end: "2026-12-13", days: [1000, 0, 0, 0, 0, 0, 0], total: 1000,
                    average: 1000.0 / 7.0, last: 2000, change: -50.0, improved: true, focus: (0, 0), last_focus: (0, 0),
                },
                WeekCase { // today is Thursday: the live value 5000.5 s is cut to 5000 and replaces the saved 1000
                    name: "today is live", date: thu,
                    rows: vec![totals(m, 100), totals(m + 1, 100), totals(m + 2, 100), totals(thu, 1000)],
                    today: Some(TodayScreen { day: thu, live_ms: Some(5_000_500) }),
                    start: "2026-12-07", end: "2026-12-13", days: [100, 100, 100, 5000, 0, 0, 0], total: 5300,
                    average: 5300.0 / 7.0, last: 0, change: 0.0, improved: false, focus: (0, 0), last_focus: (0, 0),
                },
                WeekCase { // with no live source the saved row of today stays
                    name: "today with no live source", date: thu,
                    rows: vec![totals(m, 100), totals(m + 1, 100), totals(m + 2, 100), totals(thu, 1000)],
                    today: Some(TodayScreen { day: thu, live_ms: None }),
                    start: "2026-12-07", end: "2026-12-13", days: [100, 100, 100, 1000, 0, 0, 0], total: 1300,
                    average: 1300.0 / 7.0, last: 0, change: 0.0, improved: false, focus: (0, 0), last_focus: (0, 0),
                },
                WeekCase { // the live value counts also when today has no saved row yet: 60.999 s is 60
                    name: "today is live with no saved row", date: m + 1,
                    rows: vec![totals(m, 100)],
                    today: Some(TodayScreen { day: m + 1, live_ms: Some(60_999) }),
                    start: "2026-12-07", end: "2026-12-13", days: [100, 60, 0, 0, 0, 0, 0], total: 160,
                    average: 160.0 / 7.0, last: 0, change: 0.0, improved: false, focus: (0, 0), last_focus: (0, 0),
                },
                WeekCase { // this week: 2 + 1 sessions, 3 000 000 + 1 500 500 ms = 4500 s; last week 4 sessions,
                    // 6 000 999 ms = 6000 s; the sessions two weeks ago and next week do not count
                    name: "focus sessions", date: m, rows: focus_rows, today: None,
                    start: "2026-12-07", end: "2026-12-13", days: [1000, 0, 0, 0, 0, 0, 0], total: 1000,
                    average: 1000.0 / 7.0, last: 0, change: 0.0, improved: false, focus: (3, 4500), last_focus: (4, 6000),
                },
            ];
            assert!(cases.len() >= 10);
            for c in cases {
                let report = week_report(c.date, &c.rows, c.today);
                let r = &report.result;
                let days: Vec<i64> = r.days.iter().map(|x| i64::from(x.screen_seconds)).collect();
                assert_eq!(r.week_start.as_str(), c.start, "{}: week start", c.name);
                assert_eq!(r.week_end.as_str(), c.end, "{}: week end", c.name);
                assert_eq!(days, c.days.to_vec(), "{}: the 7 days", c.name);
                assert_eq!(r.days.len(), 7, "{}: always 7 days", c.name);
                assert_eq!(r.days[0].day.as_str(), c.start, "{}: Monday first", c.name);
                assert_eq!(r.days[6].day.as_str(), c.end, "{}: Sunday last", c.name);
                assert_eq!(r.total_seconds, c.total, "{}: total", c.name);
                assert!(close(r.average_seconds, c.average), "{}: average {} vs {}", c.name, r.average_seconds, c.average);
                assert_eq!(r.average_seconds, f64::from(r.total_seconds) / 7.0, "{}: average is total / 7", c.name);
                assert_eq!(r.last_week_seconds, c.last, "{}: last week", c.name);
                assert!(close(r.change_percent, c.change), "{}: change {} vs {}", c.name, r.change_percent, c.change);
                assert_eq!(r.improved, c.improved, "{}: improved", c.name);
                assert_eq!((r.focus_sessions_completed, r.focus_seconds), c.focus, "{}: focus", c.name);
                assert_eq!(
                    (report.last_week_focus_sessions, report.last_week_focus_seconds),
                    c.last_focus,
                    "{}: last week focus",
                    c.name
                );
            }
        }

        // ---------------------------------------------------------------------------------------------
        // The trend and the range (usage.range)
        // ---------------------------------------------------------------------------------------------

        #[test]
        fn range_report_table() {
            let today = d(2026, 12, 13);
            let leap_days: Vec<DayTotals> = (0..366).map(|i| totals(d(2024, 1, 1) + i, 1)).collect();
            #[rustfmt::skip]
            let cases: Vec<(&str, i64, i64, Vec<DayTotals>, Option<TodayScreen>, Vec<i64>)> = vec![
                ("one day", today, today, vec![totals(today, 100)], None, vec![100]),
                ("over a month end", d(2026, 1, 30), d(2026, 2, 2),
                    vec![totals(d(2026, 1, 31), 50), totals(d(2026, 2, 1), 70)], None, vec![0, 50, 70, 0]),
                ("over a year end", d(2026, 12, 30), d(2027, 1, 2),
                    vec![totals(d(2026, 12, 31), 1), totals(d(2027, 1, 1), 2)], None, vec![0, 1, 2, 0]),
                ("over a leap day", d(2024, 2, 28), d(2024, 3, 1), vec![totals(d(2024, 2, 29), 9)], None, vec![0, 9, 0]),
                ("missing days count 0", today - 2, today, vec![], None, vec![0, 0, 0]),
                ("from after to is empty", today, today - 1, vec![totals(today, 5)], None, vec![]),
                ("today is the live value", today - 1, today,
                    vec![totals(today - 1, 100), totals(today, 200)],
                    Some(TodayScreen { day: today, live_ms: Some(300_999) }), vec![100, 300]),
                ("live value of a day outside the range is not used", today - 3, today - 1,
                    vec![totals(today - 1, 7)],
                    Some(TodayScreen { day: today, live_ms: Some(999_999) }), vec![0, 0, 7]),
                ("no live source: the saved row of today", today, today, vec![totals(today, 42)],
                    Some(TodayScreen { day: today, live_ms: None }), vec![42]),
                ("two rows for a day: the first wins", today, today, vec![totals(today, 10), totals(today, 99)], None, vec![10]),
                ("a day is cut to whole seconds", today - 1, today,
                    vec![totals_ms(today - 1, 1999), totals_ms(today, 999)], None, vec![1, 0]),
                ("a leap year has 366 days", d(2024, 1, 1), d(2024, 12, 31), leap_days, None, vec![1; 366]),
            ];
            assert!(cases.len() >= 10);
            for (name, from, to, rows, screen, expected) in cases {
                let trend = daily_trend(&rows, from, to, screen);
                let seconds: Vec<i64> = trend.iter().map(|d| d.seconds).collect();
                assert_eq!(seconds, expected, "{name}");
                for (i, day) in trend.iter().enumerate() {
                    assert_eq!(day.day, from + i as i64, "{name}: days run in order");
                    assert_eq!(day.hours, day.seconds as f64 / 3600.0, "{name}: hours");
                }
                let result = range_report(&rows, from, to, screen);
                assert_eq!(result.days.len(), expected.len(), "{name}");
                assert_eq!(result.total_seconds, expected.iter().sum::<i64>() as u64, "{name}: total");
                if !expected.is_empty() {
                    assert_eq!(result.days[0].day.as_str(), pulse_core::time::format_day(from), "{name}");
                }
            }
            // The hours field: 5400 s is 1.5 hours.
            assert_eq!(daily_trend(&[totals(today, 5400)], today, today, None)[0].hours, 1.5);
        }

        // ---------------------------------------------------------------------------------------------
        // Top apps (usage.apps)
        // ---------------------------------------------------------------------------------------------

        struct AppCase {
            name: &'static str,
            rows: Vec<AppDay>,
            cats: Vec<pulse_core::reports::CategoryRow>,
            from: i64,
            to: i64,
            top: usize,
            /// key, shown name, seconds, category
            expect: Vec<(&'static str, &'static str, i64, Category)>,
        }

        #[test]
        fn top_apps_table() {
            use Category::{Entertainment, Uncategorized, Work};
            let day = d(2026, 12, 13);
            let seven: Vec<AppDay> = (0..7).map(|i| app(day, "", &format!("app{}", i + 1), 70 - 10 * i)).collect();
            #[rustfmt::skip]
            let cases = vec![
                AppCase { name: "basic", from: day, to: day, top: 5,
                    rows: vec![app(day, r"C:\chrome.exe", "chrome", 1800), app(day, r"C:\Code\code.exe", "code", 2700)],
                    cats: vec![cat("code", Work)],
                    expect: vec![("code", "VS Code", 2700, Work), ("chrome", "Google Chrome", 1800, Uncategorized)] },
                AppCase { name: "apps that differ only in case and path are one app; name and path of the first row",
                    from: day, to: day, top: 5,
                    rows: vec![app(day, r"C:\Apps\Chrome.EXE", "Chrome", 100), app(day, r"D:\Other\chrome.exe", "chrome", 200)],
                    cats: vec![], expect: vec![("chrome", "Google Chrome", 300, Uncategorized)] },
                AppCase { name: "names with dots inside: the key is cut at the last dot only", from: day, to: day, top: 5,
                    rows: vec![app(day, r"C:\x\my.app.exe", "my.app.exe", 60), app(day, "", "Notepad++ v1.2", 30)],
                    cats: vec![], expect: vec![("my.app", "My.app", 60, Uncategorized), ("notepad++ v1", "Notepad++ v1.2", 30, Uncategorized)] },
                AppCase { name: "a category row of a dotted app never matches (the key is cut twice, a 2.x quirk)",
                    from: day, to: day, top: 5,
                    rows: vec![app(day, r"C:\x\my.app.exe", "my.app.exe", 60)],
                    cats: vec![cat("my.app", Work)], expect: vec![("my.app", "My.app", 60, Uncategorized)] },
                AppCase { name: "the empty key is dropped and not counted", from: day, to: day, top: 5,
                    rows: vec![app(day, "", "", 500), app(day, "   ", "  ", 500), app(day, r"C:\a.exe", "a", 100)],
                    cats: vec![], expect: vec![("a", "A", 100, Uncategorized)] },
                AppCase { name: "ties keep the order of first sight", from: day, to: day, top: 5,
                    rows: vec![app(day, "", "b", 600), app(day, "", "a", 600), app(day, "", "c", 600), app(day, "", "z", 900)],
                    cats: vec![], expect: vec![("z", "Z", 900, Uncategorized), ("b", "B", 600, Uncategorized), ("a", "A", 600, Uncategorized), ("c", "C", 600, Uncategorized)] },
                AppCase { name: "a tie after the cut to seconds: 1.5 s and 1.999 s are both 1 s, first sight first",
                    from: day, to: day, top: 5,
                    rows: vec![app_ms(day, "", "x", 1500), app_ms(day, "", "y", 1999)],
                    cats: vec![], expect: vec![("x", "X", 1, Uncategorized), ("y", "Y", 1, Uncategorized)] },
                AppCase { name: "a group under one second is dropped", from: day, to: day, top: 5,
                    rows: vec![app_ms(day, "", "p", 999), app_ms(day, "", "q", 1000), app_ms(day, "", "r", 0)],
                    cats: vec![], expect: vec![("q", "Q", 1, Uncategorized)] },
                AppCase { name: "the sum is cut once: 3 rows of 700 ms are 2 s, not 0", from: day - 2, to: day, top: 5,
                    rows: vec![app_ms(day - 2, "", "s", 700), app_ms(day - 1, "", "s", 700), app_ms(day, "", "s", 700)],
                    cats: vec![], expect: vec![("s", "S", 2, Uncategorized)] },
                AppCase { name: "the default top is the first five of seven", from: day, to: day, top: 5, rows: seven.clone(),
                    cats: vec![],
                    expect: vec![("app1", "App1", 70, Uncategorized), ("app2", "App2", 60, Uncategorized), ("app3", "App3", 50, Uncategorized), ("app4", "App4", 40, Uncategorized), ("app5", "App5", 30, Uncategorized)] },
                AppCase { name: "top 0 is empty", from: day, to: day, top: 0, rows: seven.clone(), cats: vec![], expect: vec![] },
                AppCase { name: "top 100 holds all seven", from: day, to: day, top: 100, rows: seven, cats: vec![],
                    expect: vec![("app1", "App1", 70, Uncategorized), ("app2", "App2", 60, Uncategorized), ("app3", "App3", 50, Uncategorized), ("app4", "App4", 40, Uncategorized), ("app5", "App5", 30, Uncategorized), ("app6", "App6", 20, Uncategorized), ("app7", "App7", 10, Uncategorized)] },
                AppCase { name: "days outside the range do not count; both ends do", from: day - 1, to: day, top: 5,
                    rows: vec![app(day - 2, "", "m", 1000), app(day - 1, "", "m", 10), app(day, "", "m", 20), app(day + 1, "", "m", 1000)],
                    cats: vec![], expect: vec![("m", "M", 30, Uncategorized)] },
                AppCase { name: "a week over a month end", from: d(2026, 6, 29), to: d(2026, 7, 5), top: 5,
                    rows: vec![app(d(2026, 6, 30), "", "n", 40), app(d(2026, 7, 1), "", "n", 50), app(d(2026, 6, 28), "", "n", 9999)],
                    cats: vec![], expect: vec![("n", "N", 90, Uncategorized)] },
                AppCase { name: "the first row gives the path, even an empty one", from: day, to: day, top: 5,
                    rows: vec![app(day, "", "chrome", 10), app(day, r"C:\chrome.exe", "chrome", 20)],
                    cats: vec![], expect: vec![("chrome", "Google Chrome", 30, Uncategorized)] },
                AppCase { name: "a name that the helper gave is shown as it is; a raw name gets the rules", from: day, to: day, top: 5,
                    rows: vec![AppDay::with_key(day, "code", "Visual Studio Code", r"C:\code.exe", false, 60_000), app(day, "", "myCoolApp", 30)],
                    cats: vec![], expect: vec![("code", "Visual Studio Code", 60, Uncategorized), ("mycoolapp", "My Cool App", 30, Uncategorized)] },
                AppCase { name: "no rows", from: day, to: day, top: 5, rows: vec![], cats: vec![], expect: vec![] },
                AppCase { name: "the category lookup ignores case; the later row wins", from: day, to: day, top: 5,
                    rows: vec![app(day, r"C:\VS\devenv.exe", "devenv", 60), app(day, "", "spotify", 30)],
                    cats: vec![cat("DEVENV", Entertainment), cat("devenv", Work), cat("Spotify", Entertainment)],
                    expect: vec![("devenv", "Visual Studio", 60, Work), ("spotify", "Spotify", 30, Entertainment)] },
            ];
            assert!(cases.len() >= 10);
            for c in cases {
                let lookup = CategoryLookup::new(&c.cats);
                let got: Vec<(String, String, i64, Category)> = top_apps(&c.rows, c.from, c.to, &lookup, c.top)
                    .into_iter()
                    .map(|a| (a.key.as_str().to_string(), a.name, a.seconds, a.category))
                    .collect();
                let want: Vec<(String, String, i64, Category)> =
                    c.expect.iter().map(|(k, n, s, cat)| (k.to_string(), n.to_string(), *s, *cat)).collect();
                assert_eq!(got, want, "{}", c.name);
            }
            // The first row gives the path, even when it is empty (2.x `g.First.ExecutablePath`).
            let rows = [app(day, "", "chrome", 10), app(day, r"C:\chrome.exe", "chrome", 20)];
            assert_eq!(top_apps(&rows, day, day, &CategoryLookup::default(), 5)[0].path, "");
            let rows = [app(day, r"C:\first\chrome.exe", "chrome", 10), app(day, r"D:\second\chrome.exe", "chrome", 20)];
            assert_eq!(top_apps(&rows, day, day, &CategoryLookup::default(), 5)[0].path, r"C:\first\chrome.exe");
        }

        #[test]
        fn top_apps_percent_table() {
            let day = d(2026, 12, 13);
            let none = CategoryLookup::default();
            // (rows in seconds, top, expected (percent, percent_of_max) of each shown app)
            let cases: Vec<(Vec<i64>, usize, Vec<(f64, f64)>)> = vec![
                // 600 + 300 + 100 = 1000
                (vec![600, 300, 100], 5, vec![(60.0, 100.0), (30.0, 50.0), (10.0, 100.0 / 6.0)]),
                // only one app: all of it
                (vec![42], 5, vec![(100.0, 100.0)]),
                // top 2 of 50, 30, 20: the share is of the apps shown (80), not of all (100)
                (vec![50, 30, 20], 2, vec![(62.5, 100.0), (37.5, 60.0)]),
                // two equal apps
                (vec![10, 10], 5, vec![(50.0, 100.0), (50.0, 100.0)]),
                // 3 of 4: the shown apps are 40, 30, 20 (90 in all)
                (vec![30, 20, 10, 40], 3, vec![(400.0 / 9.0, 100.0), (300.0 / 9.0, 75.0), (200.0 / 9.0, 50.0)]),
                (vec![], 5, vec![]),
            ];
            for (secs, top, expected) in cases {
                let rows: Vec<AppDay> =
                    secs.iter().enumerate().map(|(i, s)| app(day, "", &format!("a{i}"), *s)).collect();
                let apps = top_apps(&rows, day, day, &none, top);
                assert_eq!(apps.len(), expected.len(), "{secs:?}");
                for (a, (p, m)) in apps.iter().zip(expected) {
                    assert!(close(a.percent, p), "{secs:?}: percent {} vs {p}", a.percent);
                    assert!(close(a.percent_of_max, m), "{secs:?}: of max {} vs {m}", a.percent_of_max);
                }
            }
            // The shares do not add to 100: three equal apps are 33.33333333333333 each.
            let rows: Vec<AppDay> = (0..3).map(|i| app(day, "", &format!("e{i}"), 1)).collect();
            let apps = top_apps(&rows, day, day, &none, 5);
            let third = (1.0_f64 / 3.0) * 100.0;
            assert!(apps.iter().all(|a| a.percent == third && a.percent_of_max == 100.0));
            let sum: f64 = apps.iter().map(|a| a.percent).sum();
            assert!(sum < 100.0 && sum > 99.999_999, "the shares add to {sum}, not to 100");
            // The shares use the seconds that are cut: 1999 ms and 1000 ms are 1 s each, 50 percent each.
            let rows = [app_ms(day, "", "u", 1999), app_ms(day, "", "v", 1000)];
            let apps = top_apps(&rows, day, day, &none, 5);
            assert_eq!((apps[0].percent, apps[1].percent), (50.0, 50.0));
        }

        #[test]
        fn usage_apps_answer_table() {
            let day = d(2026, 12, 13);
            let none = CategoryLookup::default();
            let rows = [app(day, "", "a", 3000), app(day, "", "b", 1500), app(day, "", "c", 500)];
            // (top, total of the shown apps)
            for (top, total, count) in [(1, 3000, 1), (2, 4500, 2), (3, 5000, 3), (10, 5000, 3), (0, 0, 0)] {
                let result = usage_apps(&rows, day, day, &none, top);
                assert_eq!(result.total_seconds, total, "top {top}");
                assert_eq!(result.apps.len(), count, "top {top}");
                assert_eq!(result.from.as_str(), "2026-12-13");
                assert_eq!(result.to.as_str(), "2026-12-13");
            }
        }

        // ---------------------------------------------------------------------------------------------
        // Today's app list (the Dashboard and `pulse today`)
        // ---------------------------------------------------------------------------------------------

        #[test]
        fn today_app_entries_table() {
            let day = d(2026, 12, 13);
            // (rows, expected (key, ms) in order)
            let cases: Vec<(&str, Vec<AppDay>, Vec<(&str, i64)>)> = vec![
                ("longest first", vec![app(day, "", "a", 10), app(day, "", "b", 30), app(day, "", "c", 20)],
                    vec![("b", 30_000), ("c", 20_000), ("a", 10_000)]),
                ("ties keep the first-seen order", vec![app(day, "", "a", 10), app(day, "", "b", 10), app(day, "", "c", 10)],
                    vec![("a", 10_000), ("b", 10_000), ("c", 10_000)]),
                ("one app on two rows is one entry", vec![app(day, "", "a", 10), app(day, "", "b", 15), app(day, "", "a", 10)],
                    vec![("a", 20_000), ("b", 15_000)]),
                ("path and case do not split an app", vec![app(day, r"C:\X\Chrome.exe", "Chrome", 5), app(day, r"D:\chrome.exe", "chrome", 6)],
                    vec![("chrome", 11_000)]),
                ("the time is not cut to seconds", vec![app_ms(day, "", "a", 1999), app_ms(day, "", "a", 1)],
                    vec![("a", 2000)]),
                ("a group of 0 ms stays (unlike the top list)", vec![app_ms(day, "", "a", 0), app_ms(day, "", "b", 5)],
                    vec![("b", 5), ("a", 0)]),
                ("the empty key is dropped", vec![app(day, "", "", 50), app(day, "", "a", 5)], vec![("a", 5_000)]),
                ("rows of another day are left out", vec![app(day - 1, "", "a", 50), app(day + 1, "", "a", 50), app(day, "", "b", 1)],
                    vec![("b", 1_000)]),
                ("nothing", vec![], vec![]),
                ("a tie of ms is a tie; a smaller ms is behind", vec![app_ms(day, "", "a", 1500), app_ms(day, "", "b", 1999), app_ms(day, "", "c", 1500)],
                    vec![("b", 1999), ("a", 1500), ("c", 1500)]),
            ];
            assert!(cases.len() >= 10);
            for (name, rows, expected) in cases {
                let got: Vec<(String, i64)> =
                    today_app_entries(&rows, day).iter().map(|e| (e.key.as_str().to_string(), e.ms)).collect();
                let want: Vec<(String, i64)> = expected.iter().map(|(k, ms)| (k.to_string(), *ms)).collect();
                assert_eq!(got, want, "{name}");
            }
            // Name and path come from the first row.
            let rows = [app(day, r"C:\first\a.exe", "Alpha", 1), app(day, r"C:\second\a.exe", "alpha", 1)];
            let entries = today_app_entries(&rows, day);
            assert_eq!((entries[0].name.as_str(), entries[0].path.as_str()), ("Alpha", r"C:\first\a.exe"));
            assert_eq!(entries[0].shown_name(), "Alpha");
        }

        // ---------------------------------------------------------------------------------------------
        // The category split (focus and leisure)
        // ---------------------------------------------------------------------------------------------

        #[test]
        fn focus_vs_leisure_table() {
            use Category::{Entertainment, Uncategorized, Work};
            let day = d(2026, 12, 13);
            // (name, rows, categories, expected work / entertainment / other in ms)
            #[rustfmt::skip]
            let cases: Vec<(&str, Vec<AppDay>, Vec<pulse_core::reports::CategoryRow>, (i64, i64, i64))> = vec![
                ("path against process name", vec![app(day, r"C:\VS\devenv.exe", "devenv", 3600), app(day, r"C:\VLC\vlc.exe", "vlc", 1800)],
                    vec![cat("devenv", Work), cat("vlc", Entertainment)], (3_600_000, 1_800_000, 0)),
                ("no rows: everything is other", vec![app(day, "", "x", 100)], vec![], (0, 0, 100_000)),
                ("an explicit uncategorized row is other", vec![app(day, "", "x", 100)], vec![cat("x", Uncategorized)], (0, 0, 100_000)),
                ("a word the build does not know is other", vec![app(day, "", "x", 100)], vec![cat("x", Category::Unknown)], (0, 0, 100_000)),
                ("the empty key is NOT dropped here: it is other", vec![app(day, "", "", 50), app(day, "", "w", 10)], vec![cat("w", Work)], (10_000, 0, 50_000)),
                ("the later row wins", vec![app(day, "", "x", 10)], vec![cat("x", Work), cat("x", Entertainment)], (0, 10_000, 0)),
                ("days outside the range are left out", vec![app(day - 3, "", "x", 10), app(day, "", "x", 20), app(day + 1, "", "x", 40)], vec![cat("x", Work)], (20_000, 0, 0)),
                ("a dotted app never matches its category row", vec![app(day, r"C:\x\my.app.exe", "my.app.exe", 30)], vec![cat("my.app", Work)], (0, 0, 30_000)),
                ("ms are kept exact", vec![app_ms(day, "", "x", 1999), app_ms(day, "", "y", 999), app_ms(day, "", "z", 2500)],
                    vec![cat("x", Work), cat("y", Entertainment)], (1999, 999, 2500)),
                ("one app on many days", vec![app(day - 2, "", "x", 5), app(day - 1, "", "x", 6), app(day, "", "x", 7)], vec![cat("x", Entertainment)], (0, 18_000, 0)),
                ("a mix", vec![app(day, "", "code", 1800), app(day, "", "spotify", 1200), app(day, "", "chrome", 1000)],
                    vec![cat("code", Work), cat("spotify", Entertainment)], (1_800_000, 1_200_000, 1_000_000)),
            ];
            assert!(cases.len() >= 10);
            for (name, rows, cats, expected) in cases {
                let t = focus_vs_leisure(&rows, day - 2, day, &CategoryLookup::new(&cats));
                assert_eq!((t.work_ms, t.entertainment_ms, t.other_ms), expected, "{name}");
                assert_eq!(t.total_ms(), expected.0 + expected.1 + expected.2, "{name}");
            }
            // Percent: 1800 / 1200 / 1000 of 4000 is 45 / 30 / 25. With no time, 0.
            let t = focus_vs_leisure(
                &[app(day, "", "code", 1800), app(day, "", "spotify", 1200), app(day, "", "chrome", 1000)],
                day,
                day,
                &CategoryLookup::new(&[cat("code", Work), cat("spotify", Entertainment)]),
            );
            assert!(close(t.work_percent(), 45.0) && close(t.entertainment_percent(), 30.0) && close(t.other_percent(), 25.0));
            let empty = focus_vs_leisure(&[], day, day, &CategoryLookup::default());
            assert_eq!((empty.work_percent(), empty.entertainment_percent(), empty.other_percent()), (0.0, 0.0, 0.0));
            // The door shows whole seconds, cut: 1999 ms is 1, 999 ms is 0, 2500 ms is 2.
            let t = focus_vs_leisure(
                &[app_ms(day, "", "x", 1999), app_ms(day, "", "y", 999), app_ms(day, "", "z", 2500)],
                day,
                day,
                &CategoryLookup::new(&[cat("x", Work), cat("y", Entertainment)]),
            );
            let door = t.to_door();
            assert_eq!((door.work_seconds, door.entertainment_seconds, door.other_seconds), (1, 0, 2));
        }

        // ---------------------------------------------------------------------------------------------
        // Sound totals
        // ---------------------------------------------------------------------------------------------

        #[test]
        fn today_sound_totals_table() {
            let day = d(2026, 12, 13);
            let row = |day: i64, listen: i64, harm: i64| DayTotals { day, listen_ms: listen, harm_ms: harm, ..DayTotals::default() };
            let live = |start_day: i64, listen: i64, harm: i64| LiveSound { start_day, listen_ms: listen, harm_ms: harm };
            let cases: Vec<(&str, Vec<DayTotals>, Option<LiveSound>, (i64, i64))> = vec![
                ("nothing", vec![], None, (0, 0)),
                ("a row of today", vec![row(day, 1_200_000, 300_000)], None, (1_200_000, 300_000)),
                ("the live session of today only", vec![], Some(live(day, 5000, 1000)), (5000, 1000)),
                ("row and live session add up", vec![row(day, 1_200_000, 300_000)], Some(live(day, 5000, 1000)), (1_205_000, 301_000)),
                ("a live session that started yesterday is not added", vec![row(day, 10, 5)], Some(live(day - 1, 5000, 1000)), (10, 5)),
                ("a live session of tomorrow is not added", vec![], Some(live(day + 1, 5000, 1000)), (0, 0)),
                ("rows of other days are left out", vec![row(day - 1, 99, 99), row(day + 1, 77, 77)], None, (0, 0)),
                ("two rows of one day: the first", vec![row(day, 10, 1), row(day, 20, 2)], None, (10, 1)),
                ("a live session with 0 time", vec![row(day, 10, 1)], Some(live(day, 0, 0)), (10, 1)),
                ("a harmful part only", vec![row(day, 0, 4000)], None, (0, 4000)),
                ("a day of 24 h of sound", vec![row(day, 86_400_000, 0)], None, (86_400_000, 0)),
            ];
            assert!(cases.len() >= 10);
            for (name, rows, live, expected) in cases {
                let t = today_sound_totals(day, &rows, live);
                assert_eq!((t.listening_ms, t.harmful_ms), expected, "{name}");
            }
            let door = today_sound_totals(day, &[row(day, 1999, 999)], None).to_door();
            assert_eq!((door.listening_seconds, door.harmful_seconds), (1, 0));
        }

        // ---------------------------------------------------------------------------------------------
        // Goals
        // ---------------------------------------------------------------------------------------------

        #[test]
        fn goal_setting_tables() {
            // set: None or 0 or less is no goal; else cut to 1 to 1440.
            let set_cases: Vec<(Option<i64>, Option<u32>)> = vec![
                (None, None),
                (Some(0), None),
                (Some(-1), None),
                (Some(i64::MIN), None),
                (Some(1), Some(1)),
                (Some(60), Some(60)),
                (Some(120), Some(120)),
                (Some(1439), Some(1439)),
                (Some(1440), Some(1440)),
                (Some(1441), Some(1440)),
                (Some(2000), Some(1440)),
                (Some(i64::MAX), Some(1440)),
            ];
            for (input, expected) in set_cases {
                assert_eq!(set_goal(input), expected, "set_goal({input:?})");
            }
            // read: `int.TryParse` of the stored text, above 0; no upper cut when reading.
            let parse_cases: Vec<(Option<&str>, Option<u32>)> = vec![
                (None, None),
                (Some(""), None),
                (Some("120"), Some(120)),
                (Some(" 120 "), Some(120)),
                (Some("\t45\r\n"), Some(45)),
                (Some("+30"), Some(30)),
                (Some("0"), None),
                (Some("-5"), None),
                (Some("abc"), None),
                (Some("12.5"), None),
                (Some("1,000"), None),
                (Some("5000"), Some(5000)),
                (Some("2147483647"), Some(2_147_483_647)),
                (Some("2147483648"), None),
            ];
            for (input, expected) in parse_cases {
                assert_eq!(parse_goal_setting(input), expected, "parse_goal_setting({input:?})");
            }
        }

        #[test]
        fn goal_progress_table() {
            const MIN: i64 = 60_000;
            // (goal minutes, time in ms) -> progress, percent, over, over ms, remaining ms, key, number of the key
            #[rustfmt::skip]
            let cases: Vec<(u32, i64, f64, i32, bool, i64, i64, &str, i64)> = vec![
                (60, 0, 0.0, 0, false, 0, 60 * MIN, "Goal_ProgressOf", 60 * MIN),
                (60, 1_799_000, 1_799_000.0 / 3_600_000.0, 49, false, 0, 1_801_000, "Goal_ProgressOf", 60 * MIN), // 49.97 is cut to 49
                (60, 30 * MIN, 0.5, 50, false, 0, 30 * MIN, "Goal_ProgressOf", 60 * MIN),
                (60, 3_599_999, 3_599_999.0 / 3_600_000.0, 99, false, 0, 1, "Goal_ProgressOf", 60 * MIN), // 99.99 is cut to 99
                (60, 60 * MIN, 1.0, 100, false, 0, 0, "Goal_ProgressOf", 60 * MIN), // exactly at the goal: not over
                (60, 3_600_001, 3_600_001.0 / 3_600_000.0, 100, true, 1, -1, "Goal_ProgressOver", 1), // 1 ms over
                (60, 90 * MIN, 1.5, 150, true, 30 * MIN, -30 * MIN, "Goal_ProgressOver", 30 * MIN),
                (100, 29 * MIN, 0.29, 28, false, 0, 71 * MIN, "Goal_ProgressOf", 100 * MIN), // 0.29 * 100 is 28.999999999999996 in a double: 28 (a quirk of 2.x)
                (240, 90 * MIN, 0.375, 37, false, 0, 150 * MIN, "Goal_ProgressOf", 240 * MIN), // the door example: 37
                (1440, 1440 * MIN, 1.0, 100, false, 0, 0, "Goal_ProgressOf", 1440 * MIN),
                (1, 59_999, 59_999.0 / 60_000.0, 99, false, 0, 1, "Goal_ProgressOf", MIN),
                (120, 121 * MIN, 121.0 / 120.0, 100, true, MIN, -MIN, "Goal_ProgressOver", MIN), // 100 percent and 1 minute over
                (90, 50 * MIN, 50.0 / 90.0, 55, false, 0, 40 * MIN, "Goal_ProgressOf", 90 * MIN),
                (60, 600 * MIN, 10.0, 1000, true, 540 * MIN, -540 * MIN, "Goal_ProgressOver", 540 * MIN),
            ];
            assert!(cases.len() >= 10);
            for (goal, ms, progress, percent, over, over_ms, remaining, key, number) in cases {
                let v = goal_view(Some(goal), ms).expect("a goal is set");
                let label = format!("goal {goal} min, time {ms} ms");
                assert!(close(v.progress, progress), "{label}: progress {} vs {progress}", v.progress);
                assert_eq!(v.progress, goal_progress(Some(goal), ms), "{label}");
                assert_eq!(v.percent, percent, "{label}: percent");
                assert_eq!(v.over, over, "{label}: over");
                assert_eq!(v.over, is_over_goal(Some(goal), ms), "{label}: IsOverGoal and `progress > 1` agree");
                assert_eq!(v.over_ms, over_ms, "{label}: over amount");
                assert_eq!(v.remaining_ms, remaining, "{label}: remaining");
                assert_eq!(time_remaining_ms(Some(goal), ms), Some(remaining), "{label}");
                assert_eq!((v.text.key, v.text.percent, v.text.duration_ms), (key, percent, number), "{label}: text");
                assert_eq!(goal_text(Some(goal), ms), Some(v.text), "{label}");
                let door = v.to_door();
                assert_eq!(door.goal_minutes, goal);
                assert_eq!(i64::from(door.percent), i64::from(percent));
                assert_eq!(door.over, over);
                assert_eq!(i64::from(door.over_seconds), over_ms / 1000, "{label}: door over seconds");
            }
            // No goal.
            assert!(goal_view(None, 5 * MIN).is_none());
            assert!(goal_text(None, 5 * MIN).is_none());
            assert_eq!(goal_progress(None, 5 * MIN), 0.0);
        }

        // ---------------------------------------------------------------------------------------------
        // The line of `pulse week`
        // ---------------------------------------------------------------------------------------------

        #[test]
        fn week_change_line_table() {
            use WeekChangeLine::{Changed, NoComparison, SameAsLastWeek};
            let cases: Vec<(u32, f64, bool, WeekChangeLine)> = vec![
                (0, 50.0, false, NoComparison),
                (0, 0.0, false, NoComparison),
                (100, 0.0, false, SameAsLastWeek),
                (100, 0.99, false, SameAsLastWeek),
                (100, -0.99, true, SameAsLastWeek),
                (100, 0.999_999_999, false, SameAsLastWeek),
                (100, 1.0, false, Changed { improved: false, percent_abs: 1.0 }),
                (100, -1.0, true, Changed { improved: true, percent_abs: 1.0 }),
                (100, 50.0, false, Changed { improved: false, percent_abs: 50.0 }),
                (100, -50.0, true, Changed { improved: true, percent_abs: 50.0 }),
                (100, 12.5, false, Changed { improved: false, percent_abs: 12.5 }),
                (1, 300.0, false, Changed { improved: false, percent_abs: 300.0 }),
                (3600, -100.0, true, Changed { improved: true, percent_abs: 100.0 }),
            ];
            assert!(cases.len() >= 10);
            for (last, change, improved, expected) in cases {
                assert_eq!(week_change_line(last, change, improved), expected, "last {last}, change {change}");
            }
        }

        // ---------------------------------------------------------------------------------------------
        // Focus stretches and switches
        // ---------------------------------------------------------------------------------------------

        #[test]
        fn app_focus_metrics_table() {
            const S: i64 = 1000;
            const MIN: i64 = 60 * S;
            const T0: i64 = 1_785_488_400_000;
            let span = |app: &str, from: i64, to: i64| AppSpan {
                executable_path: format!(r"C:\{app}.exe"),
                app_name: app.to_string(),
                start_ms: T0 + from,
                end_ms: T0 + to,
            };
            let m = |switches: u32, average: f64, longest: i64| AppFocusMetrics {
                switch_count: switches,
                average_focus_seconds: average,
                longest_focus_ms: longest,
            };
            let cases: Vec<(&str, Vec<AppSpan>, Option<LiveSpan>, i64, AppFocusMetrics)> = vec![
                ("nothing", vec![], None, T0, m(0, 0.0, 0)),
                ("one row", vec![span("a", 0, 10 * MIN)], None, T0, m(0, 600.0, 10 * MIN)),
                ("a gap of exactly 2 s joins", vec![span("a", 0, 5 * MIN), span("a", 5 * MIN + 2 * S, 10 * MIN)], None, T0, m(0, 600.0, 10 * MIN)),
                ("a gap of 2.001 s is a new stretch of the same app", vec![span("a", 0, 5 * MIN), span("a", 5 * MIN + 2001, 10 * MIN)], None, T0, m(1, (300.0 + 297.999) / 2.0, 5 * MIN)),
                ("an overlap joins and keeps the later end", vec![span("a", 0, 10 * MIN), span("a", 2 * MIN, 5 * MIN)], None, T0, m(0, 600.0, 10 * MIN)),
                ("rows are sorted by start first", vec![span("a", 5 * MIN, 10 * MIN), span("a", 0, 5 * MIN)], None, T0, m(0, 600.0, 10 * MIN)),
                ("a b a is two switches", vec![span("a", 0, 5 * MIN), span("b", 5 * MIN, 8 * MIN), span("a", 8 * MIN, 10 * MIN)], None, T0, m(2, (300.0 + 180.0 + 120.0) / 3.0, 5 * MIN)),
                ("a row that ends at its start is left out", vec![span("a", 0, 0), span("b", 0, 3 * MIN)], None, T0, m(0, 180.0, 3 * MIN)),
                ("the empty key is left out", vec![AppSpan { executable_path: String::new(), app_name: " ".into(), start_ms: T0, end_ms: T0 + MIN }, span("a", MIN, 2 * MIN)], None, T0, m(0, 60.0, MIN)),
                ("the same app with another path is the same key", vec![span("a", 0, 5 * MIN), AppSpan { executable_path: r"D:\other\A.EXE".into(), app_name: "A".into(), start_ms: T0 + 5 * MIN, end_ms: T0 + 8 * MIN }], None, T0, m(0, 480.0, 8 * MIN)),
                ("the live row joins the last stretch of its app", vec![span("a", 0, 5 * MIN)], Some(LiveSpan { executable_path: r"C:\a.exe".into(), app_name: "a".into(), start_ms: T0 + 5 * MIN }), T0 + 9 * MIN, m(0, 540.0, 9 * MIN)),
                ("the live row of another app is a switch", vec![span("a", 0, 5 * MIN)], Some(LiveSpan { executable_path: r"C:\b.exe".into(), app_name: "b".into(), start_ms: T0 + 5 * MIN }), T0 + 7 * MIN, m(1, (300.0 + 120.0) / 2.0, 5 * MIN)),
                ("a live row that is not before now is left out", vec![span("a", 0, 5 * MIN)], Some(LiveSpan { executable_path: r"C:\b.exe".into(), app_name: "b".into(), start_ms: T0 + 9 * MIN }), T0 + 9 * MIN, m(0, 300.0, 5 * MIN)),
            ];
            assert!(cases.len() >= 10);
            for (name, spans, live, now, expected) in cases {
                let got = calculate(&spans, live.as_ref(), now);
                assert_eq!(got.switch_count, expected.switch_count, "{name}: switches");
                assert!(close(got.average_focus_seconds, expected.average_focus_seconds), "{name}: average {}", got.average_focus_seconds);
                assert_eq!(got.longest_focus_ms, expected.longest_focus_ms, "{name}: longest");
            }
        }

        // ---------------------------------------------------------------------------------------------
        // The backfill of suggested categories
        // ---------------------------------------------------------------------------------------------

        #[test]
        fn apply_rules_to_uncategorized_table() {
            let today = d(2026, 12, 13);
            // (name, rows, existing identifiers, expected keys in order)
            let cases: Vec<(&str, Vec<AppDay>, Vec<&str>, Vec<&str>)> = vec![
                ("a known app of yesterday", vec![app(today - 1, "", "devenv", 60)], vec![], vec!["devenv"]),
                ("today counts", vec![app(today, "", "devenv", 60)], vec![], vec!["devenv"]),
                ("30 days ago counts", vec![app(today - 30, "", "devenv", 60)], vec![], vec!["devenv"]),
                ("31 days ago does not", vec![app(today - 31, "", "devenv", 60)], vec![], vec![]),
                ("tomorrow does not", vec![app(today + 1, "", "devenv", 60)], vec![], vec![]),
                ("browsers are not suggested", vec![app(today, "", "chrome", 60), app(today, "", "msedge", 60), app(today, "", "firefox", 60)], vec![], vec![]),
                ("an unknown app is not suggested", vec![app(today, "", "tool", 60)], vec![], vec![]),
                ("an existing row stops it", vec![app(today, "", "devenv", 60), app(today, "", "vlc", 60)], vec!["devenv"], vec!["vlc"]),
                ("the existing identifier must be exact: a path row does not stop it", vec![app(today, "", "devenv", 60)], vec![r"C:\VS\devenv.exe"], vec!["devenv"]),
                ("the existing identifier is case sensitive (the SQL `=` is)", vec![app(today, "", "devenv", 60)], vec!["DEVENV"], vec!["devenv"]),
                ("one suggestion for an app seen many times", vec![app(today, "", "slack", 1), app(today - 1, "", "slack", 1), app(today - 2, r"C:\Slack\slack.exe", "Slack", 1)], vec![], vec!["slack"]),
                ("order of first sight", vec![app(today, "", "spotify", 1), app(today, "", "code", 1), app(today, "", "vlc", 1)], vec![], vec!["spotify", "code", "vlc"]),
                ("the empty key is left out", vec![app(today, "", "", 60)], vec![], vec![]),
                ("any case of the process name is the same key", vec![app(today, "", "DevEnv", 60)], vec![], vec!["devenv"]),
            ];
            assert!(cases.len() >= 10);
            for (name, rows, existing, expected) in cases {
                let got: Vec<String> =
                    apply_rules_to_uncategorized(today, &rows, &existing).into_iter().map(|s| s.key).collect();
                assert_eq!(got, expected, "{name}");
            }
            // Name and path of the suggestion come from the first row of the app.
            let rows = [app(today - 1, r"C:\Slack\slack.exe", "Slack", 1), app(today, r"D:\slack.exe", "slack", 1)];
            let out = apply_rules_to_uncategorized(today, &rows, &[]);
            assert_eq!((out[0].name.as_str(), out[0].path.as_str(), out[0].category), ("Slack", r"C:\Slack\slack.exe", Category::Work));
        }

        // ---------------------------------------------------------------------------------------------
        // Today (usage.today)
        // ---------------------------------------------------------------------------------------------

        fn stamp(day: i64, hour: i64, minute: i64, offset_min: i32) -> Stamp {
            // The UTC moment at which the local clock shows `hour:minute` on `day`.
            let local_ms = day * 86_400_000 + (hour * 60 + minute) * 60_000;
            Stamp { utc_ms: local_ms - i64::from(offset_min) * 60_000, offset_min }
        }

        #[test]
        fn usage_today_table() {
            use Category::{Entertainment, Work};
            let day = d(2026, 12, 13);
            let now = stamp(day, 12, 0, 60);
            let cats = CategoryLookup::new(&[cat("code", Work), cat("spotify", Entertainment)]);
            let seven: Vec<AppDay> = (0..7).map(|i| app(day, "", &format!("app{i}"), 100 - i)).collect();

            // empty
            let r = usage_today(now.clone(), None, &[], &[], &cats, None);
            assert_eq!(r.day.as_str(), "2026-12-13");
            assert_eq!(r.as_of, now);
            assert_eq!(r.screen_seconds, 0);
            assert!(r.goal.is_none() && r.top_apps.is_empty());
            assert_eq!((r.categories.work_seconds, r.categories.entertainment_seconds, r.categories.other_seconds), (0, 0, 0));

            // saved row only (no live source)
            let r = usage_today(now.clone(), None, &[totals(day, 3600)], &[], &cats, None);
            assert_eq!(r.screen_seconds, 3600);

            // the live value wins over the saved row and is cut to whole seconds
            let r = usage_today(now.clone(), Some(3_700_999), &[totals(day, 3600)], &[], &cats, None);
            assert_eq!(r.screen_seconds, 3700);

            // a row of another day is not today's
            let r = usage_today(now.clone(), None, &[totals(day - 1, 9999)], &[], &cats, None);
            assert_eq!(r.screen_seconds, 0);

            // goal under: 90 min of 240 is 37 percent (37.5 cut)
            let g = usage_today(now.clone(), Some(5_400_000), &[], &[], &cats, Some(240)).goal.expect("goal");
            assert_eq!((g.goal_minutes, g.percent, g.over, g.over_seconds), (240, 37, false, 0));

            // goal over: 90 min of 60 is 150 percent, 30 min over
            let g = usage_today(now.clone(), Some(5_400_000), &[], &[], &cats, Some(60)).goal.expect("goal");
            assert_eq!((g.goal_minutes, g.percent, g.over, g.over_seconds), (60, 150, true, 1800));

            // exactly at the goal is not over
            let g = usage_today(now.clone(), Some(3_600_000), &[], &[], &cats, Some(60)).goal.expect("goal");
            assert_eq!((g.percent, g.over, g.over_seconds), (100, false, 0));

            // the goal uses the exact live time: 1 ms over is over, and 0 whole seconds over
            let g = usage_today(now.clone(), Some(3_600_001), &[], &[], &cats, Some(60)).goal.expect("goal");
            assert_eq!((g.percent, g.over, g.over_seconds), (100, true, 0));

            // only the top 5 of 7 apps
            let r = usage_today(now.clone(), None, &[], &seven, &cats, None);
            assert_eq!(r.top_apps.len(), 5);
            assert_eq!(r.top_apps[0].app.as_str(), "app0");
            assert_eq!(r.top_apps[0].seconds, 100);

            // rows of other days are not today's apps
            let r = usage_today(now.clone(), None, &[], &[app(day - 1, "", "x", 500)], &cats, None);
            assert!(r.top_apps.is_empty());

            // the split: work, entertainment and the rest; the empty key is not in the top list but is in "other"
            let rows = [app(day, "", "code", 2700), app(day, "", "spotify", 600), app(day, "", "chrome", 1800), app(day, "", "", 40)];
            let r = usage_today(now.clone(), Some(6_000_000), &[], &rows, &cats, None);
            assert_eq!(r.top_apps.len(), 3);
            assert_eq!(
                (r.categories.work_seconds, r.categories.entertainment_seconds, r.categories.other_seconds),
                (2700, 600, 1840)
            );

            // the local day follows the offset: 23:30 UTC on 12-13 is 00:30 on 12-14 in Berlin
            let late = Stamp { utc_ms: day * 86_400_000 + 23 * 3_600_000 + 30 * 60_000, offset_min: 60 };
            let r = usage_today(late, None, &[totals(day + 1, 777), totals(day, 5)], &[], &cats, None);
            assert_eq!(r.day.as_str(), "2026-12-14");
            assert_eq!(r.screen_seconds, 777);

            //... and a negative offset: 03:00 UTC on 12-14 is 22:00 on 12-13 in New York (-300)
            let ny = Stamp { utc_ms: (day + 1) * 86_400_000 + 3 * 3_600_000, offset_min: -300 };
            let r = usage_today(ny, None, &[totals(day, 55)], &[], &cats, None);
            assert_eq!(r.day.as_str(), "2026-12-13");
            assert_eq!(r.screen_seconds, 55);
        }
    }
}
