#![cfg(feature = "linking")]
//! and an earlier step in the service: the door calls `link.list`, `link.remove`, `link.way_set`, `alias.list`, `alias.answer`,
//! the `pcs` input of the usage reads over the real members of `pulse-link`, and two services that reach the same day totals
//! over the folder way (`spec/linking.md` 13.2). The pairing with a code is not built; the tests swap the public cards by hand
//! (`LinkReq::MyCard`, `LinkReq::AddMember`), as the test script does.

mod common;

use common::seed::{Seed, HOUR, MIN};
use common::*;
use pulse_service::testpair;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const TODAY: &str = "2026-12-13";
const YESTERDAY: &str = "2026-12-12";

/// A client of one kind, with its hello done.
fn client(rig: &Rig, kind: &str) -> Loc {
    let mut t = rig.local();
    t.hello(rig.svc(), kind);
    t
}

fn pair(a: &Rig, a_label: &str, b: &Rig, b_label: &str) -> (String, String) {
    testpair::pair(a.svc(), a_label, b.svc(), b_label).expect("the test pairing")
}

/// A rig whose data file already holds some rows (written before the service starts, as a service that ran before would).
fn seeded(name: &str, rows: impl FnOnce(&mut Seed)) -> Rig {
    let dir = test_dir(name);
    let mut seed = Seed::open(&dir, T0_UTC);
    rows(&mut seed);
    seed.close();
    Rig::start_in(&dir, T0_UTC, |_| {})
}

/// Let the services look at the folder a few times, as the timer does: the clock moves by more than one tick each time.
fn run_ways(rigs: &[&Rig], from_ms: i64, steps: i64) -> i64 {
    let mut at = from_ms;
    for _ in 0..steps {
        at += 6_000;
        for r in rigs {
            r.set_utc(at);
        }
    }
    at
}

fn total_seconds(rig: &Rig, pcs: Option<Value>) -> (i64, Value) {
    let mut t = client(rig, "screen");
    let mut p = json!({ "from": YESTERDAY, "to": TODAY });
    if let Some(v) = pcs {
        p["pcs"] = v;
    }
    let r = t.call(rig.svc(), "usage.range", p);
    let days = result_of(&r)["days"].clone();
    let total = result_of(&r)["total_seconds"].as_i64().expect("total");
    t.close();
    (total, days)
}

fn list(rig: &Rig) -> Value {
    let mut t = client(rig, "screen");
    let r = t.call(rig.svc(), "link.list", json!({}));
    let v = result_of(&r).clone();
    t.close();
    v
}

fn files_of(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).expect("read the folder").flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out
}

