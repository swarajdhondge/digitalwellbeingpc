//! through the door: `backup.create`, `backup.restore` and the file writes of the exports on a thread of their own.
//! A client of the real socket makes the calls (the answer of these calls comes when the thread has ended). The checks of the
//! card: a restore keeps the current data first and swaps; a damaged file restores nothing and changes nothing; while a
//! restore runs the service answers `data_not_ready`; after it `rules.changed`, `settings.changed` and `usage.changed` tell
//! the faces; a Pulse 2.x backup zip restores with every day total equal.

mod common;

use common::*;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// The local midnight of a day number (UTC+1, the zone of the tests).
fn midnight(day: i64) -> i64 {
    day * 86_400_000 - 3_600_000
}

/// 2026-12-10, 11 and 12: the three days of the history.
const DAYS: [(i64, i64); 3] = [(20_797, 3_000), (20_798, 4_200), (20_799, 5_400)];

fn seeded(name: &str) -> PathBuf {
    let dir = test_dir(name);
    let mut s = seed::Seed::open(&dir, T0_UTC - 86_400_000);
    for (day, secs) in DAYS {
        s.screen(midnight(day) + 9 * seed::HOUR, secs);
    }
    s.app("code", "Visual Studio Code", "C:\\Code.exe", midnight(20_799) + 9 * seed::HOUR, 600);
    s.close();
    dir
}

fn days_of(r: &Value) -> Vec<(String, i64)> {
    result_of(r)["days"]
        .as_array()
        .expect("days")
        .iter()
        .map(|d| (d["day"].as_str().expect("day").to_string(), d["screen_seconds"].as_i64().expect("seconds")))
        .collect()
}

fn range(door: &mut Sock, rig: &Rig) -> Vec<(String, i64)> {
    days_of(&door.call(rig.svc(), "usage.range", json!({ "from": "2026-12-10", "to": "2026-12-12" })))
}

fn reason(r: &Value) -> &str {
    r["error"]["data"]["reason"].as_str().unwrap_or_else(|| panic!("no reason in {r}"))
}

fn tray(rig: &Rig) -> Sock {
    let mut s = rig.sock();
    s.hello(rig.svc(), "tray");
    s
}

fn make_backup(door: &mut Sock, rig: &Rig, out: &Path) -> String {
    let r = door.call(rig.svc(), "backup.create", json!({ "folder": out.to_string_lossy() }));
    result_of(&r)["path"].as_str().expect("a path").to_string()
}

fn kept_copies(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir.join("safety"))
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("before-restore-")).collect())
        .unwrap_or_default()
}

