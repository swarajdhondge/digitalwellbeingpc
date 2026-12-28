//! The result types of the reports are the door answers: the examples of `spec/door.md` for
//! `usage.today`, `usage.range`, `usage.week` and `usage.apps` are read from the file, the reports are asked for the
//! same data, and the JSON that they give has the same fields (and the same values; a number with a decimal point,
//! such as 66.7 in the text, may differ by 0.05 because the text shows it rounded).

mod reports_common;

mod reports {
    mod door {
        use crate::reports_common::*;
        use pulse_core::reports::{
            range_report, today_facts, top_apps, usage_apps_with, usage_today_with, week_report_with, AppDay, CategoryLookup, DayTotals,
            TodayScreen,
        };
        use pulse_core::reports::metrics::AppSpan;
        use pulse_types::model::{Category, CategorySplit, Stamp};
        use serde_json::Value;
        use std::path::PathBuf;

        /// The `result` of the response example of a call, from `spec/door.md`.
        fn door_result(call: &str) -> Value {
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("spec").join("door.md");
            let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
            let marker = format!("Example: {call} response");
            let lines: Vec<&str> = text.lines().collect();
            let at = lines.iter().position(|l| l.trim_end() == marker).unwrap_or_else(|| panic!("no `{marker}` in door.md"));
            assert_eq!(lines[at + 1].trim_end(), "```json");
            let body: Vec<&str> = lines[at + 2..].iter().take_while(|l| l.trim_end() != "```").copied().collect();
            let json: Value = serde_json::from_str(&body.join("\n")).unwrap_or_else(|e| panic!("{call}: bad JSON: {e}"));
            json.get("result").unwrap_or_else(|| panic!("{call}: no result")).clone()
        }

        /// The two values have the same fields, the same list lengths, the same kinds of number, and the same values.
        fn same(path: &str, mine: &Value, door: &Value) {
            // The goal of each day is added by the service from the history; the pure report has none.
            if path.ends_with(".goal_minutes") {
                return;
            }
            match (mine, door) {
                (Value::Object(a), Value::Object(b)) => {
                    let mut ka: Vec<&String> = a.keys().collect();
                    let mut kb: Vec<&String> = b.keys().collect();
                    ka.sort();
                    kb.sort();
                    assert_eq!(ka, kb, "{path}: the fields differ");
                    for k in a.keys() {
                        same(&format!("{path}.{k}"), &a[k], &b[k]);
                    }
                }
                (Value::Array(a), Value::Array(b)) => {
                    assert_eq!(a.len(), b.len(), "{path}: the list length differs");
                    for (i, (x, y)) in a.iter().zip(b).enumerate() {
                        same(&format!("{path}[{i}]"), x, y);
                    }
                }
                (Value::Number(a), Value::Number(b)) => {
                    assert_eq!(a.is_f64(), b.is_f64(), "{path}: one is a whole number, the other has a decimal point ({a} / {b})");
                    let (x, y) = (a.as_f64().unwrap(), b.as_f64().unwrap());
                    assert!((x - y).abs() < 0.05, "{path}: {x} against {y}");
                }
                _ => assert_eq!(mine, door, "{path}"),
            }
        }

        /// The JSON of a result (a macro, so that this file needs no direct dependency on `serde`).
        macro_rules! to_json {
            ($value:expr) => {
                serde_json::to_value($value).expect("the result serializes")
            };
        }

