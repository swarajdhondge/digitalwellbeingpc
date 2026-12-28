//! The day-total the earlier check (the test script): Pulse 2.6.0 goes to Pulse 3 and back. It writes NUMBERS
//! (and, with `--detail`, the dates of days that differ); with real data the test machine never passes `--detail`, so no date, row, name or
//! path of the data is written.
//!
//!     upgrade_check old-days     --folder <2.x folder> --out <json>
//!         the day total of every date as 2.6.0 shows it: `AccumulatedActiveSeconds` of the first `ScreenTimePeriod` row of the date
//!     upgrade_check new-days     --data <Pulse 3 data folder> --out <json>        (the service must be stopped)
//!         `screen_ms` and `imp_ms` of every day of the new file
//!     upgrade_check after-update --pulse2 <folder> [--dw <folder>] --new <new-days json> --out <json> [--detail]
//!         every day total of Pulse 3 against the old folders (data-format 6.6): a day of one folder equals it, a day of both
//!         folders is the sum or one of the two numbers, a day of Pulse 2.x not tracked by Pulse 3 has `screen_ms` = `imp_ms`
//!     upgrade_check after-return --pulse2 <folder> --before <old-days json after the update> --new <new-days json> --out <json> [--detail]
//!         the old file after `pulse export --for-pulse-2`: a day that Pulse 3 did not track is unchanged, a day that it tracked
//!         is within 1 s of what Pulse 3 showed

use pulse_store::{OpenParams, Store, day_text, parse_day_text};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

fn arg(name: &str) -> Option<String> {
    let a: Vec<String> = std::env::args().collect();
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1)).cloned()
}

fn flag(name: &str) -> bool {
    std::env::args().any(|x| x == name)
}

fn need(name: &str) -> String {
    arg(name).unwrap_or_else(|| {
        eprintln!("missing {name}; see the top of examples/upgrade_check.rs");
        std::process::exit(2);
    })
}

fn main() {
    let cmd = std::env::args().nth(1).unwrap_or_default();
    let out = PathBuf::from(need("--out"));
    let result: Result<Value, String> = match cmd.as_str() {
        "old-days" => old_days(Path::new(&need("--folder"))).map(|d| json!({ "days": d })),
        "new-days" => new_days(Path::new(&need("--data"))),
        "after-update" => after_update(),
        "after-return" => after_return(),
        _ => {
            eprintln!("usage: upgrade_check old-days|new-days|after-update|after-return ... (see the top of examples/upgrade_check.rs)");
            std::process::exit(2);
        }
    };
    let text = match &result {
        Ok(v) => serde_json::to_string_pretty(v).expect("json"),
        Err(e) => json!({ "pass": false, "error": e }).to_string(),
    };
    std::fs::write(&out, format!("{text}\n")).expect("write the result");
    println!("{text}");
    std::process::exit(if result.is_ok() { 0 } else { 1 });
}

