//!, the numbers through the door: a service that starts on a 2.x folder shows the old days, the old goal and the
//! old limit with the calls that a person reads (`usage.range`, `usage.week`, `usage.apps`, `rules.get`), and the day of
//! the import shows the imported seconds plus the seconds that Pulse 3 counts itself.

mod common;

use common::*;
use pulse_store::import::{hash_folder, ImportSource, LABEL_PULSE};
use serde_json::json;

/// The start of 2026-12-12, 08:00 local (UTC+1): the last day of the fixture.
const START: i64 = T0_UTC - 86_400_000;

fn days_of(r: &serde_json::Value) -> Vec<(String, i64)> {
    result_of(r)["days"]
        .as_array()
        .expect("days")
        .iter()
        .map(|d| (d["day"].as_str().expect("day").to_string(), d["screen_seconds"].as_i64().expect("seconds")))
        .collect()
}

#[test]
fn imported_days_goal_and_limit_are_what_the_old_folder_had() {
    let old = test_dir("door-old");
    let facts = old2x::make_folder(&old, old2x::LAST_DAY, 14);
    let before = hash_folder(&old).expect("hash the old folder");
    let rig = Rig::start_in(&test_dir("door-new"), START, |c| {
        c.import_sources = vec![ImportSource { label: LABEL_PULSE, dir: old.clone() }];
    });
    let mut door = rig.sock();
    door.hello(rig.svc(), "cli");

    // Day by day: `usage.range` equals the seconds of the 2.x day rows.
    let range = door.call(rig.svc(), "usage.range", json!({ "from": "2026-11-29", "to": "2026-12-12" }));
    let want: Vec<(String, i64)> = facts.iter().map(|d| (d.day.clone(), d.screen_seconds)).collect();
    assert_eq!(days_of(&range), want);
    assert_eq!(result_of(&range)["total_seconds"].as_i64(), Some(facts.iter().map(|d| d.screen_seconds).sum()));

    // The week of 2026-12-07 to 2026-12-13 and the week before it.
    let week = door.call(rig.svc(), "usage.week", json!({ "date": "2026-12-12" }));
    let w = result_of(&week);
    let in_week: i64 = facts.iter().filter(|d| d.day.as_str() >= "2026-12-07").map(|d| d.screen_seconds).sum();
    let last_week: i64 = facts.iter().filter(|d| d.day.as_str() >= "2026-11-30" && d.day.as_str() < "2026-12-07").map(|d| d.screen_seconds).sum();
    assert_eq!(w["total_seconds"].as_i64(), Some(in_week));
    assert_eq!(w["last_week_seconds"].as_i64(), Some(last_week));

    // The apps of one day: the sum of its rows.
    let day = facts.iter().find(|d| d.day == "2026-12-10").expect("a fixture day");
    let apps = door.call(rig.svc(), "usage.apps", json!({ "from": "2026-12-10", "to": "2026-12-10", "top": 5 }));
    let list: Vec<(String, i64)> = result_of(&apps)["apps"]
        .as_array()
        .expect("apps")
        .iter()
        .map(|a| (a["name"].as_str().expect("name").to_string(), a["seconds"].as_i64().expect("seconds")))
        .collect();
    assert_eq!(list, vec![("Visual Studio Code".to_string(), day.code_seconds), ("Google Chrome".to_string(), day.chrome_seconds)]);

    // The goal and the limit are live rules.
    let rules = door.call(rig.svc(), "rules.get", json!({}));
    let r = result_of(&rules);
    assert_eq!(r["goal"]["minutes"], json!(240));
    let limits = r["limits"].as_array().expect("limits");
    assert_eq!(limits.len(), 1, "{limits:?}");
    assert_eq!((limits[0]["name"].as_str(), limits[0]["enabled"].as_bool(), limits[0]["daily_minutes"].as_i64()), (Some("Discord"), Some(true), Some(60)));

    // The day of the import: the helper counts 10 minutes on the last imported day.
    let mut bridge = Bridge::connect(&rig, &format!("at {} wall {} off 60 front code \"Visual Studio Code\"\n", mono_of(START), START), "1", Bridge::stage1_caps());
    bridge.pump(rig.svc());
    rig.run_to(&mut bridge, START + 600_000);
    let last = facts.last().expect("a day").screen_seconds;
    let range = door.call(rig.svc(), "usage.range", json!({ "from": "2026-12-11", "to": "2026-12-12" }));
    let got = days_of(&range);
    assert_eq!(got[0], (facts[12].day.clone(), facts[12].screen_seconds), "the day before is not changed");
    assert_eq!(got[1], ("2026-12-12".to_string(), last + 600), "imported seconds plus 600 own seconds");
    rig.stop();
    assert_eq!(hash_folder(&old).expect("hash the old folder"), before, "the old folder is the same");
}