#[test]
fn backup_create_makes_a_zip_and_a_folder_and_never_overwrites() {
    let dir = seeded("bk-door-create");
    let rig = Rig::start_in(&dir, T0_UTC, |_| {});
    let svc = rig.svc();
    let mut door = tray(&rig);
    let out = test_dir("bk-door-create-out");

    let r = door.call(svc, "backup.create", json!({ "folder": out.to_string_lossy() }));
    let res = result_of(&r);
    let path = PathBuf::from(res["path"].as_str().expect("a path"));
    assert_eq!(res["zip"], json!(true));
    assert!(path.is_file() && path.extension().is_some_and(|e| e == "zip"), "{path:?}");
    assert_eq!(res["files"], json!(["pulse3.db", "pulse.key", "manifest.json"]));
    assert_eq!(res["format"], json!(2));
    assert_eq!(res["created_at"]["utc_ms"], json!(T0_UTC));
    assert_eq!(res["bytes"].as_u64(), Some(std::fs::metadata(&path).expect("size").len()));
    // The name is of the second: the same name again is refused and nothing is overwritten.
    let again = door.call(svc, "backup.create", json!({ "folder": out.to_string_lossy() }));
    assert_eq!(error_name(&again), "bad_params");
    assert_eq!(reason(&again), "file_exists");

    // A plain folder: the same three files.
    let r = door.call(svc, "backup.create", json!({ "folder": out.to_string_lossy(), "zip": false }));
    let res = result_of(&r);
    let folder = PathBuf::from(res["path"].as_str().expect("a path"));
    assert_eq!(res["zip"], json!(false));
    for n in ["pulse3.db", "pulse.key", "manifest.json"] {
        assert!(folder.join(n).is_file(), "{n}");
    }

    // The rules of the folder are those of `data.export`.
    let r = door.call(svc, "backup.create", json!({ "folder": dir.to_string_lossy() }));
    assert_eq!((error_name(&r), reason(&r)), ("not_allowed", "pulse_folder"));
    let r = door.call(svc, "backup.create", json!({ "folder": out.join("nope").to_string_lossy() }));
    assert_eq!((error_name(&r), reason(&r)), ("bad_params", "folder_missing"));
    let r = door.call(svc, "backup.create", json!({ "folder": "relative/folder" }));
    assert_eq!((error_name(&r), reason(&r)), ("bad_params", "folder_not_absolute"));
    // The scratch folder is gone, and the service still answers.
    assert!(!dir.join("backup-tmp").exists());
    assert_eq!(range(&mut door, &rig).len(), 3);

    // An AI asks: a person must confirm, and the sentence names the folder.
    let mut mcp = rig.local();
    mcp.hello(svc, "mcp");
    let r = mcp.call(svc, "backup.create", json!({ "folder": out.to_string_lossy() }));
    assert_eq!(error_name(&r), "needs_confirm");
    assert!(r["error"]["data"]["summary"].as_str().expect("a summary").contains(&*out.to_string_lossy()));
    let r = mcp.call(svc, "backup.restore", json!({ "path": path.to_string_lossy() }));
    assert_eq!(error_name(&r), "needs_confirm");
    rig.stop();
}

#[test]
fn backup_restore_brings_back_every_day_total_and_tells_the_faces() {
    let dir = seeded("bk-door-round");
    let rig = Rig::start_in(&dir, T0_UTC, |_| {});
    let svc = rig.svc();
    let mut door = tray(&rig);
    let mut faces = tray(&rig);
    let r = faces.call(svc, "events.subscribe", json!({ "topics": ["rules.changed", "settings.changed", "usage.changed"] }));
    assert!(r.get("result").is_some(), "{r}");
    let before = range(&mut door, &rig);
    assert_eq!(before.len(), 3);
    assert!(before.iter().all(|(_, s)| *s > 0));
    let out = test_dir("bk-door-round-out");
    let zip = make_backup(&mut door, &rig, &out);

    // The data goes, then the backup brings it back.
    let r = door.call(svc, "data.delete_all", json!({ "confirmed": true }));
    assert!(r.get("result").is_some(), "{r}");
    assert!(range(&mut door, &rig).iter().all(|(_, s)| *s == 0), "the data is deleted");
    faces.notes();

    // The answer comes first on the connection of the caller; the events follow (door E).
    door.call(svc, "events.subscribe", json!({ "topics": ["rules.changed", "settings.changed", "usage.changed"] }));
    door.write_line(&json!({ "jsonrpc": "2.0", "id": 900, "method": "backup.restore", "params": { "path": zip } }).to_string());
    let first = door.read_line(Duration::from_secs(10)).expect("a line");
    assert_eq!(first["id"], json!(900), "the answer comes before the events: {first}");
    let res = result_of(&first);
    assert_eq!(res["restored_from"], json!(zip));
    assert_eq!(res["from_pulse_2"], json!(false));
    assert_eq!(res["days"], json!(3));
    let kept = res["kept_copy"].as_str().expect("a kept copy").to_string();
    assert!(dir.join("safety").join(&kept).is_file(), "the data from before is kept: {kept}");
    let mut names: Vec<String> = Vec::new();
    while let Some(n) = door.read_line(Duration::from_millis(500)) {
        names.push(n["method"].as_str().unwrap_or("?").to_string());
    }
    for want in ["rules.changed", "settings.changed", "usage.changed"] {
        assert!(names.iter().any(|n| n == want), "no {want} after the restore: {names:?}");
    }

    // The other face hears the same three events.
    let heard: Vec<String> = faces.notes().iter().map(|n| n["method"].as_str().unwrap_or("?").to_string()).collect();
    for want in ["rules.changed", "settings.changed", "usage.changed"] {
        assert!(heard.iter().any(|n| n == want), "the other face heard no {want}: {heard:?}");
    }

    assert_eq!(range(&mut door, &rig), before, "every day total is the one of the backup");
    // The service works on: a restore leaves no scratch folder and the file takes new rows.
    assert!(!dir.join("restore-tmp").exists());
    let r = door.call(svc, "goal.set", json!({ "minutes": 100 }));
    assert!(r.get("result").is_some(), "{r}");
    let rules = door.call(svc, "rules.get", json!({}));
    assert_eq!(result_of(&rules)["goal"]["minutes"], json!(100));
    rig.stop();
}

