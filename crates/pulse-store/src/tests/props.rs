//! A seeded random test (no outside crate) and the synthetic year of the intent check.

use super::*;
use crate::synth::{Rng, SynthParams, write_synthetic_days};
use std::collections::BTreeMap;

fn sum(c: &rusqlite::Connection, q: &str) -> i64 {
    c.query_row(q, [], |r| r.get::<_, Option<i64>>(0)).unwrap().unwrap_or(0)
}

/// The totals against a plain sum over the rows, written here again and not taken from the store's own check.
fn independent_check(env: &Env) {
    let c = &env.store.reader.conn;
    assert_eq!(
        sum(c, "SELECT sum(app_ms) FROM day_total"),
        sum(c, "SELECT sum(end_ms - start_ms) FROM app_use WHERE flags & 1 = 0")
    );
    assert_eq!(
        sum(c, "SELECT sum(screen_ms) FROM day_total"),
        sum(c, "SELECT sum(end_ms - start_ms) FROM screen_seg WHERE flags & 1 = 0")
    );
    assert_eq!(
        sum(c, "SELECT sum(segs) FROM day_total"),
        sum(c, "SELECT count(*) FROM screen_seg WHERE flags & 1 = 0")
    );
    assert_eq!(
        sum(c, "SELECT sum(listen_ms) FROM day_total"),
        sum(c, "SELECT sum(listen_ms) FROM sound_use WHERE flags & 1 = 0")
    );
    assert_eq!(
        sum(c, "SELECT sum(harm_ms) FROM day_total"),
        sum(c, "SELECT sum(harm_ms) FROM sound_use WHERE flags & 1 = 0")
    );
    assert_eq!(
        sum(c, "SELECT sum(focus_n) FROM day_total"),
        sum(c, "SELECT count(*) FROM focus_session WHERE flags & 1 = 0 AND completed = 1")
    );
    assert_eq!(
        sum(c, "SELECT sum(focus_ms) FROM day_total"),
        sum(c, "SELECT sum(end_ms - start_ms) FROM focus_session WHERE flags & 1 = 0 AND completed = 1")
    );
    assert_eq!(
        sum(c, "SELECT sum(ms) FROM day_app"),
        sum(c, "SELECT sum(end_ms - start_ms) FROM app_use WHERE flags & 1 = 0")
    );
    assert_eq!(sum(c, "SELECT sum(n) FROM day_app"), sum(c, "SELECT count(*) FROM app_use WHERE flags & 1 = 0"));
    assert_eq!(
        sum(c, "SELECT sum(ms) FROM day_site"),
        sum(c, "SELECT sum(end_ms - start_ms) FROM web_use WHERE flags & 1 = 0")
    );
    // no usage row is left whose day has no total row, and no total row of a day without rows
    assert_eq!(
        sum(
            c,
            "SELECT count(*) FROM day_total t WHERE NOT EXISTS (SELECT 1 FROM app_use r WHERE r.user_id = t.user_id AND r.day = t.day AND r.flags & 1 = 0) \
                AND NOT EXISTS (SELECT 1 FROM screen_seg r WHERE r.user_id = t.user_id AND r.day = t.day AND r.flags & 1 = 0) \
                AND NOT EXISTS (SELECT 1 FROM web_use r WHERE r.user_id = t.user_id AND r.day = t.day AND r.flags & 1 = 0) \
                AND NOT EXISTS (SELECT 1 FROM sound_use r WHERE r.user_id = t.user_id AND r.day = t.day AND r.flags & 1 = 0) \
                AND NOT EXISTS (SELECT 1 FROM focus_session r WHERE r.user_id = t.user_id AND r.day = t.day AND r.flags & 1 = 0)"
        ),
        0,
        "a total row of a day that has no closed row"
    );
}

struct Model {
    /// The rows that the test believes are open: (user, table) to (row, start).
    open: BTreeMap<(i64, UsageTable), (RowRef, i64, i32)>,
}

