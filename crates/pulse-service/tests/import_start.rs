//! at the first start: a failed import of an old 2.x folder removes the half-made new file, stops the
//! service with a plain message, and leaves the old folder as it was. The import itself is tested in `pulse-store`.

mod common;

use common::seed::Seed;
use common::*;
use pulse_store::import::{hash_folder, ImportParams, ImportSource, LABEL_DIGITAL_WELLBEING, LABEL_PULSE};
use serde_json::json;

///: when no old folder can be read, the service starts with a new empty file, says it on the door, and leaves the old
/// file as it was. A later start does not import again, and `import.start` can import a good copy.
fn start_on_unreadable(name: &str, make: impl Fn(&std::path::Path)) {
    let old = test_dir(&format!("{name}-old"));
    make(&old);
    let before = hash_folder(&old).expect("hash the old folder");
    let bytes = std::fs::read(old.join("digital_wellbeing.db")).expect("read the old file");
    let data = test_dir(&format!("{name}-new"));
    let o2 = old.clone();
    let rig = Rig::start_in(&data, T0_UTC, move |c| c.import_sources = vec![ImportSource { label: LABEL_PULSE, dir: o2 }]);
    assert!(data.join("pulse3.db").exists(), "the new empty file stays");
    let mut door = rig.sock();
    door.hello(rig.svc(), "cli");
    let st = door.call(rig.svc(), "import.state", json!({}));
    assert_eq!(result_of(&st)["state"], json!("failed"), "{st}");
    assert_eq!(result_of(&st)["skipped"], json!(["Pulse"]), "{st}");
    assert!(result_of(&st)["message"].as_str().is_some_and(|m| m.contains("could not read your old Pulse 2 history")), "{st}");
    let status = door.call(rig.svc(), "status.get", json!({}));
    assert_eq!(result_of(&status)["state"], json!("running"), "{status}");
    let range = door.call(rig.svc(), "usage.range", json!({ "from": "2026-11-29", "to": "2026-12-12" }));
    assert_eq!(result_of(&range)["total_seconds"].as_i64(), Some(0), "the data is empty: {range}");
    drop(door);
    rig.stop();
    // A restart says it again from `import_log` and does not import again.
    let o3 = old.clone();
    let rig = Rig::start_in(&data, T0_UTC, move |c| c.import_sources = vec![ImportSource { label: LABEL_PULSE, dir: o3 }]);
    let mut door = rig.sock();
    door.hello(rig.svc(), "cli");
    let st = door.call(rig.svc(), "import.state", json!({}));
    assert_eq!(result_of(&st)["state"], json!("failed"), "{st}");
    assert_eq!(result_of(&st)["skipped"], json!(["Pulse"]), "{st}");
    drop(door);
    rig.stop();
    assert_eq!(hash_folder(&old).expect("hash the old folder"), before, "the old folder is the same");
    assert_eq!(std::fs::read(old.join("digital_wellbeing.db")).expect("read the old file"), bytes, "the old file is the same");
}

#[test]
fn an_old_file_that_is_no_database_does_not_stop_the_first_start() {
    start_on_unreadable("junk", |old| std::fs::write(old.join("digital_wellbeing.db"), vec![7u8; 8192]).expect("write the old file"));
}

#[test]
fn a_truncated_old_file_does_not_stop_the_first_start() {
    start_on_unreadable("cut", |old| {
        old2x::make_folder(old, old2x::LAST_DAY, 14);
        let f = old.join("digital_wellbeing.db");
        let all = std::fs::read(&f).expect("read the made file");
        // Cut in the middle of a page: a real-shaped header and a broken body.
        std::fs::write(&f, &all[..all.len() / 2 + 77]).expect("cut the old file");
    });
}

fn range_days(rig: &Rig, from: &str, to: &str) -> Vec<(String, i64)> {
    let mut door = rig.sock();
    door.hello(rig.svc(), "cli");
    let r = door.call(rig.svc(), "usage.range", json!({ "from": from, "to": to }));
    result_of(&r)["days"]
        .as_array()
        .expect("days")
        .iter()
        .map(|d| (d["day"].as_str().expect("day").to_string(), d["screen_seconds"].as_i64().expect("seconds")))
        .collect()
}

fn add_ids(rows: &mut Vec<(String, i64)>, days: &[old2x::DayFacts]) {
    for d in days {
        rows.push((d.day.clone(), d.screen_seconds));
    }
}

