//! The table runner of the insights. It reads every file of `tests/insights-tables/` (the format is in
//! `tests/insights-tables/README.md`), gives the rules the rows of the table, and compares the values of the sentence and
//! the plan of the action with the `expect` block. It also holds the tests of the list: the fixed order, at most 3, the
//! dismissals, and the ids against `spec/insights.md`.

use pulse_core::insights::{
    evaluate_week, format_dismissed, is_dismissed, parse_dismissed, visible, week_to_show, with_dismissal, AppMs, Finding, Input,
    LimitIn, Plan, Span, DISMISS_DAYS, INSIGHTS, MAX_SHOWN,
};
use pulse_core::reports::DayTotals;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const MIN: i64 = 60_000;
const DAY: i64 = 86_400_000;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn tables_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/insights-tables")
}

struct Table {
    name: String,
    monday: i64,
    goal: Option<i64>,
    winddown: (i64, i64),
    limits: Vec<LimitIn>,
    names: BTreeMap<String, String>,
    days: Vec<DayTotals>,
    app_days: Vec<AppMs>,
    app_rows: Vec<Span>,
    segs: Vec<Span>,
    focus: Vec<i64>,
    expect: Vec<String>,
}

fn days_of(spec: &str, monday: i64) -> Result<Vec<i64>, String> {
    let bad = || format!("`{spec}` is not a day or a range of days");
    match spec.split_once("..") {
        Some((a, b)) => {
            let (a, b): (i64, i64) = (a.parse().map_err(|_| bad())?, b.parse().map_err(|_| bad())?);
            Ok((a..=b).map(|d| monday + d).collect())
        }
        None => Ok(vec![monday + spec.parse::<i64>().map_err(|_| bad())?]),
    }
}

fn minutes(word: &str) -> Result<i64, String> {
    let n = word.strip_suffix('m').ok_or_else(|| format!("`{word}` is not a number of minutes like 60m"))?;
    Ok(n.parse::<i64>().map_err(|_| format!("`{word}` is not a number of minutes"))? * MIN)
}

fn clock(word: &str) -> Result<i64, String> {
    let (h, m) = word.split_once(':').ok_or_else(|| format!("`{word}` is not a time like 09:30"))?;
    Ok(h.parse::<i64>().map_err(|_| format!("bad hour in `{word}`"))? * 60 * MIN + m.parse::<i64>().map_err(|_| format!("bad minute in `{word}`"))? * MIN)
}

fn keyed<'a>(words: &[&'a str], key: &str) -> Option<&'a str> {
    words.iter().find_map(|w| w.strip_prefix(&format!("{key}=")))
}

