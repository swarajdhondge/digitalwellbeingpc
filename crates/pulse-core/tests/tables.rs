//! The table runner (part E). It reads every file of `tests/tables/`, drives the fake system part and the
//! counting core with the events of the table, and compares the rows and the seconds with the `expect` block. The
//! format is in `tests/tables/README.md`.

mod common;

use common::*;
use pulse_core::counting::{flags, Moment, RowTable};
use pulse_core::time::{format_local, local_day, parse_day, parse_local};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// One expected row.
#[derive(Debug)]
struct ExpRow {
    key: Option<String>,
    start_ms: i64,
    end_ms: i64,
    off_min: i32,
    flags: u32,
    name: Option<String>,
}

#[derive(Debug, Default)]
struct Expect {
    screen_ms: BTreeMap<i64, i64>,
    screen_rows: Vec<ExpRow>,
    app_rows: Vec<ExpRow>,
    app_ms: BTreeMap<(i64, String), i64>,
}

#[derive(Debug)]
struct Table {
    tolerance_ms: i64,
    start: Moment,
    until_mono: u64,
    timer_on: bool,
    crash: Option<(u64, Moment)>,
    events: String,
    lost_lines: Vec<usize>,
    expect: Expect,
}

/// Seconds as text ("340", "12.5") to milliseconds.
fn parse_seconds(text: &str) -> Result<i64, String> {
    let (whole, frac) = match text.split_once('.') {
        Some((w, f)) => (w, f),
        None => (text, ""),
    };
    if frac.len() > 3 {
        return Err(format!("`{text}`: at most 3 digits after the point"));
    }
    let w: i64 = whole.parse().map_err(|_| format!("`{text}` is not a number of seconds"))?;
    let f: i64 = if frac.is_empty() {
        0
    } else {
        format!("{frac:0<3}").parse().map_err(|_| format!("`{text}` is not a number of seconds"))?
    };
    Ok(w * 1000 + f)
}

fn parse_row(words: &[&str], with_key: bool) -> Result<ExpRow, String> {
    let mut i = 0;
    let key = if with_key {
        i = 1;
        Some(words.first().ok_or("a row needs an app key")?.to_string())
    } else {
        None
    };
    let (start_ms, off_min) = parse_local(words.get(i).ok_or("a row needs a start")?)?;
    let (end_ms, end_off) = parse_local(words.get(i + 1).ok_or("a row needs an end")?)?;
    if end_off != off_min {
        return Err("the start and the end of a row must have the same offset (one row has one offset)".to_string());
    }
    let mut row_flags = 0;
    let mut name = None;
    for w in &words[i + 2..] {
        match *w {
            "crash" => row_flags |= flags::CRASH,
            "clock" => row_flags |= flags::CLOCK,
            other => match other.strip_prefix("name=") {
                Some(n) => name = Some(n.replace('_', " ")),
                None => return Err(format!("unknown word `{other}` at the end of a row")),
            },
        }
    }
    Ok(ExpRow { key, start_ms, end_ms, off_min, flags: row_flags, name })
}