/// The five calls over the door: who may use them, what they answer, and what they refuse.
#[test]
fn the_link_calls_answer_and_refuse() {
    let rig = Rig::start("link-calls");
    let shared = test_dir("link-calls-folder");
    let mut t = client(&rig, "screen");
    // Nothing linked yet: no member, both ways off, and asking does not switch linking on.
    let r = t.call(rig.svc(), "link.list", json!({}));
    assert_eq!(result_of(&r)["members"], json!([]));
    assert_eq!(result_of(&r)["ways"], json!([{ "way": "folder", "on": false, "state": "off" }, { "way": "home_network", "on": false, "state": "off" }]));
    let r = t.call(rig.svc(), "alias.list", json!({}));
    assert_eq!(result_of(&r), &json!({ "groups": [], "proposals": [] }));
    // The folder way: a folder is needed, and it must be an absolute path that can be written.
    assert_eq!(error_name(&t.call(rig.svc(), "link.way_set", json!({ "way": "folder", "on": true }))), "bad_params");
    assert_eq!(error_name(&t.call(rig.svc(), "link.way_set", json!({ "way": "folder", "on": true, "folder": "relative/path" }))), "bad_params");
    let r = t.call(rig.svc(), "link.way_set", json!({ "way": "folder", "on": true, "folder": shared.to_string_lossy() }));
    assert_eq!(result_of(&r), &json!({ "way": "folder", "on": true, "state": "ok" }));
    assert_eq!(list(&rig)["ways"][0], json!({ "way": "folder", "on": true, "state": "ok" }));
    // The home network way has no private network list in this build.
    assert_eq!(error_name(&t.call(rig.svc(), "link.way_set", json!({ "way": "home_network", "on": true }))), "not_available");
    // A member that does not exist, and an app that does not exist.
    assert_eq!(error_name(&t.call(rig.svc(), "link.remove", json!({ "member": "00000000000000000000000000000000" }))), "bad_params");
    assert_eq!(error_name(&t.call(rig.svc(), "alias.answer", json!({ "apps": ["only-one"], "same": true }))), "bad_params");
    assert_eq!(error_name(&t.call(rig.svc(), "alias.answer", json!({ "apps": ["nope-a", "nope-b"], "same": true }))), "bad_params");
    // A PC that no member names: `pcs` says `pc_unknown`; `all` is this PC while nothing is linked.
    let r = t.call(rig.svc(), "usage.today", json!({ "pcs": ["00000000000000000000000000000000"] }));
    assert_eq!(error_name(&r), "bad_params");
    assert_eq!(r["error"]["data"]["reason"], "pc_unknown");
    assert!(t.call(rig.svc(), "usage.today", json!({ "pcs": ["all"] })).get("result").is_some());
    // The way off again.
    let r = t.call(rig.svc(), "link.way_set", json!({ "way": "folder", "on": false }));
    assert_eq!(result_of(&r)["state"], "off");
    t.close();
    // The tray, an AI tool and a dashboard never link or switch a way; an `mcp` client may list.
    for kind in ["tray", "mcp", "tool", "dashboard"] {
        let mut o = client(&rig, kind);
        let r = o.call(rig.svc(), "link.way_set", json!({ "way": "folder", "on": false }));
        assert_eq!(error_name(&r), "not_allowed", "{kind}");
        let r = o.call(rig.svc(), "link.remove", json!({ "member": "00000000000000000000000000000000" }));
        assert_eq!(error_name(&r), "not_allowed", "{kind}");
        if kind == "dashboard" {
            assert_eq!(error_name(&o.call(rig.svc(), "link.list", json!({}))), "not_allowed", "a dashboard may not list the PCs");
        } else {
            assert!(o.call(rig.svc(), "link.list", json!({})).get("result").is_some(), "{kind} may list");
        }
        o.close();
    }
    rig.stop();
}