fn parse(file_name: &str, text: &str) -> Result<Table, String> {
    let mut t = Table {
        name: String::new(),
        monday: 0,
        goal: None,
        winddown: (21 * 60, 7 * 60),
        limits: Vec::new(),
        names: BTreeMap::new(),
        days: Vec::new(),
        app_days: Vec::new(),
        app_rows: Vec::new(),
        segs: Vec::new(),
        focus: Vec::new(),
        expect: Vec::new(),
    };
    let mut section = 0;
    let mut about = false;
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        match (section, l) {
            (0, "events:") => {
                section = 1;
                continue;
            }
            (1, "expect:") => {
                section = 2;
                continue;
            }
            _ => {}
        }
        if section == 2 {
            t.expect.push(l.to_string());
            continue;
        }
        if section == 0 {
            let (k, v) = l.split_once(':').ok_or_else(|| format!("header line without a colon: `{l}`"))?;
            let v = v.trim();
            match k.trim() {
                "table" => t.name = v.to_string(),
                "about" => about = !v.is_empty(),
                "monday" => t.monday = v.parse().map_err(|_| "monday is not a number".to_string())?,
                other => return Err(format!("unknown header key `{other}`")),
            }
            continue;
        }
        let words: Vec<&str> = l.split_whitespace().collect();
        let repeat: i64 = words.last().and_then(|w| w.strip_prefix('x')).and_then(|n| n.parse().ok()).unwrap_or(1);
        match words[0] {
            "goal" => t.goal = Some(words.get(1).and_then(|w| w.parse().ok()).ok_or("`goal` needs a number of minutes")?),
            "winddown" => {
                let (a, b) = words.get(1).and_then(|w| w.split_once('-')).ok_or("`winddown` needs HH:MM-HH:MM")?;
                t.winddown = (clock(a)? / MIN, clock(b)? / MIN);
            }
            "limit" => {
                let app = words.get(1).ok_or("`limit` needs an app")?.to_string();
                let m: i64 = words.get(2).and_then(|w| w.parse().ok()).ok_or("`limit` needs minutes")?;
                t.limits.push(LimitIn { app, daily_minutes: m, enabled: words.get(3) != Some(&"off") });
            }
            "name" => {
                t.names.insert(words.get(1).ok_or("`name` needs a key")?.to_string(), words[2..].join(" "));
            }
            "day" => {
                let screen = minutes(keyed(&words, "screen").ok_or("`day` needs screen=")?)?;
                let harm = keyed(&words, "harm").map(minutes).transpose()?.unwrap_or(0);
                for day in days_of(words.get(1).ok_or("`day` needs days")?, t.monday)? {
                    t.days.push(DayTotals { day, screen_ms: screen, harm_ms: harm, ..DayTotals::default() });
                }
            }
            "app" => {
                let key = words.get(2).ok_or("`app` needs a key")?.to_string();
                let ms = minutes(words.get(3).ok_or("`app` needs minutes")?)?;
                for day in days_of(words[1], t.monday)? {
                    t.app_days.push(AppMs { day, app: key.clone(), ms });
                }
            }
            "approw" | "seg" => {
                let is_app = words[0] == "approw";
                let start = clock(words.get(2).ok_or("a row needs a start time")?)?;
                let len = minutes(words.get(3).ok_or("a row needs a length")?)?;
                let app = if is_app { words.get(4).filter(|w| **w != "none").map(|w| w.to_string()) } else { None };
                for day in days_of(words[1], t.monday)? {
                    for i in 0..repeat {
                        let s = day * DAY + start + i * len;
                        let span = Span { day, start_ms: s, end_ms: s + len, off_min: 0, app: app.clone() };
                        if is_app {
                            t.app_rows.push(span);
                        } else {
                            t.segs.push(span);
                        }
                    }
                }
            }
            "focus" => t.focus.extend(days_of(words.get(1).ok_or("`focus` needs days")?, t.monday)?),
            other => return Err(format!("unknown line `{other}` in the events block")),
        }
    }
    if format!("{}.table", t.name) != file_name {
        return Err(format!("the table name `{}` does not match the file name `{file_name}`", t.name));
    }
    if !about {
        return Err("header key `about` is missing".to_string());
    }
    Ok(t)
}

fn plan_text(p: &Plan) -> String {
    match p {
        Plan::TimeLimit { app, daily_minutes } => format!("time_limit app={app} daily_minutes={daily_minutes}"),
        Plan::BlockLimit { app } => format!("block_limit app={app}"),
        Plan::BlockWindow { app } => format!("block_window app={app}"),
        Plan::Bedtime => "bedtime".to_string(),
        Plan::FocusSession => "focus_session".to_string(),
        Plan::Break => "break".to_string(),
        Plan::NoAction => "no_action".to_string(),
    }
}