/// Date text to seconds: the first row of each date, as 2.x reads it. The file is copied first (with a `-wal` file if there is one),
/// so that the old folder is only read.
fn old_days(folder: &Path) -> Result<BTreeMap<String, i64>, String> {
    let db = folder.join("digital_wellbeing.db");
    let scratch = std::env::temp_dir().join(format!("upgrade-check-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).map_err(|e| format!("make the scratch folder: {e}"))?;
    let copy = scratch.join("old.db");
    std::fs::copy(&db, &copy).map_err(|e| format!("copy {}: {e}", db.display()))?;
    let wal = folder.join("digital_wellbeing.db-wal");
    if wal.is_file() {
        std::fs::copy(&wal, scratch.join("old.db-wal")).map_err(|e| format!("copy the wal file: {e}"))?;
    }
    let days = (|| -> Result<BTreeMap<String, i64>, String> {
        let conn = Connection::open_with_flags(&copy, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(|e| format!("open the copy: {e}"))?;
        let mut st = conn
            .prepare("SELECT SessionDate, AccumulatedActiveSeconds FROM ScreenTimePeriod ORDER BY Id")
            .map_err(|e| format!("read ScreenTimePeriod: {e}"))?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)))
            .map_err(|e| format!("read ScreenTimePeriod: {e}"))?;
        let mut map = BTreeMap::new();
        for row in rows {
            let (date, secs) = row.map_err(|e| format!("read a row: {e}"))?;
            if parse_day_text(&date).is_some() {
                map.entry(date).or_insert(secs.unwrap_or(0));
            }
        }
        Ok(map)
    })();
    let _ = std::fs::remove_dir_all(&scratch);
    days
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn new_days(data: &Path) -> Result<Value, String> {
    let store = Store::open(data, &OpenParams::new(now_ms(), 1, "upgrade-check")).map_err(|e| e.to_string())?;
    let users = store.user_ids().map_err(|e| e.to_string())?;
    let mut days: BTreeMap<String, Value> = BTreeMap::new();
    for u in &users {
        for t in store.day_totals(*u, i64::MIN / 4, i64::MAX / 4).map_err(|e| e.to_string())? {
            let e = days.entry(day_text(t.day)).or_insert_with(|| json!({ "screen_ms": 0, "imp_ms": 0 }));
            e["screen_ms"] = json!(e["screen_ms"].as_i64().unwrap_or(0) + t.screen_ms);
            e["imp_ms"] = json!(e["imp_ms"].as_i64().unwrap_or(0) + t.imp_ms);
        }
    }
    Ok(json!({ "users": users.len(), "days": days }))
}

fn read_json(path: &str) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("read {path}: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("parse {path}: {e}"))
}

fn new_map(v: &Value) -> BTreeMap<String, (i64, i64)> {
    v["days"]
        .as_object()
        .map(|m| m.iter().map(|(k, d)| (k.clone(), (d["screen_ms"].as_i64().unwrap_or(0), d["imp_ms"].as_i64().unwrap_or(0)))).collect())
        .unwrap_or_default()
}

fn today_text() -> String {
    let off = i64::from(pulse_service::os::local_offset_min(now_ms()));
    day_text((now_ms() / 1000 + off * 60).div_euclid(86_400))
}

fn after_update() -> Result<Value, String> {
    let detail = flag("--detail");
    let p = old_days(Path::new(&need("--pulse2")))?;
    let d = match arg("--dw") {
        Some(f) => old_days(Path::new(&f))?,
        None => BTreeMap::new(),
    };
    let new = new_map(&read_json(&need("--new"))?);
    let today = today_text();
    let (mut single_equal, mut single_differ, mut joined, mut joined_ok, mut joined_other) = (0, 0, 0, 0, 0);
    let (mut past_screen_differs, mut extra) = (0, 0);
    let mut differing = Vec::new();
    let mut dates: Vec<&String> = p.keys().chain(d.keys()).collect();
    dates.sort();
    dates.dedup();
    for date in &dates {
        let (screen, imp) = new.get(*date).copied().unwrap_or((0, 0));
        match (p.get(*date), d.get(*date)) {
            (Some(a), Some(b)) => {
                joined += 1;
                let sums = [(a + b) * 1000, a * 1000, b * 1000];
                if sums.contains(&imp) {
                    joined_ok += 1;
                } else {
                    joined_other += 1;
                    differing.push(json!({ "date": date, "pulse": a, "dw": b, "new_imp_s": imp / 1000 }));
                }
            }
            (Some(x), None) | (None, Some(x)) => {
                if imp == x * 1000 {
                    single_equal += 1;
                } else {
                    single_differ += 1;
                    differing.push(json!({ "date": date, "old": x, "new_imp_s": imp / 1000 }));
                }
            }
            (None, None) => {}
        }
        if **date != today && screen != imp {
            past_screen_differs += 1;
        }
    }
    for (date, (_, imp)) in &new {
        if *imp > 0 && !p.contains_key(date) && !d.contains_key(date) {
            extra += 1;
        }
    }
    let unexplained = single_differ + joined_other + extra + past_screen_differs;
    let mut v = json!({
        "pass": unexplained == 0 && !dates.is_empty(),
        "days_in_old_folders": dates.len(),
        "days_in_pulse_folder": p.len(),
        "days_in_dw_folder": d.len(),
        "single_folder_days_equal": single_equal,
        "single_folder_days_that_differ": single_differ,
        "joined_days": joined,
        "joined_days_sum_or_one_folder": joined_ok,
        "joined_days_other": joined_other,
        "days_only_in_the_new_file": extra,
        "past_days_where_screen_differs_from_imported": past_screen_differs,
    });
    if detail {
        v["differing_days"] = json!(differing);
    }
    Ok(v)
}

fn after_return() -> Result<Value, String> {
    let detail = flag("--detail");
    let after = old_days(Path::new(&need("--pulse2")))?;
    let before: BTreeMap<String, i64> = read_json(&need("--before"))?["days"]
        .as_object()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_i64().unwrap_or(0))).collect())
        .unwrap_or_default();
    let new = new_map(&read_json(&need("--new"))?);
    let (mut old_same, mut old_changed, mut tracked_ok, mut tracked_bad) = (0, 0, 0, 0);
    let mut tracked_days = 0;
    let mut differing = Vec::new();
    for (date, secs) in &before {
        let (screen, imp) = new.get(date).copied().unwrap_or((0, 0));
        if screen - imp > 0 {
            continue; // a day that Pulse 3 tracked: checked below
        }
        if after.get(date) == Some(secs) {
            old_same += 1;
        } else {
            old_changed += 1;
            differing.push(json!({ "date": date, "before": secs, "after": after.get(date) }));
        }
    }
    for (date, (screen, imp)) in &new {
        if screen - imp <= 0 {
            continue;
        }
        tracked_days += 1;
        let want = screen / 1000;
        match after.get(date) {
            Some(got) if (got - want).abs() <= 1 => tracked_ok += 1,
            got => {
                tracked_bad += 1;
                differing.push(json!({ "date": date, "pulse3_s": want, "pulse2_after": got }));
            }
        }
    }
    let mut v = json!({
        "pass": old_changed == 0 && tracked_bad == 0 && tracked_days > 0,
        "days_before": before.len(),
        "days_after": after.len(),
        "old_days_unchanged": old_same,
        "old_days_changed": old_changed,
        "days_tracked_by_pulse3": tracked_days,
        "tracked_days_within_1_s": tracked_ok,
        "tracked_days_that_differ": tracked_bad,
    });
    if detail {
        v["differing_days"] = json!(differing);
    }
    Ok(v)
}