#[test]
fn totals_equal_the_sum_of_rows_after_a_random_series_of_opens_closes_deletes_and_retention() {
    let mut env = Env::new("prop");
    let u1 = env.user;
    let u2 = env.store.user_for_system(1, "S-1-5-21-111-222-333-1002", NOW).unwrap().id;
    let users = [u1, u2];
    let offsets = [0i32, 60, -300, 330];

    let start_day = 20_000;
    let mut t = at(start_day, 6, 0);
    let mut rng = Rng(0xC0FFEE);
    let mut m = Model { open: BTreeMap::new() };
    let mut counts = BTreeMap::new();
    let mut bump = |k: &'static str| *counts.entry(k).or_insert(0u32) += 1;

    for step in 0..900 {
        let today = local_day(t, 0);
        let w = When { now_ms: t, today };
        let op = rng.range(0, 100);
        match op {
            0..=29 => {
                // open a row
                let user = users[rng.range(0, 2) as usize];
                let table = UsageTable::ALL[rng.range(0, 5) as usize];
                if m.open.contains_key(&(user, table)) {
                    continue;
                }
                let off = offsets[rng.range(0, 4) as usize];
                // the small ids are looked up at each use: a delete can sweep an app that no row uses any more
                let a = rng.range(0, 6);
                let detail = match table {
                    UsageTable::AppUse => NewDetail::App {
                        app_id: env.store.app_id(&format!("app{a}"), &format!("App {a}"), "").unwrap(),
                    },
                    UsageTable::ScreenSeg => NewDetail::Screen,
                    UsageTable::WebUse => NewDetail::Web {
                        app_id: env.store.app_id(&format!("app{a}"), &format!("App {a}"), "").unwrap(),
                        site_id: env.store.site_id(&format!("site{}.example", rng.range(0, 3))).unwrap(),
                    },
                    UsageTable::SoundUse => NewDetail::Sound {
                        audio_id: env.store.audio_id(&format!("Device {}", rng.range(0, 2)), 1).unwrap(),
                    },
                    UsageTable::FocusSession => NewDetail::Focus { planned_min: 25, level: rng.range(0, 3) },
                };
                let r = env
                    .store
                    .transaction(|tx| tx.open_row(&NewRow { user, start_ms: t, off_min: off, detail }))
                    .unwrap();
                m.open.insert((user, table), (r, t, off));
                bump("open");
            }
            30..=44 => {
                // note last seen of every open row (one batch)
                let rows: Vec<_> = m.open.values().map(|(r, s, _)| (*r, *s)).collect();
                env.store
                    .transaction(|tx| {
                        for (r, s) in &rows {
                            let seen = t.max(*s).min(*s + DAY_MS);
                            tx.set_last_seen(r, seen)?;
                        }
                        Ok(())
                    })
                    .unwrap();
                bump("touch");
            }
            45..=74 => {
                // close an open row, never across the local midnight of its start (the core cuts there)
                if m.open.is_empty() {
                    continue;
                }
                let key = *m.open.keys().nth(rng.range(0, m.open.len() as i64) as usize).unwrap();
                let (r, s, off) = m.open.remove(&key).unwrap();
                let midnight = (local_day(s, off) + 1) * DAY_MS - off as i64 * 60_000;
                let end = t.max(s).min(midnight);
                let dur = end - s;
                let close = Close {
                    end_ms: end,
                    reason: [CloseReason::Normal, CloseReason::Normal, CloseReason::Clock][rng.range(0, 3) as usize],
                    sound: (r.table == UsageTable::SoundUse).then(|| {
                        let listen = if dur > 0 { rng.range(0, dur + 1) } else { 0 };
                        SoundStats {
                            avg_vol: 0.4,
                            max_spl: 70.0,
                            listen_ms: listen,
                            harm_ms: if listen > 0 { rng.range(0, listen + 1) } else { 0 },
                            was_harmful: false,
                        }
                    }),
                    focus: (r.table == UsageTable::FocusSession).then(|| FocusStats {
                        planned_min: 25,
                        level: 0,
                        completed: rng.range(0, 3) != 0,
                        warnings: 1,
                        overrides: 0,
                    }),
                };
                match env.store.transaction(|tx| tx.close_row(&r, &close)) {
                    Ok(_) => bump("close"),
                    Err(StoreError::RowNotOpen { .. }) => {
                        panic!("the model says {r:?} is open, the store says it is not")
                    }
                    Err(e) => panic!("close failed: {e}"),
                }
            }
            75..=84 => {
                t += rng.range(1_000, 20 * 60_000);
                if rng.range(0, 8) == 0 {
                    t += rng.range(1, 4) * DAY_MS;
                }
                bump("time");
            }
            85..=89 => {
                let from = rng.range(start_day, today + 1);
                let to = (from + rng.range(0, 3)).min(today);
                let user = users[rng.range(0, 2) as usize];
                let rep = env.store.delete_range(user, from, to, &w).unwrap();
                for r in &rep.open_rows_deleted {
                    m.open.retain(|_, (o, _, _)| o != r);
                }
                bump("delete_range");
            }
            90..=92 => {
                let user = users[rng.range(0, 2) as usize];
                let rep = env.store.forget_today(user, &w).unwrap();
                for r in &rep.open_rows_deleted {
                    m.open.retain(|_, (o, _, _)| o != r);
                }
                m.open.retain(|(u, _), _| *u != user);
                bump("forget_today");
            }
            93..=95 => {
                let months = rng.range(0, 3);
                env.store.set_setting(0, "retention.months", Some(SettingValue::Int(months)), t).unwrap();
                let rep = env.store.run_retention(&w).unwrap();
                for r in &rep.open_rows_deleted {
                    m.open.retain(|_, (o, _, _)| o != r);
                }
                bump("retention");
            }
            96 => {
                let user = users[rng.range(0, 2) as usize];
                let rep = env.store.delete_all(user, &w).unwrap();
                for r in &rep.open_rows_deleted {
                    m.open.retain(|_, (o, _, _)| o != r);
                }
                bump("delete_all");
            }
            97 => {
                env = env.crash(); // no clean stop: the repair closes every open row at its last seen time
                m.open.clear();
                bump("crash");
            }
            98 => {
                // a clean stop that leaves rows open: the next start repairs them like after a crash
                env = env.restart();
                m.open.clear();
                bump("restart");
            }
            _ => {
                let _ = env.store.daily_safety_copy_if_due(&w).unwrap();
                bump("copy");
            }
        }
        let bad = env.store.totals_mismatches().unwrap();
        assert!(bad.is_empty(), "step {step}, op {op}: {bad:?}");
        // the open rows of the store are exactly the ones of the model
        let mut in_store: Vec<RowRef> =
            users.iter().flat_map(|u| env.store.open_rows(*u).unwrap()).map(|r| r.row_ref()).collect();
        let mut in_model: Vec<RowRef> = m.open.values().map(|(r, _, _)| *r).collect();
        in_store.sort_by_key(|r| (r.table, r.id));
        in_model.sort_by_key(|r| (r.table, r.id));
        assert_eq!(in_store, in_model, "step {step}, op {op}");
        if step % 100 == 99 {
            independent_check(&env);
        }
    }
    independent_check(&env);
    println!("random series: {counts:?}");
    // every kind of step ran at least a few times, so the test proves what it says
    for k in ["open", "touch", "close", "time", "delete_range", "forget_today", "retention", "delete_all", "crash"] {
        assert!(counts.get(k).copied().unwrap_or(0) >= 3, "the series did not run `{k}` enough: {counts:?}");
    }
    assert!(counts.values().sum::<u32>() >= 200);
}