fn parse_table(file_name: &str, text: &str) -> Result<Table, String> {
    let mut header: BTreeMap<String, String> = BTreeMap::new();
    let mut events: Vec<&str> = Vec::new();
    let mut expect_lines: Vec<&str> = Vec::new();
    let mut section = 0; // 0 header, 1 events, 2 expect
    for line in text.lines() {
        let t = line.trim();
        match (section, t) {
            (0, "events:") => section = 1,
            (1, "expect:") => section = 2,
            (0, _) => {
                if t.is_empty() || t.starts_with('#') {
                    continue;
                }
                let (k, v) = t.split_once(':').ok_or_else(|| format!("header line without a colon: `{t}`"))?;
                if header.insert(k.trim().to_string(), v.trim().to_string()).is_some() {
                    return Err(format!("header key `{}` twice", k.trim()));
                }
            }
            (1, _) => events.push(line),
            _ => expect_lines.push(line),
        }
    }
    let get = |k: &str| header.get(k).cloned().ok_or_else(|| format!("header key `{k}` is missing"));
    let num = |k: &str| -> Result<i64, String> { get(k)?.parse::<i64>().map_err(|_| format!("`{k}` is not a number")) };
    let name = get("table")?;
    if format!("{name}.table") != file_name {
        return Err(format!("the table name `{name}` does not match the file name `{file_name}`"));
    }
    let start = Moment { mono_ms: num("start_mono")? as u64, utc_ms: num("start_wall")?, offset_min: num("start_off")? as i32 };
    let crash = match header.get("crash_mono") {
        Some(c) => Some((
            c.parse::<u64>().map_err(|_| "crash_mono is not a number".to_string())?,
            Moment { mono_ms: num("restart_mono")? as u64, utc_ms: num("restart_wall")?, offset_min: num("restart_off")? as i32 },
        )),
        None => None,
    };
    let timer_on = match get("timer")?.as_str() {
        "on" => true,
        "off" => false,
        other => return Err(format!("timer must be on or off, found `{other}`")),
    };
    // The events block is the script text of the fake. A line that ends with `!lost` is a line whose event is lost.
    let mut lost_lines = Vec::new();
    let mut script_lines = Vec::new();
    for (i, l) in events.iter().enumerate() {
        match l.trim_end().strip_suffix("!lost") {
            Some(rest) => {
                lost_lines.push(i + 1);
                script_lines.push(rest.trim_end().to_string());
            }
            None => script_lines.push(l.to_string()),
        }
    }
    let mut expect = Expect::default();
    for l in expect_lines {
        let t = l.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let words: Vec<&str> = t.split_whitespace().collect();
        match words[0] {
            "screen" => {
                if words.len() != 3 {
                    return Err(format!("`{t}`: expected `screen <date> <seconds>`"));
                }
                expect.screen_ms.insert(parse_day(words[1])?, parse_seconds(words[2])?);
            }
            "app_secs" => {
                if words.len() != 4 {
                    return Err(format!("`{t}`: expected `app_secs <date> <app> <seconds>`"));
                }
                expect.app_ms.insert((parse_day(words[1])?, words[2].to_string()), parse_seconds(words[3])?);
            }
            "screen_row" => expect.screen_rows.push(parse_row(&words[1..], false)?),
            "app_row" => expect.app_rows.push(parse_row(&words[1..], true)?),
            other => return Err(format!("unknown expect line `{other}`")),
        }
    }
    Ok(Table {
        tolerance_ms: num("tolerance_ms")?,
        start,
        until_mono: num("until_mono")? as u64,
        timer_on,
        crash,
        events: script_lines.join("\n"),
        lost_lines,
        expect,
    })
}