/// Two services reach the same day totals over the folder way, also after the way was cut for an hour. A PC alone still shows
/// its own numbers, and `pcs` names the real members.
#[test]
fn two_pcs_reach_equal_day_totals_over_the_folder_way() {
    let day_ms = |h: i64, min: i64| T0_UTC - h * HOUR + min * MIN;
    let a = seeded("link-eq-a", |s| {
        s.screen(day_ms(4, 0), 60 * 60); // today 04:00 to 05:00 local
        s.screen(day_ms(30, 0), 30 * 60); // yesterday
        s.app("discord", "Discord", "", day_ms(4, 0), 600);
    });
    let b = seeded("link-eq-b", |s| {
        s.screen(day_ms(4, 30), 60 * 60); // today: overlaps A for 30 minutes
        s.screen(day_ms(29, 0), 15 * 60); // yesterday, another time
        s.app("discord.desktop", "Discord", "", day_ms(4, 30), 300);
    });
    let shared = test_dir("link-eq-folder");
    for r in [&a, &b] {
        let mut t = client(r, "screen");
        let res = t.call(r.svc(), "link.way_set", json!({ "way": "folder", "on": true, "folder": shared.to_string_lossy() }));
        assert_eq!(result_of(&res)["state"], "ok");
        t.close();
    }
    let (ia, ib) = pair(&a, "PC 1", &b, "PC 2");
    // Before any look at the folder each PC shows only its own time.
    assert_eq!(total_seconds(&a, None).0, 60 * 60 + 30 * 60);
    assert_eq!(total_seconds(&b, None).0, 60 * 60 + 15 * 60);
    let at = run_ways(&[&a, &b], T0_UTC, 8);
    // The joint total is the union: today 04:00 to 05:30 (90 minutes) and yesterday 30 + 15 minutes.
    let want = 90 * 60 + 45 * 60;
    let (joint_a, days_a) = total_seconds(&a, Some(json!(["all"])));
    let (joint_b, days_b) = total_seconds(&b, Some(json!(["all"])));
    assert_eq!(joint_a, want, "PC 1 joint total");
    assert_eq!(joint_b, want, "PC 2 joint total");
    assert_eq!(days_a, days_b, "the day totals are equal on both PCs");
    // This PC alone is unchanged by the sync; one named PC shows that PC.
    assert_eq!(total_seconds(&a, None).0, 60 * 60 + 30 * 60, "PC 1 alone");
    assert_eq!(total_seconds(&a, Some(json!([ib.clone()]))).0, 60 * 60 + 15 * 60, "PC 2 as PC 1 reads it");
    assert_eq!(total_seconds(&b, Some(json!([ia.clone()]))).0, 60 * 60 + 30 * 60, "PC 1 as PC 2 reads it");
    assert_eq!(total_seconds(&a, Some(json!([ia.clone()]))).0, 60 * 60 + 30 * 60, "this PC by its own id");
    // The list shows the other PC as heard from, with nothing waiting.
    let l = list(&a);
    assert_eq!(l["members"][0]["member"], ib);
    assert_eq!(l["members"][0]["state"], "active");
    assert!(l["members"][0]["last_seen"].is_object(), "PC 2 was heard from");
    assert_eq!(l["members"][0]["ways"], json!(["folder"]));
    // The folder holds locked files only.
    for f in files_of(&shared) {
        let ext = f.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        assert!(ext == "plk", "an unexpected file in the folder: {}", f.display());
    }

    // An alias: the same app has two keys on the two PCs. A person says yes on one PC; both PCs then show one app.
    let mut t = client(&a, "screen");
    let r = t.call(a.svc(), "alias.answer", json!({ "apps": ["discord", "discord.desktop"], "same": true }));
    assert_eq!(result_of(&r)["state"], "confirmed");
    assert_eq!(result_of(&r)["group"], "discord");
    t.close();
    let at = run_ways(&[&a, &b], at, 6);
    for rig in [&a, &b] {
        let mut t = client(rig, "screen");
        let r = t.call(rig.svc(), "alias.list", json!({}));
        let groups = result_of(&r)["groups"].as_array().expect("groups").clone();
        assert_eq!(groups.len(), 1, "the answer reached the other PC");
        assert_eq!(groups[0]["apps"].as_array().expect("apps").len(), 2);
        let r = t.call(rig.svc(), "usage.apps", json!({ "from": TODAY, "to": TODAY, "pcs": ["all"] }));
        let apps = result_of(&r)["apps"].as_array().expect("apps").clone();
        assert_eq!(apps.len(), 1, "one app through the alias: {apps:?}");
        assert_eq!(apps[0]["seconds"], 900);
        t.close();
    }

    // The way is cut for an hour: PC 2 does not look at the folder. PC 1 gets new time meanwhile (written before it restarts) and
    // then PC 2 looks again: the totals are equal again.
    let mut t = client(&b, "screen");
    t.call(b.svc(), "link.way_set", json!({ "way": "folder", "on": false }));
    t.close();
    let dir_a = a.dir.clone();
    a.stop();
    let mut seed = Seed::open(&dir_a, at);
    seed.screen(T0_UTC - 2 * HOUR, 20 * 60); // today 06:00 to 06:20 local, on PC 1 only
    seed.close();
    let a = Rig::start_in(&dir_a, at, |_| {});
    let at = run_ways(&[&a, &b], at, 4);
    let (joint_a, _) = total_seconds(&a, Some(json!(["all"])));
    let (joint_b, _) = total_seconds(&b, Some(json!(["all"])));
    assert_eq!(joint_a, want + 20 * 60, "PC 1 has its new time");
    assert_eq!(joint_b, want, "PC 2 did not look: it still has the old numbers");
    let later = at + 3_600_000;
    let mut t = client(&b, "screen");
    t.call(b.svc(), "link.way_set", json!({ "way": "folder", "on": true, "folder": shared.to_string_lossy() }));
    t.close();
    let _ = run_ways(&[&a, &b], later, 6);
    let (joint_a, days_a) = total_seconds(&a, Some(json!(["all"])));
    let (joint_b, days_b) = total_seconds(&b, Some(json!(["all"])));
    assert_eq!(joint_a, joint_b, "equal after the way is back");
    assert_eq!(days_a, days_b);
    assert_eq!(joint_b, want + 20 * 60);
    a.stop();
    b.stop();
}

