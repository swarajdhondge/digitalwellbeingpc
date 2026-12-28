//!: what the main screen needs from the door. The four facts of `usage.today` and the split of the week, the
//! state `key_lost` and the setting that makes the import notice show once.

mod common;

use common::bridge::Bridge;
use common::*;
use serde_json::json;

fn client(rig: &Rig) -> Loc {
    let mut c = rig.local();
    c.hello(rig.svc(), "tray");
    c
}

/// The editor for 10 minutes, then the browser: two stretches, one switch, no break.
#[test]
fn today_gives_the_four_facts_and_the_week_gives_the_split() {
    let rig = Rig::start("facts");
    let script = format!(
        "at {m} wall {u} off 60 front code \"Visual Studio Code\"\nat {m2} wall {u2} off 60 front chrome \"Google Chrome\"\n",
        m = M0,
        u = T0_UTC,
        m2 = M0 + 600_000,
        u2 = T0_UTC + 600_000
    );
    let mut b = Bridge::connect(&rig, &script, "1", Bridge::stage1_caps());
    b.pump(rig.svc());
    rig.run_to(&mut b, T0_UTC + 1_800_000);
    let mut c = client(&rig);
    let today = c.call(rig.svc(), "usage.today", json!({}));
    let t = result_of(&today);
    assert_eq!(t["breaks_taken"], json!(0), "{today}");
    assert_eq!(t["app_switches"], json!(1), "{today}");
    // 10 minutes of the editor and 20 minutes of the browser: the mean is 15 minutes, the longest 20.
    assert_eq!(t["average_focus_seconds"], json!(900.0), "{today}");
    assert_eq!(t["longest_focus_seconds"], json!(1200), "{today}");
    // The app in front now and since when (the open row of the browser), the sessions of the screen (one row: one session of
    // 30 minutes) and what the counter does now.
    assert_eq!(t["front_app"]["app"], json!("chrome"), "{today}");
    assert_eq!(t["front_app"]["name"], json!("Google Chrome"), "{today}");
    assert_eq!(t["front_app"]["since"]["utc_ms"], json!(T0_UTC + 600_000), "{today}");
    assert_eq!((t["screen_sessions"].clone(), t["longest_session_seconds"].clone()), (json!(1), json!(1800)), "{today}");
    let status = c.call(rig.svc(), "status.get", json!({}));
    assert_eq!(result_of(&status)["tracking"], json!("active"), "{status}");
    // The same three numbers for a range, and the first day with data.
    let day = t["day"].as_str().expect("a day").to_string();
    let apps = c.call(rig.svc(), "usage.apps", json!({ "from": day, "to": day, "top": 1 }));
    let a = result_of(&apps);
    assert_eq!((a["app_switches"].clone(), a["average_focus_seconds"].clone(), a["longest_focus_seconds"].clone()), (json!(1), json!(900.0), json!(1200)), "top does not change them: {apps}");
    let range = c.call(rig.svc(), "usage.range", json!({ "from": day, "to": day }));
    assert_eq!(result_of(&range)["earliest_day"], json!(day), "{range}");
    let week = c.call(rig.svc(), "usage.week", json!({}));
    assert_eq!(result_of(&week)["categories"], t["categories"], "today is the only day with data: {week}");
    let (average, total) = (result_of(&week)["average_seconds"].as_f64().expect("average"), result_of(&week)["total_seconds"].as_f64().expect("total"));
    assert!(total > 0.0 && (average * 7.0 - total).abs() < 1e-6, "the average divides by 7 as 2.6.0 does: {week}");
    rig.stop();
}

/// The notice about the import shows once: the setting is false until the person closes it, and it stays closed.
#[test]
fn the_import_notice_is_closed_once() {
    let rig = Rig::start("import_notice");
    let svc = rig.svc();
    let mut c = client(&rig);
    assert_eq!(result_of(&c.call(svc, "settings.get", json!({})))["import_notice_closed"], json!(false));
    c.call(svc, "settings.set", json!({ "import_notice_closed": true }));
    assert_eq!(result_of(&c.call(svc, "settings.get", json!({})))["import_notice_closed"], json!(true));
    let dir = rig.dir.clone();
    rig.stop();
    let again = Rig::start_in(&dir, T0_UTC, |_| {});
    let mut c = client(&again);
    assert_eq!(result_of(&c.call(again.svc(), "settings.get", json!({})))["import_notice_closed"], json!(true), "it stays closed at the next start");
    again.stop();
}

/// Data-format 2.6: the data file exists and both key files are gone. The service stays up and says so.
#[test]
fn a_lost_key_file_gives_the_state_key_lost() {
    let rig = Rig::start_with("key_lost", |c| c.fixed_key = None);
    let dir = rig.dir.clone();
    rig.stop();
    for name in [pulse_store::KEY_NAME, pulse_store::KEY_BAK_NAME] {
        std::fs::remove_file(dir.join(name)).unwrap_or_else(|e| panic!("cannot remove {name}: {e}"));
    }
    let lost = Rig::start_in(&dir, T0_UTC, |c| c.fixed_key = None);
    let svc = lost.svc();
    let mut c = client(&lost);
    let status = c.call(svc, "status.get", json!({}));
    assert_eq!(result_of(&status)["state"], json!("key_lost"), "{status}");
    assert_eq!(error_name(&c.call(svc, "usage.today", json!({}))), "data_not_ready");
    assert_eq!(error_name(&c.call(svc, "settings.get", json!({}))), "data_not_ready");
    let sub = c.call(svc, "events.subscribe", json!({ "topics": ["usage.changed"] }));
    assert!(sub.get("result").is_some(), "the shell can still ask for its stream: {sub}");
    // The data file is not touched: it is still there, and no new key file was made.
    assert!(dir.join(pulse_store::DB_NAME).exists());
    assert!(!dir.join(pulse_store::KEY_NAME).exists(), "no new key file is made");
    lost.stop();
}