// Data-format 6.8: a first start that was killed before the import ended imports again at the next start.
#[test]
fn a_file_that_a_killed_first_start_made_is_made_again_and_imported() {
    let old = test_dir("kill-old");
    let facts = old2x::make_folder(&old, old2x::LAST_DAY, 14);
    let before = hash_folder(&old).expect("hash the old folder");
    let data = test_dir("kill-new");
    // The first start made the file and the user, then it was killed: no `first_start_done` mark.
    Seed::open(&data, T0_UTC).close();
    let rig = Rig::start_in(&data, T0_UTC, |c| c.import_sources = vec![ImportSource { label: LABEL_PULSE, dir: old.clone() }]);
    let got = range_days(&rig, "2026-11-29", "2026-12-12");
    let mut want = Vec::new();
    add_ids(&mut want, &facts);
    assert_eq!(got, want, "the imported days are there");
    rig.stop();
    assert_eq!(hash_folder(&old).expect("hash the old folder"), before, "the old folder is the same");
    // A start after a good first start does not import again.
    let rig = Rig::start_in(&data, T0_UTC, |c| c.import_sources = vec![ImportSource { label: LABEL_PULSE, dir: old.clone() }]);
    assert_eq!(range_days(&rig, "2026-11-29", "2026-12-12"), want, "the same numbers after a second start");
    rig.stop();
}

// A kill between two folders: the first folder is in the file, the second is not. The next start has both.
#[test]
fn a_kill_between_two_old_folders_leaves_no_half_import() {
    let dw = test_dir("two-old-dw");
    let pulse = test_dir("two-old-pulse");
    let first = old2x::make_folder(&dw, old2x::LAST_DAY - 7, 7);
    let second = old2x::make_folder(&pulse, old2x::LAST_DAY, 7);
    let (h1, h2) = (hash_folder(&dw).expect("hash"), hash_folder(&pulse).expect("hash"));
    let data = test_dir("two-new");
    let sources = vec![
        ImportSource { label: LABEL_DIGITAL_WELLBEING, dir: dw.clone() },
        ImportSource { label: LABEL_PULSE, dir: pulse.clone() },
    ];
    {
        let mut seed = Seed::open(&data, T0_UTC);
        let zone = |_: i64| OFF;
        let ip = ImportParams { user: seed.user, now_ms: T0_UTC, offset_at: &zone };
        seed.store.import_2x(&sources[..1], &ip).expect("the first folder only");
        seed.close(); // killed here: no mark
    }
    let s2 = sources.clone();
    let rig = Rig::start_in(&data, T0_UTC, |c| c.import_sources = s2);
    let mut want = Vec::new();
    add_ids(&mut want, &first);
    add_ids(&mut want, &second);
    assert_eq!(range_days(&rig, "2026-11-29", "2026-12-12"), want, "both folders are in the file");
    rig.stop();
    assert_eq!((hash_folder(&dw).expect("hash"), hash_folder(&pulse).expect("hash")), (h1, h2), "the old folders are the same");
}

// an earlier step, finding 5: the mark of the first start was not written (a failed write), the service went on and tracked, and the
// next start must not remove the file. The tracked day stays, and the mark is written.
#[test]
fn a_file_with_tracked_days_and_no_mark_is_kept_at_the_next_start() {
    let old = test_dir("keep-old");
    old2x::make_folder(&old, old2x::LAST_DAY, 14);
    let data = test_dir("keep-new");
    let mut seed = Seed::open(&data, T0_UTC);
    seed.screen(T0_UTC, 600);
    seed.close();
    let sources = || vec![ImportSource { label: LABEL_PULSE, dir: old.clone() }];
    let want = vec![("2026-12-13".to_string(), 600)];
    for round in 0..2 {
        let rig = Rig::start_in(&data, T0_UTC, |c| c.import_sources = sources());
        assert_eq!(range_days(&rig, "2026-12-13", "2026-12-13"), want, "the tracked seconds are still there at start {round}");
        rig.stop();
    }
    let log = std::fs::read_to_string(std::fs::read_dir(data.join("logs")).expect("logs").next().expect("a log").expect("entry").path()).unwrap_or_default();
    assert!(log.contains("kept and marked"), "the log says why the file was kept: {log}");
}