#[test]
fn backup_restore_of_a_damaged_file_changes_nothing() {
    let dir = seeded("bk-door-damaged");
    let rig = Rig::start_in(&dir, T0_UTC, |_| {});
    let svc = rig.svc();
    let mut door = tray(&rig);
    let out = test_dir("bk-door-damaged-out");
    let zip = make_backup(&mut door, &rig, &out);
    let r = door.call(svc, "goal.set", json!({ "minutes": 111 }));
    assert!(r.get("result").is_some(), "{r}");
    let before = range(&mut door, &rig);

    // A zip that is cut in two.
    let bytes = std::fs::read(&zip).expect("read");
    let cut = out.join("cut.zip");
    std::fs::write(&cut, &bytes[..bytes.len() / 2]).expect("write");
    let r = door.call(svc, "backup.restore", json!({ "path": cut.to_string_lossy() }));
    assert_eq!((error_name(&r), reason(&r)), ("bad_params", "backup_damaged"));
    // A zip whose data file has a changed byte inside (the zip is rebuilt, so its own checks pass).
    let rebuilt = out.join("bad-byte.zip");
    {
        let mut a = zip::ZipArchive::new(std::fs::File::open(&zip).expect("open")).expect("read");
        let mut zw = ZipWriter::new(std::fs::File::create(&rebuilt).expect("make"));
        for n in ["pulse3.db", "pulse.key", "manifest.json"] {
            let mut data = Vec::new();
            std::io::Read::read_to_end(&mut a.by_name(n).expect("entry"), &mut data).expect("read");
            if n == "pulse3.db" {
                let i = 4096 * 3 + 100;
                data[i] ^= 0xff;
            }
            zw.start_file(n, SimpleFileOptions::default().compression_method(CompressionMethod::Stored)).expect("start");
            zw.write_all(&data).expect("write");
        }
        zw.finish().expect("finish");
    }
    let r = door.call(svc, "backup.restore", json!({ "path": rebuilt.to_string_lossy() }));
    assert_eq!((error_name(&r), reason(&r)), ("bad_params", "backup_damaged"));
    // Not there, not a backup, not absolute.
    let r = door.call(svc, "backup.restore", json!({ "path": out.join("missing.zip").to_string_lossy() }));
    assert_eq!((error_name(&r), reason(&r)), ("bad_params", "backup_missing"));
    let text = out.join("text.zip");
    std::fs::write(&text, b"hello").expect("write");
    let r = door.call(svc, "backup.restore", json!({ "path": text.to_string_lossy() }));
    assert_eq!(error_name(&r), "bad_params");
    let r = door.call(svc, "backup.restore", json!({ "path": "backup.zip" }));
    assert_eq!((error_name(&r), reason(&r)), ("bad_params", "path_not_absolute"));

    // Nothing changed: the days, the rule that was set after the backup, no safety copy of a restore, no scratch folder, and
    // the service answers (it is not stuck in the state of a restore).
    assert_eq!(range(&mut door, &rig), before);
    let rules = door.call(svc, "rules.get", json!({}));
    assert_eq!(result_of(&rules)["goal"]["minutes"], json!(111), "the rule that came after the backup is still there");
    assert!(kept_copies(&dir).is_empty(), "{:?}", kept_copies(&dir));
    assert!(!dir.join("restore-tmp").exists());
    rig.stop();
}