/// Run a table. Returns the ids that it expects to fire, or the problems.
fn run(t: &Table) -> Result<Vec<String>, Vec<String>> {
    let input = Input {
        days: &t.days,
        app_days: &t.app_days,
        app_rows: &t.app_rows,
        screen_segs: &t.segs,
        focus_days: &t.focus,
        limits: &t.limits,
        names: &t.names,
        goal_minutes: t.goal,
        winddown_start_min: t.winddown.0,
        winddown_end_min: t.winddown.1,
    };
    let got = evaluate_week(&input, t.monday);
    let mut problems = Vec::new();
    let mut fired = Vec::new();
    let mut last: Option<&Finding> = None;
    for line in &t.expect {
        let words: Vec<&str> = line.split_whitespace().collect();
        match (words[0], got.as_ref()) {
            ("week", got) if words.get(1) == Some(&"none") => {
                if got.is_some() {
                    problems.push("the week should give nothing (too few days) but it gave a list".to_string());
                }
            }
            (_, None) => problems.push(format!("`{line}`: the week gave nothing")),
            ("finding", Some(list)) => {
                let id = words[1];
                let want: BTreeMap<String, String> =
                    words[2..].iter().filter_map(|w| w.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect();
                match list.iter().find(|f| f.id == id) {
                    None => {
                        problems.push(format!("`{id}` did not fire; the week gave {:?}", list.iter().map(|f| f.id).collect::<Vec<_>>()));
                        last = None;
                    }
                    Some(f) => {
                        if f.args != want {
                            problems.push(format!("`{id}`: the values are {:?}, the table says {want:?}", f.args));
                        }
                        let key = INSIGHTS.iter().find(|d| d.id == id).map(|d| d.text_key);
                        if Some(f.text_key) != key {
                            problems.push(format!("`{id}`: the text key is `{}`", f.text_key));
                        }
                        fired.push(id.to_string());
                        last = Some(f);
                    }
                }
            }
            ("plan", Some(_)) => {
                let want = words[1..].join(" ");
                match last {
                    None => problems.push(format!("`{line}`: no finding before this plan line")),
                    Some(f) => {
                        if plan_text(&f.plan) != want {
                            problems.push(format!("`{}`: the plan is `{}`, the table says `{want}`", f.id, plan_text(&f.plan)));
                        }
                    }
                }
            }
            ("none", Some(list)) => {
                if list.iter().any(|f| f.id == words[1]) {
                    problems.push(format!("`{}` fired, the table says it must not", words[1]));
                }
            }
            (other, _) => problems.push(format!("unknown expect line `{other}`")),
        }
    }
    if problems.is_empty() { Ok(fired) } else { Err(problems) }
}

fn all_tables() -> Vec<(String, Table)> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(tables_dir())
        .expect("the folder tests/insights-tables")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "table"))
        .collect();
    files.sort();
    files
        .into_iter()
        .map(|p| {
            let name = p.file_name().expect("a name").to_string_lossy().into_owned();
            let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{name}: {e}"));
            let table = parse(&name, &text).unwrap_or_else(|e| panic!("{name}: {e}"));
            (name, table)
        })
        .collect()
}