#[test]
fn one_synthetic_year_with_the_assumptions_of_the_spec() {
    let dir = TestDir::new("year");
    let mut store = Store::open(&dir, &params()).unwrap();
    let user = store.user_for_system(1, "S-1-5-21-111-222-333-1001", NOW).unwrap().id;
    let p = SynthParams::spec_year();
    let t = std::time::Instant::now();
    let rep = write_synthetic_days(&mut store, user, &p).unwrap();
    println!("year written in {:.1} s: {rep:?}", t.elapsed().as_secs_f64());
    assert_eq!(store.totals_mismatches().unwrap(), Vec::<String>::new());
    store.close().unwrap();
    let size = std::fs::metadata(dir.join(DB_NAME)).unwrap().len();
    println!("year_file_bytes={size} ({:.2} MB)", size as f64 / 1_000_000.0);
    assert!(rep.app_rows > 140_000 && rep.app_rows < 160_000, "{rep:?}");
    assert!(size > 1_000_000, "a year of rows cannot fit in {size} bytes");
}

#[test]
fn an_app_made_by_a_rule_takes_the_name_of_its_first_sighting() {
    let dir = TestDir::new("rule-name");
    let mut store = Store::open(&dir, &params()).unwrap();
    // a limit is set before the app is ever seen: placeholder name, no path
    store.app_id("winver", "Winver", "").unwrap();
    // the helper sees it: the name of the sighting wins, once
    store.app_id("winver", "Version Reporter Applet", "C:\\Windows\\System32\\winver.exe").unwrap();
    assert_eq!(store.app_by_key("winver").unwrap().unwrap().name, "Version Reporter Applet");
    // a seen app keeps its name
    store.app_id("winver", "Other", "C:\\Windows\\System32\\winver.exe").unwrap();
    assert_eq!(store.app_by_key("winver").unwrap().unwrap().name, "Version Reporter Applet");
    // a sighting with no path does not replace the placeholder
    store.app_id("calc", "Calc", "").unwrap();
    store.app_id("calc", "Calculator", "").unwrap();
    assert_eq!(store.app_by_key("calc").unwrap().unwrap().name, "Calc");
}