#[test]
fn backup_restore_answers_data_not_ready_while_it_runs() {
    let dir = seeded("bk-door-notready");
    let rig = Rig::start_in(&dir, T0_UTC, |_| {});
    let mut door = tray(&rig);
    let out = test_dir("bk-door-notready-out");
    let zip = make_backup(&mut door, &rig, &out);
    // Two lines in a row: the check of the backup takes longer than the second line needs to arrive.
    door.write_line(&json!({ "jsonrpc": "2.0", "id": 700, "method": "backup.restore", "params": { "path": zip } }).to_string());
    door.write_line(&json!({ "jsonrpc": "2.0", "id": 701, "method": "usage.range", "params": { "from": "2026-12-10", "to": "2026-12-12" } }).to_string());
    door.write_line(&json!({ "jsonrpc": "2.0", "id": 702, "method": "status.get", "params": {} }).to_string());
    let mut got: Vec<Value> = Vec::new();
    while got.len() < 3 {
        let v = door.read_line(Duration::from_secs(10)).expect("an answer");
        if v.get("id").is_some() {
            got.push(v);
        }
    }
    let by = |id: i64| got.iter().find(|v| v["id"] == json!(id)).unwrap_or_else(|| panic!("no answer {id}")).clone();
    assert_eq!(error_name(&by(701)), "data_not_ready", "a call that needs the data waits while the restore runs");
    assert!(by(702).get("result").is_some(), "status.get still works: {}", by(702));
    assert!(by(700).get("result").is_some(), "the restore ends well: {}", by(700));
    // After the answer the service answers again.
    assert_eq!(range(&mut door, &rig).len(), 3);
    rig.stop();
}

#[test]
fn backup_restore_asked_by_an_ai_runs_after_a_person_confirms() {
    let dir = seeded("bk-door-confirm");
    let rig = Rig::start_in(&dir, T0_UTC, |_| {});
    let svc = rig.svc();
    let mut person = tray(&rig);
    let out = test_dir("bk-door-confirm-out");
    let zip = make_backup(&mut person, &rig, &out);
    let mut mcp = rig.local();
    mcp.hello(svc, "mcp");
    let r = mcp.call(svc, "backup.restore", json!({ "path": zip }));
    assert_eq!(error_name(&r), "needs_confirm");
    let id = r["error"]["data"]["confirm_id"].as_str().expect("a confirm id").to_string();
    assert!(kept_copies(&dir).is_empty(), "nothing happens before the person says yes");
    let r = person.call(svc, "confirm.answer", json!({ "confirm_id": id, "answer": "yes", "input": "click" }));
    let res = result_of(&r);
    assert_eq!(res["outcome"], json!("approved"));
    assert_eq!(res["result"]["days"], json!(3), "the answer holds the result of the restore: {r}");
    assert_eq!(kept_copies(&dir).len(), 1);
    rig.stop();
}