        #[test]
        fn usage_today_is_the_door_answer() {
            let day = d(2026, 12, 13);
            let now = Stamp { utc_ms: 1_797_150_600_000, offset_min: 60 };
            let rows = [
                AppDay::with_key(day, "code", "Visual Studio Code", r"C:\code.exe", false, 2_700_000),
                AppDay::with_key(day, "chrome", "Google Chrome", r"C:\chrome.exe", false, 1_800_000),
            ];
            let cats = CategoryLookup::new(&[cat("code", Category::Work)]);
            // The morning of the example: the editor from 08:00 to 08:45, the browser from 09:00 to 09:30, one screen row
            // that the lock at 09:00 splits in two (no gap).
            let (h, m) = (3_600_000i64, 60_000i64);
            let t8 = 1_797_145_200_000i64; // 08:00 local on 2026-12-13
            let span = |path: &str, name: &str, from: i64, to: i64| AppSpan { executable_path: path.into(), app_name: name.into(), start_ms: from, end_ms: to };
            let apps = [span(r"C:\code.exe", "Visual Studio Code", t8, t8 + 45 * m), span(r"C:\chrome.exe", "Google Chrome", t8 + h, t8 + h + 30 * m)];
            let facts = today_facts(&[(t8, t8 + h), (t8 + h, t8 + h + 30 * m)], &apps);
            let mut result = usage_today_with(now, Some(5_400_000), &[], &rows, &cats, Some(240), facts);
            // The service adds the app in front (the open row of the core); the example shows the browser since 09:00.
            result.front_app = Some(pulse_types::model::FrontAppNow {
                app: pulse_types::model::AppKey::new("chrome").expect("a key"),
                name: "Google Chrome".to_string(),
                since: Stamp { utc_ms: t8 + h, offset_min: 60 },
            });
            same("usage.today", &to_json!(&result), &door_result("usage.today"));
        }

        #[test]
        fn usage_range_is_the_door_answer() {
            let (a, b, c) = (d(2026, 12, 11), d(2026, 12, 12), d(2026, 12, 13));
            let rows = [totals(a, 16_200), totals(b, 19_800)];
            let today = Some(TodayScreen { day: c, live_ms: Some(5_400_000) });
            let mut result = range_report(&rows, a, c, today);
            // The service adds the first day with data of the PCs of the scope.
            result.earliest_day = Some(pulse_types::model::LocalDate::new("2026-12-01").expect("a date"));
            same("usage.range", &to_json!(&result), &door_result("usage.range"));
        }

        #[test]
        fn usage_week_is_the_door_answer() {
            let monday = d(2026, 12, 7);
            let values = [18_000, 21_600, 19_800, 25_200, 16_200, 19_800];
            let mut rows: Vec<DayTotals> = values.iter().enumerate().map(|(i, v)| totals(monday + i as i64, *v)).collect();
            // Sunday is today; the live value is 5400 s.
            let today = Some(TodayScreen { day: monday + 6, live_ms: Some(5_400_000) });
            rows.push(totals(monday - 3, 120_000)); // last week
            rows[1].focus_n = 3; // three completed sessions of 30 min each
            rows[1].focus_ms = 5_400_000;
            let split = CategorySplit { work_seconds: 3300, entertainment_seconds: 0, other_seconds: 1800 };
            let report = week_report_with(monday + 6, &rows, today, split);
            same("usage.week", &to_json!(&report.result), &door_result("usage.week"));
        }

        #[test]
        fn usage_apps_is_the_door_answer() {
            let day = d(2026, 12, 13);
            let rows = [
                AppDay::with_key(day, "code", "Visual Studio Code", r"C:\code.exe", false, 2_700_000),
                AppDay::with_key(day, "chrome", "Google Chrome", r"C:\chrome.exe", false, 1_800_000),
            ];
            let cats = CategoryLookup::new(&[cat("code", Category::Work)]);
            let (h, m) = (3_600_000i64, 60_000i64);
            let t8 = 1_797_145_200_000i64;
            let span = |path: &str, name: &str, from: i64, to: i64| AppSpan { executable_path: path.into(), app_name: name.into(), start_ms: from, end_ms: to };
            let spans = [span(r"C:\code.exe", "Visual Studio Code", t8, t8 + 45 * m), span(r"C:\chrome.exe", "Google Chrome", t8 + h, t8 + h + 30 * m)];
            let result = usage_apps_with(&rows, day, day, &cats, 5, &spans);
            same("usage.apps", &to_json!(&result), &door_result("usage.apps"));
            // The door line of a top app is the same as the line of the list.
            let line = top_apps(&rows, day, day, &cats, 5)[0].to_door();
            assert_eq!(to_json!(&line), to_json!(&result.apps[0]));
        }
    }
}