#[test]
fn insights_every_table_gives_the_values_and_the_action_it_says() {
    let mut problems = Vec::new();
    let tables = all_tables();
    assert!(tables.len() >= 12, "only {} tables", tables.len());
    for (name, t) in &tables {
        if let Err(p) = run(t) {
            problems.extend(p.into_iter().map(|x| format!("{name}: {x}")));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

///, the wrong way: each insight has a table of its own that expects it to fire.
#[test]
fn insights_every_insight_of_the_code_has_a_table_that_expects_it() {
    let mut expected: BTreeSet<String> = BTreeSet::new();
    for (_, t) in all_tables() {
        expected.extend(run(&t).unwrap_or_default());
    }
    for d in &INSIGHTS {
        assert!(expected.contains(d.id), "no table expects `{}` to fire", d.id);
    }
}

///, the wrong way: "an insight that is not on the approved list". The ids of the code are the ids of the table of
/// section 4 of `spec/insights.md`, in its order, with its text keys.
#[test]
fn insights_insight_ids_are_the_ids_of_the_spec() {
    let text = std::fs::read_to_string(repo().join("spec/insights.md")).expect("spec/insights.md");
    let section: String = text.split("## 4.").nth(1).expect("section 4").split("\n## 5.").next().expect("end of section 4").to_string();
    let mut spec: Vec<(String, String)> = Vec::new();
    for line in section.lines().filter(|l| l.starts_with("| ")) {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        if cells.len() > 3 && cells[1].parse::<usize>().is_ok() {
            spec.push((cells[2].trim_matches('`').to_string(), cells[3].trim_matches('`').to_string()));
        }
    }
    let code: Vec<(String, String)> = INSIGHTS.iter().map(|d| (d.id.to_string(), d.text_key.to_string())).collect();
    assert_eq!(code, spec, "the insights of the code and the table of spec/insights.md differ");
}

/// Every text key of an insight is in the English texts.
#[test]
fn insights_every_text_key_is_in_the_english_texts() {
    let en: BTreeMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(repo().join("texts/en.json")).expect("texts/en.json")).expect("valid json");
    for d in &INSIGHTS {
        assert!(en.contains_key(d.text_key), "texts/en.json has no `{}`", d.text_key);
    }
}

fn finding(id: &'static str) -> Finding {
    let d = INSIGHTS.iter().find(|d| d.id == id).expect("an id of the list");
    Finding { id: d.id, text_key: d.text_key, args: BTreeMap::new(), plan: Plan::NoAction }
}

#[test]
fn insights_the_list_is_in_the_fixed_order_and_shows_at_most_three() {
    // Given in any order, ten findings come out in the order of the spec, three of them.
    let mut all: Vec<Finding> = INSIGHTS.iter().rev().map(|d| finding(d.id)).collect();
    let shown = visible(all.clone(), &[], 20_800);
    assert_eq!(MAX_SHOWN, 3);
    assert_eq!(shown.iter().map(|f| f.id).collect::<Vec<_>>(), ["limit_passed", "goal_streak", "late_night"]);
    // With the first one dismissed, the next one takes its place.
    let shown = visible(all.clone(), &[("limit_passed".to_string(), 20_800)], 20_800);
    assert_eq!(shown.iter().map(|f| f.id).collect::<Vec<_>>(), ["goal_streak", "late_night", "late_app"]);
    // Fewer findings than three are all shown.
    all.truncate(2);
    assert_eq!(visible(all, &[], 20_800).len(), 2);
}

#[test]
fn insights_a_dismissed_one_comes_back_after_7_days() {
    assert_eq!(DISMISS_DAYS, 7);
    let list = vec![("no_break".to_string(), 20_800)];
    for today in 20_800..20_807 {
        assert!(is_dismissed(&list, "no_break", today), "day {today} is still hidden");
    }
    assert!(!is_dismissed(&list, "no_break", 20_807), "the 7th day after, it shows again");
    assert!(!is_dismissed(&list, "late_night", 20_800), "another id is not hidden");
    let findings = vec![finding("no_break"), finding("loud_days")];
    assert_eq!(visible(findings.clone(), &list, 20_806).len(), 1);
    assert_eq!(visible(findings, &list, 20_807).len(), 2);
}

#[test]
fn insights_the_dismissed_setting_round_trips_and_forgets_the_old() {
    let list = with_dismissal(&with_dismissal(&[], "no_break", 20_795), "late_night", 20_800);
    // A newer dismissal of the same id replaces the older one.
    let list = with_dismissal(&list, "no_break", 20_801);
    assert_eq!(format_dismissed(&list, 20_801), "late_night=20800;no_break=20801");
    assert_eq!(parse_dismissed("late_night=20800;no_break=20801"), vec![("late_night".to_string(), 20_800), ("no_break".to_string(), 20_801)]);
    // A dismissal that ended is not written again.
    assert_eq!(format_dismissed(&list, 20_807), "no_break=20801");
    // Text that is not of the shape is left out.
    assert_eq!(parse_dismissed("x;=5;y=abc;z=7"), vec![("z".to_string(), 7)]);
    assert!(parse_dismissed("").is_empty());
}

#[test]
fn insights_the_week_to_show_is_this_week_or_the_one_before() {
    // Monday 2026-12-07 is day 20794. A week needs 3 days with screen time.
    let day = |d: i64| DayTotals { day: d, screen_ms: 3_600_000, ..DayTotals::default() };
    let names = BTreeMap::new();
    let make = |days: &[DayTotals]| {
        let input = Input {
            days,
            app_days: &[],
            app_rows: &[],
            screen_segs: &[],
            focus_days: &[],
            limits: &[],
            names: &names,
            goal_minutes: None,
            winddown_start_min: 1260,
            winddown_end_min: 420,
        };
        (week_to_show(&input, 20_801), week_to_show(&input, 20_796))
    };
    // On Monday 2026-12-14 (day 20801) with only the new Monday: the week before. On Wednesday 2026-12-09 with 3 days: this week.
    let rows = vec![day(20_794), day(20_795), day(20_796), day(20_801)];
    assert_eq!(make(&rows), (20_794, 20_794));
    let rows = vec![day(20_794), day(20_795), day(20_801), day(20_802), day(20_803)];
    assert_eq!(make(&rows), (20_801, 20_787), "20 801 has three days; 20 794 has two");
}