/// Removing a PC stops the sync with it: what it makes later never reaches the other PC.
#[test]
fn a_removed_pc_no_longer_reaches_the_other() {
    let a = seeded("link-rm-a", |s| s.screen(T0_UTC - 4 * HOUR, 30 * 60));
    let b = seeded("link-rm-b", |s| s.screen(T0_UTC - 3 * HOUR, 30 * 60));
    let shared = test_dir("link-rm-folder");
    for r in [&a, &b] {
        let mut t = client(r, "screen");
        t.call(r.svc(), "link.way_set", json!({ "way": "folder", "on": true, "folder": shared.to_string_lossy() }));
        t.close();
    }
    let (_ia, ib) = pair(&a, "PC 1", &b, "PC 2");
    let at = run_ways(&[&a, &b], T0_UTC, 8);
    assert_eq!(total_seconds(&a, Some(json!(["all"]))).0, 60 * 60);
    // A removes B.
    let mut t = client(&a, "screen");
    let r = t.call(a.svc(), "link.remove", json!({ "member": ib.clone() }));
    assert_eq!(result_of(&r), &json!({ "removed": true }));
    let r = t.call(a.svc(), "link.remove", json!({ "member": ib.clone() }));
    assert_eq!(error_name(&r), "bad_params", "a removed PC is removed for ever");
    let l = t.call(a.svc(), "link.list", json!({}));
    assert_eq!(result_of(&l)["members"][0]["state"], "removed");
    let r = t.call(a.svc(), "usage.today", json!({ "pcs": [ib.clone()] }));
    assert_eq!(r["error"]["data"]["reason"], "pc_unknown", "a removed PC is not a PC to read");
    t.close();
    assert_eq!(total_seconds(&a, Some(json!(["all"]))).0, 30 * 60, "all PCs is this PC again");
    let _ = run_ways(&[&a, &b], at, 4);
    a.stop();
    b.stop();
}

/// Box 6.14: two PCs active in the same 10 minutes. The joint total grows by 10 minutes (the union), and each PC alone by 10.
#[test]
fn the_same_ten_minutes_on_two_pcs_count_once_together_and_once_each() {
    let a = seeded("link-ten-a", |s| s.screen(T0_UTC - 4 * HOUR, 30 * 60));
    let b = seeded("link-ten-b", |s| s.screen(T0_UTC - 4 * HOUR, 30 * 60));
    let shared = test_dir("link-ten-folder");
    for r in [&a, &b] {
        let mut t = client(r, "screen");
        t.call(r.svc(), "link.way_set", json!({ "way": "folder", "on": true, "folder": shared.to_string_lossy() }));
        t.close();
    }
    let (ia, ib) = pair(&a, "PC 1", &b, "PC 2");
    let at = run_ways(&[&a, &b], T0_UTC, 8);
    assert_eq!(total_seconds(&a, Some(json!(["all"]))).0, 30 * 60, "the same half hour on both PCs counts once");
    let (dir_a, dir_b) = (a.dir.clone(), b.dir.clone());
    a.stop();
    b.stop();
    // Both PCs are active from 06:00 to 06:10 local (the same ten minutes).
    for d in [&dir_a, &dir_b] {
        let mut seed = Seed::open(d, at);
        seed.screen(T0_UTC - 2 * HOUR, 10 * 60);
        seed.close();
    }
    let a = Rig::start_in(&dir_a, at, |_| {});
    let b = Rig::start_in(&dir_b, at, |_| {});
    let _ = run_ways(&[&a, &b], at, 8);
    for r in [&a, &b] {
        assert_eq!(total_seconds(r, Some(json!(["all"]))).0, 40 * 60, "joint: +10 minutes, not +20");
        assert_eq!(total_seconds(r, Some(json!([ia.clone()]))).0, 40 * 60, "PC 1 alone: +10");
        assert_eq!(total_seconds(r, Some(json!([ib.clone()]))).0, 40 * 60, "PC 2 alone: +10");
    }
    a.stop();
    b.stop();
}