/// Run a table and compare. Returns the number of numbers compared.
fn run_table(t: &Table) -> Result<usize, String> {
    let mut rig = Rig::new(&t.events, &t.lost_lines);
    rig.timer_on = t.timer_on;
    rig.start(t.start);
    match &t.crash {
        Some((crash_mono, restart)) => {
            rig.run_until(*crash_mono);
            rig.crash();
            rig.restart(*restart);
            rig.timer_on = t.timer_on;
        }
        None => {}
    }
    rig.run_until(t.until_mono);
    rig.stop();

    let mut compared = 0usize;
    let mut problems: Vec<String> = Vec::new();
    let tol = t.tolerance_ms;
    let mut check = |what: String, want: i64, got: i64| {
        compared += 1;
        if (want - got).abs() > tol {
            problems.push(format!("{what}: expected {want} ms, got {got} ms (tolerance {tol} ms)"));
        }
    };

    // Seconds per local day.
    let mut days: Vec<i64> = t.expect.screen_ms.keys().chain(rig.sink.screen_ms.keys()).copied().collect();
    days.sort();
    days.dedup();
    for d in days {
        let want = t.expect.screen_ms.get(&d).copied().unwrap_or(0);
        check(format!("screen time of day {d}"), want, rig.sink.screen_of(d));
    }
    let mut keys: Vec<(i64, String)> = t.expect.app_ms.keys().chain(rig.sink.app_ms.keys()).cloned().collect();
    keys.sort();
    keys.dedup();
    for k in keys {
        let want = t.expect.app_ms.get(&k).copied().unwrap_or(0);
        check(format!("app time of {} on day {}", k.1, k.0), want, rig.sink.app_of(k.0, &k.1));
    }

    // Rows.
    for r in rig.sink.rows.iter() {
        if r.open {
            problems.push(format!("a row is still open at the end: {r:?}"));
        }
        if r.day != local_day(r.start_ms, r.off_min) {
            problems.push(format!("the day of a row is wrong: {r:?}"));
        }
    }
    let mut compare_rows = |label: &str, want: &[ExpRow], got: Vec<&Rec>, with_key: bool| {
        if want.len() != got.len() {
            problems.push(format!(
                "{label}: expected {} rows, got {}: {:?}",
                want.len(),
                got.len(),
                got.iter().map(|r| (format_local(r.start_ms, r.off_min), format_local(r.end_ms, r.off_min), r.flags)).collect::<Vec<_>>()
            ));
            return;
        }
        for (i, (w, g)) in want.iter().zip(got.iter()).enumerate() {
            let at = format!("{label} {}", i + 1);
            if with_key && w.key.as_deref() != g.app.as_ref().map(|a| a.key.as_str()) {
                problems.push(format!("{at}: expected app {:?}, got {:?}", w.key, g.app.as_ref().map(|a| a.key.as_str())));
            }
            if let (Some(n), Some(a)) = (&w.name, &g.app) {
                if *n != a.name {
                    problems.push(format!("{at}: expected name `{n}`, got `{}`", a.name));
                }
            }
            if w.off_min != g.off_min {
                problems.push(format!("{at}: expected offset {}, got {}", w.off_min, g.off_min));
            }
            if w.flags != g.flags {
                problems.push(format!("{at}: expected flags {}, got {}", w.flags, g.flags));
            }
            for (what, want_ms, got_ms) in [("start", w.start_ms, g.start_ms), ("end", w.end_ms, g.end_ms)] {
                compared += 1;
                if (want_ms - got_ms).abs() > tol {
                    problems.push(format!(
                        "{at} {what}: expected {}, got {}",
                        format_local(want_ms, w.off_min),
                        format_local(got_ms, g.off_min)
                    ));
                }
            }
        }
    };
    compare_rows("app row", &t.expect.app_rows, rig.sink.app_rows(), true);
    if !t.expect.screen_rows.is_empty() {
        compare_rows("screen row", &t.expect.screen_rows, rig.sink.screen_rows(), false);
    }
    // A table with app rows must list all of them, and every screen row has no app.
    for r in rig.sink.rows.iter() {
        if (r.table == RowTable::ScreenSeg) != r.app.is_none() {
            problems.push(format!("a row has the wrong app field: {r:?}"));
        }
    }
    if problems.is_empty() { Ok(compared) } else { Err(problems.join("\n    ")) }
}

mod counting {
    use super::*;

    fn table_files() -> Vec<PathBuf> {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("tables");
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
            .map(|e| e.expect("a directory entry").path())
            .filter(|p| p.extension().is_some_and(|x| x == "table"))
            .collect();
        files.sort();
        files
    }

    /// Every table of `tests/tables/` runs and matches its `expect` block exactly (the tolerance of a table is in
    /// the table, default 0).
    #[test]
    fn every_table_passes() {
        let files = table_files();
        assert!(files.len() >= 20, "expected at least 20 tables, found {}", files.len());
        let mut failures = Vec::new();
        let mut compared = 0;
        for f in &files {
            let file_name = f.file_name().unwrap().to_string_lossy().to_string();
            let text = std::fs::read_to_string(f).unwrap_or_else(|e| panic!("cannot read {file_name}: {e}"));
            match parse_table(&file_name, &text).and_then(|t| run_table(&t)) {
                Ok(n) => compared += n,
                Err(e) => failures.push(format!("{file_name}:\n    {e}")),
            }
        }
        assert!(failures.is_empty(), "{} of {} tables failed:\n{}", failures.len(), files.len(), failures.join("\n"));
        eprintln!("tables: {}, numbers compared: {compared}", files.len());
        assert!(compared >= 100, "only {compared} numbers were compared");
    }

    /// The table format is read exactly: a wrong table is an error, not a pass.
    #[test]
    fn a_broken_table_is_refused() {
        assert!(parse_table("x.table", "table: y\n").is_err(), "the name must match the file");
        assert!(parse_table("x.table", "table: x\n").is_err(), "the other keys are required");
        assert_eq!(parse_seconds("12.5").unwrap(), 12_500);
        assert_eq!(parse_seconds("0.05").unwrap(), 50);
        assert!(parse_seconds("1.2345").is_err());
        assert!(parse_row(&["code", "2026-12-12T09:00:00+01:00", "2026-12-12T09:10:00+02:00"], true).is_err());
        assert!(parse_row(&["code", "2026-12-12T09:00:00+01:00", "2026-12-12T09:10:00+01:00", "weird"], true).is_err());
    }
}
