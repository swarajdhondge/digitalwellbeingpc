//!, the real importer behind the door: the first import shows `importing` on the door while it runs,
//! an unreadable old folder is skipped and said (the project notes item 12, data-format 6.8), `data.export_for_pulse_2` and
//! `data.delete_pulse_2` answer from real code. The importer itself is tested in `pulse-store` (`import`, `export_for_pulse_2`).

mod common;

use common::*;
use pulse_service::importer::StoreImporter;
use pulse_store::import::{hash_folder, ImportSource, LABEL_DIGITAL_WELLBEING, LABEL_PULSE};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const START: i64 = T0_UTC - 86_400_000;

fn hello(door: &mut Sock, kind: &str) {
    let r = door.req("hello", json!({ "door_version": 1, "client": kind, "client_version": "3.0.0" }));
    assert!(r.get("result").is_some(), "{r}");
}

/// Wait (10 s at most) until the door answers `import.state` with this state.
fn wait_for_state(door: &mut Sock, want: &str) -> serde_json::Value {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let r = door.req("import.state", json!({}));
        if result_of(&r)["state"] == json!(want) {
            return r;
        }
        assert!(Instant::now() < end, "import.state never said {want}: {r}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn import_first_start_shows_importing_on_the_door_while_it_runs_and_done_after() {
    let old = test_dir("real-old");
    let facts = old2x::make_folder(&old, old2x::LAST_DAY, 14);
    let before = hash_folder(&old).expect("hash the old folder");
    let data = test_dir("real-new");
    let hold = Arc::new(AtomicBool::new(true));
    let clock = Arc::new(pulse_service::clock::TestClock::new(mono_of(START), START));
    let mut cfg = config(&data, &clock);
    cfg.import_sources = vec![ImportSource { label: LABEL_PULSE, dir: old.clone() }];
    cfg.importer = Box::new(StoreImporter::new().with_hold(hold.clone()));
    let own = pulse_service::os::own_identity().expect("own identity");
    let address = pulse_service::config::door_address_for_user(&data, &own);
    let starter = std::thread::spawn(move || pulse_service::start(cfg));

    // The door answers while the import is held.
    let end = Instant::now() + Duration::from_secs(10);
    while !data.join("pulse3.db").exists() {
        assert!(Instant::now() < end, "the data file was not made");
        std::thread::sleep(Duration::from_millis(10));
    }
    let mut door = Sock::connect(&address);
    hello(&mut door, "cli");
    let state = wait_for_state(&mut door, "running");
    assert!(result_of(&state)["progress"].is_object(), "{state}");
    let status = door.req("status.get", json!({}));
    assert_eq!(result_of(&status)["state"], json!("importing"), "{status}");
    let blocked = door.req("usage.today", json!({}));
    assert_eq!(error_name(&blocked), "data_not_ready");
    assert!(!starter.is_finished(), "start() returns when the import has ended");

    // Let it go: the import ends, the service is ready, and the days are there.
    hold.store(false, Ordering::SeqCst);
    let rig_svc = starter.join().expect("the start thread").unwrap_or_else(|e| panic!("the service did not start: {e}"));
    let done = wait_for_state(&mut door, "done");
    assert!(result_of(&done)["message"].as_str().is_some_and(|m| m.contains("Imported")), "{done}");
    assert!(result_of(&done).get("skipped").is_none(), "{done}");
    let status = door.req("status.get", json!({}));
    assert_eq!(result_of(&status)["state"], json!("running"), "{status}");
    let range = door.req("usage.range", json!({ "from": "2026-11-29", "to": "2026-12-12" }));
    let total: i64 = result_of(&range)["total_seconds"].as_i64().expect("total");
    assert_eq!(total, facts.iter().map(|d| d.screen_seconds).sum::<i64>());
    drop(door);
    rig_svc.stop();
    assert_eq!(hash_folder(&old).expect("hash the old folder"), before, "the old folder is the same");
}

#[test]
fn import_skips_an_unreadable_old_folder_imports_the_others_and_says_it_on_the_door() {
    let junk = test_dir("skip-junk");
    let junk_bytes = vec![7u8; 8192];
    std::fs::write(junk.join("digital_wellbeing.db"), &junk_bytes).expect("write the damaged file");
    let good = test_dir("skip-good");
    let facts = old2x::make_folder(&good, old2x::LAST_DAY, 14);
    let (h_junk, h_good) = (hash_folder(&junk).expect("hash"), hash_folder(&good).expect("hash"));
    let data = test_dir("skip-new");
    let sources = vec![
        ImportSource { label: LABEL_DIGITAL_WELLBEING, dir: junk.clone() },
        ImportSource { label: LABEL_PULSE, dir: good.clone() },
    ];
    let s2 = sources.clone();
    let rig = Rig::start_in(&data, START, move |c| c.import_sources = s2);
    let mut door = rig.sock();
    door.hello(rig.svc(), "cli");
    let st = door.call(rig.svc(), "import.state", json!({}));
    assert_eq!(result_of(&st)["state"], json!("done"), "{st}");
    assert_eq!(result_of(&st)["skipped"], json!(["Digital Wellbeing"]), "{st}");
    assert!(result_of(&st)["message"].as_str().is_some_and(|m| m.contains("could not be read and was skipped")), "{st}");
    let range = door.call(rig.svc(), "usage.range", json!({ "from": "2026-11-29", "to": "2026-12-12" }));
    assert_eq!(result_of(&range)["total_seconds"].as_i64(), Some(facts.iter().map(|d| d.screen_seconds).sum()), "the readable folder is imported");
    drop(door);
    rig.stop();
    // A restart says it again, from `import_log`.
    let s3 = sources.clone();
    let rig = Rig::start_in(&data, START, move |c| c.import_sources = s3);
    let mut door = rig.sock();
    door.hello(rig.svc(), "cli");
    let st = door.call(rig.svc(), "import.state", json!({}));
    assert_eq!(result_of(&st)["state"], json!("done"), "{st}");
    assert_eq!(result_of(&st)["skipped"], json!(["Digital Wellbeing"]), "{st}");
    drop(door);
    rig.stop();
    assert_eq!((hash_folder(&junk).expect("hash"), hash_folder(&good).expect("hash")), (h_junk, h_good), "both old folders are the same");
    assert_eq!(std::fs::read(junk.join("digital_wellbeing.db")).expect("read"), junk_bytes);
}

/// A service with `%LocalAppData%` set to a folder that holds a `Pulse` folder, and Pulse 2.x not running.
fn rig_with_local(name: &str, running: bool) -> (Rig, std::path::PathBuf, std::path::PathBuf) {
    let local = test_dir(&format!("{name}-local"));
    let old = local.join("Pulse");
    std::fs::create_dir_all(&old).expect("make the Pulse folder");
    old2x::make_folder(&old, old2x::LAST_DAY, 14);
    let data = test_dir(&format!("{name}-new"));
    let (l2, o2) = (local.clone(), old.clone());
    let rig = Rig::start_in(&data, START, move |c| {
        c.import_sources = vec![ImportSource { label: LABEL_PULSE, dir: o2 }];
        c.importer = Box::new(StoreImporter::new().with_local_app_data(l2).with_pulse2_check(Box::new(move |_| running)));
    });
    (rig, local, old)
}

#[test]
fn delete_pulse_2_removes_the_old_folder_only_when_a_person_confirms_and_pulse_2_is_closed() {
    // Pulse 2.x runs: nothing is deleted.
    let (rig, _local, old) = rig_with_local("del-run", true);
    let before = hash_folder(&old).expect("hash");
    let mut door = rig.sock();
    door.hello(rig.svc(), "cli");
    let r = door.call(rig.svc(), "data.delete_pulse_2", json!({ "confirmed": true }));
    assert_eq!(error_name(&r), "bad_params", "{r}");
    assert_eq!(r["error"]["data"]["reason"], json!("pulse2_running"), "{r}");
    assert_eq!(hash_folder(&old).expect("hash"), before, "nothing was deleted");
    drop(door);
    rig.stop();

    let (rig, local, old) = rig_with_local("del-ok", false);
    let mut door = rig.sock();
    door.hello(rig.svc(), "cli");
    let r = door.call(rig.svc(), "data.delete_pulse_2", json!({ "confirmed": false }));
    assert_eq!(r["error"]["data"]["reason"], json!("not_confirmed"), "{r}");
    assert!(old.join("digital_wellbeing.db").exists(), "not confirmed: nothing deleted");
    // An AI (an `mcp` client) never deletes: it gets `needs_confirm`.
    let mut ai = rig.sock();
    ai.hello(rig.svc(), "mcp");
    let r = ai.call(rig.svc(), "data.delete_pulse_2", json!({ "confirmed": true }));
    assert_eq!(error_name(&r), "needs_confirm", "{r}");
    assert!(old.join("digital_wellbeing.db").exists(), "an AI deleted nothing");
    let r = door.call(rig.svc(), "data.delete_pulse_2", json!({ "confirmed": true }));
    let res = result_of(&r);
    assert_eq!(res["folders_deleted"], json!(1), "{r}");
    assert!(res["files_deleted"].as_u64().is_some_and(|n| n >= 1), "{r}");
    assert!(!old.exists(), "the old folder is gone");
    assert!(local.exists(), "only the Pulse 2 folder went");
    // The data of Pulse 3 is still there and answers.
    let range = door.call(rig.svc(), "usage.range", json!({ "from": "2026-12-12", "to": "2026-12-12" }));
    assert!(result_of(&range)["total_seconds"].as_i64().is_some_and(|n| n > 0), "{range}");
    drop((door, ai));
    rig.stop();
}

#[test]
fn export_for_pulse_2_through_the_door_counts_refuses_while_pulse_2_runs_and_needs_a_confirm_for_an_ai() {
    let (rig, _local, old) = rig_with_local("exp", false);
    let before = hash_folder(&old).expect("hash");
    let mut door = rig.sock();
    door.hello(rig.svc(), "cli");
    // The target is the folder of the latest import. A dry run writes nothing.
    let r = door.call(rig.svc(), "data.export_for_pulse_2", json!({ "dry_run": true }));
    let res = result_of(&r);
    assert_eq!(res["target"], json!(old.to_string_lossy()), "{r}");
    assert_eq!((res["dry_run"].clone(), res["written"].clone(), res["undo_copy"].clone()), (json!(true), json!(0), json!(null)), "{r}");
    assert_eq!(hash_folder(&old).expect("hash"), before);
    // A folder that has no old file.
    let empty = test_dir("exp-empty");
    let r = door.call(rig.svc(), "data.export_for_pulse_2", json!({ "to": empty.to_string_lossy(), "dry_run": true }));
    assert_eq!(r["error"]["data"]["reason"], json!("file_missing"), "{r}");
    // An AI needs a confirm.
    let mut ai = rig.sock();
    ai.hello(rig.svc(), "mcp");
    let r = ai.call(rig.svc(), "data.export_for_pulse_2", json!({ "dry_run": true }));
    assert_eq!(error_name(&r), "needs_confirm", "{r}");
    drop((door, ai));
    rig.stop();

    // Pulse 2.x runs: a real run is refused, a dry run is not.
    let (rig, _local, old) = rig_with_local("exp-run", true);
    let before = hash_folder(&old).expect("hash");
    let mut door = rig.sock();
    door.hello(rig.svc(), "cli");
    let r = door.call(rig.svc(), "data.export_for_pulse_2", json!({}));
    assert_eq!(r["error"]["data"]["reason"], json!("pulse2_running"), "{r}");
    assert_eq!(hash_folder(&old).expect("hash"), before, "nothing was written, no copy was made");
    let r = door.call(rig.svc(), "data.export_for_pulse_2", json!({ "dry_run": true }));
    assert!(r.get("result").is_some(), "{r}");
    drop(door);
    rig.stop();

    // No earlier import and no `to`: `no_target`.
    let rig = Rig::start("exp-none");
    let mut door = rig.sock();
    door.hello(rig.svc(), "cli");
    let r = door.call(rig.svc(), "data.export_for_pulse_2", json!({}));
    assert_eq!(r["error"]["data"]["reason"], json!("no_target"), "{r}");
    drop(door);
    rig.stop();
}

/// The way back in system mode (door E.3, `data.export_for_pulse_2`): the service reads the rows with its own rights and the old folder
/// is read and written by a child that has the rights of the caller. The same answers as in user mode. Unix only: Windows has the pipe
/// token, proved in the full install test machine. Here the caller is the user of the test (the service is not root, so no one else can be).
#[cfg(unix)]
#[test]
fn export_for_pulse_2_in_system_mode_is_done_by_the_child_as_the_caller() {
    use pulse_types::model::RunMode;
    let local = test_dir("exp-sys-local");
    let old = local.join("Pulse");
    std::fs::create_dir_all(&old).expect("make the Pulse folder");
    old2x::make_folder(&old, old2x::LAST_DAY, 14);
    let data = test_dir("exp-sys-new");
    let (l2, o2) = (local.clone(), old.clone());
    let rig = Rig::start_in(&data, START, move |c| {
        c.run_mode = RunMode::System;
        c.export_child = Some(std::path::PathBuf::from(env!("CARGO_BIN_EXE_pulse-service")));
        c.import_sources = vec![ImportSource { label: LABEL_PULSE, dir: o2 }];
        c.importer = Box::new(StoreImporter::new().with_local_app_data(l2).with_pulse2_check(Box::new(|_| false)));
    });
    let before = hash_folder(&old).expect("hash");
    let mut door = rig.sock();
    door.hello(rig.svc(), "cli");
    let r = door.call(rig.svc(), "data.export_for_pulse_2", json!({ "dry_run": true }));
    let res = result_of(&r);
    assert_eq!(res["target"], json!(old.to_string_lossy()), "{r}");
    assert_eq!((res["dry_run"].clone(), res["written"].clone(), res["undo_copy"].clone()), (json!(true), json!(0), json!(null)), "{r}");
    assert_eq!(hash_folder(&old).expect("hash"), before, "a dry run writes nothing");
    // A folder with no old file, a folder that does not exist, the data folder of Pulse 3: refused, by the code that has the rights of the caller.
    let empty = test_dir("exp-sys-empty");
    let r = door.call(rig.svc(), "data.export_for_pulse_2", json!({ "to": empty.to_string_lossy(), "dry_run": true }));
    assert_eq!(r["error"]["data"]["reason"], json!("file_missing"), "{r}");
    let r = door.call(rig.svc(), "data.export_for_pulse_2", json!({ "to": data.to_string_lossy(), "dry_run": true }));
    assert_eq!(r["error"]["data"]["reason"], json!("target_not_allowed"), "{r}");
    let r = door.call(rig.svc(), "data.export_for_pulse_2", json!({ "to": "relative/folder" }));
    assert_eq!(error_name(&r), "bad_params", "{r}");
    // A real run with nothing of Pulse 3 to write changes nothing and makes no copy.
    let r = door.call(rig.svc(), "data.export_for_pulse_2", json!({}));
    assert_eq!(result_of(&r)["written"], json!(0), "{r}");
    assert_eq!(hash_folder(&old).expect("hash"), before, "nothing to write: no copy, no change");
    drop(door);
    rig.stop();
}