/// The zip of a Pulse 2.x data folder, as 2.x made it: `manifest.json`, `digital_wellbeing.db`, `settings.json`.
fn zip_of_2x(folder: &Path, zip: &Path) {
    let mut zw = ZipWriter::new(std::fs::File::create(zip).expect("make the zip"));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zw.start_file("manifest.json", opts).expect("start");
    zw.write_all(br#"{"AppVersion":"2.6.0.0","CreatedUtc":"2026-12-12T20:00:00.1234567Z"}"#).expect("write");
    zw.start_file("digital_wellbeing.db", opts).expect("start");
    zw.write_all(&std::fs::read(folder.join("digital_wellbeing.db")).expect("read")).expect("write");
    zw.start_file("settings.json", opts).expect("start");
    zw.write_all(b"{}").expect("write");
    zw.finish().expect("finish");
}

#[test]
fn backup_zip_of_pulse_2_restores_with_every_day_total_equal() {
    let old = test_dir("bk-door-2x");
    let facts = old2x::make_folder(&old, old2x::LAST_DAY, 5);
    let zip = old.join("pulse-backup-2026-12-12_210000.zip");
    zip_of_2x(&old, &zip);
    // A service with days of its own: the restore replaces them, and keeps them in the safety copy.
    let dir = seeded("bk-door-2x-live");
    let rig = Rig::start_in(&dir, T0_UTC, |_| {});
    let svc = rig.svc();
    let mut door = tray(&rig);
    assert_ne!(range(&mut door, &rig).iter().map(|d| d.1).sum::<i64>(), 0);
    let r = door.call(svc, "backup.restore", json!({ "path": zip.to_string_lossy() }));
    let res = result_of(&r);
    assert_eq!(res["from_pulse_2"], json!(true), "{r}");
    assert_eq!(res["days"], json!(5));
    assert_eq!(kept_copies(&dir).len(), 1);
    let range = door.call(svc, "usage.range", json!({ "from": "2026-12-08", "to": "2026-12-12" }));
    let want: Vec<(String, i64)> = facts.iter().map(|d| (d.day.clone(), d.screen_seconds)).collect();
    assert_eq!(days_of(&range), want, "every day total equals the seconds of the 2.x day rows");
    // The goal and the limit of the 2.x data are live rules after the restore.
    let rules = door.call(svc, "rules.get", json!({}));
    let r = result_of(&rules);
    assert_eq!(r["goal"]["minutes"], json!(240));
    assert_eq!(r["limits"].as_array().expect("limits").len(), 1);
    // The days of before are not in the new data: 2026-12-10 holds the 2.x seconds, not the seeded ones.
    assert!(!dir.join("restore-tmp").exists());
    // The old folder is not touched: it still has no more than its own files (the zip was only read).
    assert!(zip.is_file());
    rig.stop();
}

#[test]
fn backup_export_writes_its_files_on_a_thread_and_answers_when_they_are_written() {
    let dir = seeded("bk-door-export");
    let rig = Rig::start_in(&dir, T0_UTC, |_| {});
    let svc = rig.svc();
    let mut door = tray(&rig);
    let out = test_dir("bk-door-export-out");
    let r = door.call(svc, "data.export", json!({ "folder": out.to_string_lossy() }));
    let files = result_of(&r)["files"].as_array().expect("files").clone();
    assert_eq!(files.len(), 4);
    for f in &files {
        assert!(out.join(f.as_str().expect("a name")).is_file(), "{f}");
    }
    // The same folder again: the files exist, nothing is overwritten, and the answer is the error.
    let r = door.call(svc, "data.export", json!({ "folder": out.to_string_lossy() }));
    assert_eq!((error_name(&r), reason(&r)), ("bad_params", "file_exists"));
    // An AI that asks for an export: a person confirms, and the answer of the confirm holds the files.
    let mut mcp = rig.local();
    mcp.hello(svc, "mcp");
    let out2 = test_dir("bk-door-export-out2");
    let r = mcp.call(svc, "data.export", json!({ "folder": out2.to_string_lossy() }));
    let id = r["error"]["data"]["confirm_id"].as_str().expect("a confirm id").to_string();
    let r = door.call(svc, "confirm.answer", json!({ "confirm_id": id, "answer": "yes", "input": "click" }));
    assert_eq!(result_of(&r)["result"]["files"].as_array().map(Vec::len), Some(4), "{r}");
    rig.stop();
}

/// Rows 128 to 130 of the 2.x checklist, on the files: the four CSV files with the names of 2.x, the header of
/// `ScreenTimePeriods.csv`, and the listening and harmful seconds of the sound file (1200 and 300).
#[test]
fn backup_export_csv_files_have_the_2x_names_headers_and_sound_columns() {
    let dir = test_dir("bk-door-csv");
    {
        let mut s = seed::Seed::open(&dir, T0_UTC - 86_400_000);
        s.screen(midnight(20_799) + 9 * seed::HOUR, 3_000);
        s.sound(
            midnight(20_799) + 10 * seed::HOUR,
            1_500,
            pulse_store::SoundStats { avg_vol: 0.62, max_spl: 78.5, listen_ms: 1_200_000, harm_ms: 300_000, was_harmful: true },
            "Headphones",
            1,
        );
        s.close();
    }
    let rig = Rig::start_in(&dir, T0_UTC, |_| {});
    let svc = rig.svc();
    let mut door = tray(&rig);
    let out = test_dir("bk-door-csv-out");
    let r = door.call(svc, "data.export", json!({ "folder": out.to_string_lossy() }));
    let want = ["ScreenTimePeriods.csv", "AppUsageSessions.csv", "SoundUsageSessions.csv", "FocusSessions.csv"];
    assert_eq!(result_of(&r)["files"], json!(want));
    for n in want {
        assert!(out.join(n).is_file(), "{n} is made");
    }
    let text = |n: &str| {
        let bytes = std::fs::read(out.join(n)).expect("read");
        assert_eq!(&bytes[..3], b"\xEF\xBB\xBF", "{n} starts with the byte order mark");
        String::from_utf8(bytes[3..].to_vec()).expect("UTF-8")
    };
    assert_eq!(text("ScreenTimePeriods.csv").lines().next(), Some("Id,SessionDate,AccumulatedActiveSeconds"));
    let sound = text("SoundUsageSessions.csv");
    let cols: Vec<&str> = sound.lines().nth(1).expect("a sound line").split(',').collect();
    assert_eq!((cols[3], cols[4]), ("1200", "300"), "{sound}");
    rig.stop();
}

/// Row 131 is `replaced by` A25: the export does not make a folder that is missing, and writes nothing.
#[test]
fn backup_export_does_not_make_a_missing_folder() {
    let dir = seeded("bk-door-nofolder");
    let rig = Rig::start_in(&dir, T0_UTC, |_| {});
    let svc = rig.svc();
    let mut door = tray(&rig);
    let out = test_dir("bk-door-nofolder-out");
    let nested = out.join("a").join("b");
    let r = door.call(svc, "data.export", json!({ "folder": nested.to_string_lossy() }));
    assert_eq!((error_name(&r), reason(&r)), ("bad_params", "folder_missing"));
    assert!(!out.join("a").exists(), "no folder was made");
    rig.stop();
}

/// 2.x `ReadManifest`: the date, the version and the size of a backup before a restore, and nothing changes.
#[test]
fn backup_inspect_reads_the_manifest_and_changes_nothing() {
    let dir = seeded("bk-door-inspect");
    let rig = Rig::start_in(&dir, T0_UTC, |_| {});
    let svc = rig.svc();
    let mut door = tray(&rig);
    let out = test_dir("bk-door-inspect-out");
    let zip = make_backup(&mut door, &rig, &out);
    let before = range(&mut door, &rig);

    let r = door.call(svc, "backup.inspect", json!({ "path": zip }));
    let got = result_of(&r);
    assert_eq!((got["valid"].clone(), got["reason"].clone(), got["from_pulse_2"].clone()), (json!(true), Value::Null, json!(false)), "{r}");
    assert!(got["created_at"]["utc_ms"].as_i64().is_some_and(|t| (T0_UTC..T0_UTC + 3_600_000).contains(&t)), "the time of the manifest: {r}");
    assert_eq!(got["size_bytes"].as_u64(), Some(std::fs::metadata(&zip).expect("size").len()), "{r}");
    assert!(got["app_version"].as_str().is_some_and(|v| !v.is_empty()), "{r}");

    // Not there, not a backup: an answer with `valid` false, not an error. Not absolute: an error.
    let r = door.call(svc, "backup.inspect", json!({ "path": out.join("missing.zip").to_string_lossy() }));
    assert_eq!((result_of(&r)["valid"].clone(), result_of(&r)["reason"].clone(), result_of(&r)["size_bytes"].clone()), (json!(false), json!("backup_missing"), json!(0)), "{r}");
    let text = out.join("text.zip");
    std::fs::write(&text, b"hello").expect("write");
    let r = door.call(svc, "backup.inspect", json!({ "path": text.to_string_lossy() }));
    assert_eq!((result_of(&r)["valid"].clone(), result_of(&r)["reason"].clone(), result_of(&r)["created_at"].clone()), (json!(false), json!("backup_not_a_backup"), Value::Null), "{r}");
    let r = door.call(svc, "backup.inspect", json!({ "path": "backup.zip" }));
    assert_eq!((error_name(&r), reason(&r)), ("bad_params", "path_not_absolute"));

    assert_eq!(range(&mut door, &rig), before, "nothing changed");
    assert!(kept_copies(&dir).is_empty(), "{:?}", kept_copies(&dir));
    rig.stop();
}
