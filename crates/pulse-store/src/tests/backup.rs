//! Tests of backup and restore in the store: the backup as a folder and as one zip, the check of a backup, the
//! restore into the open data file, and the restore of a Pulse 2.x backup zip. Rows 96 to 102 of the 2.x checklist are
//! ported at the top (their old expected values hold, with the file names of Pulse 3); the rest are new.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use super::*;
use crate::import::{ImportParams, ImportSource, LABEL_DIGITAL_WELLBEING};

fn meta() -> BackupMeta {
    BackupMeta { created_ms: NOW, app_version: "3.0.0".to_string(), pc_name: "PC-ONE".to_string() }
}

/// A store with three days of rows (screen time and an app).
fn seeded(name: &str) -> Env {
    let mut env = Env::new(name);
    let u = env.user;
    for d in 0..3 {
        let day = TODAY - 3 + d;
        screen_row(&mut env.store, u, at(day, 9, 0), at(day, 10, 0) + d * MIN).expect("a screen row");
        app_row(&mut env.store, u, "code", at(day, 9, 0), at(day, 9, 30)).expect("an app row");
    }
    env
}

/// (day, screen_ms, imp_ms, app_ms) of every day of the person.
fn totals(s: &Store, user: i64) -> Vec<(i64, i64, i64, i64)> {
    s.day_totals(user, -1_000_000, 4_000_000).expect("the totals").iter().map(|r| (r.day, r.screen_ms, r.imp_ms, r.app_ms)).collect()
}

fn stage(env: &Env, src: &Path, sys_id: &str) -> Result<Staged> {
    let un = unpack_backup(src, &env.dir)?;
    stage_backup(
        &un,
        &StageParams {
            data_dir: &env.dir,
            live_key: TEST_KEY,
            sys_kind: 1,
            sys_id,
            now_ms: NOW,
            os: 1,
            app_version: "test",
            offset_at: &|_| 0,
        },
    )
}

const SYS_ID: &str = "S-1-5-21-111-222-333-1001";

fn zip_of(env: &Env, out: &Path) -> PathBuf {
    let path = out.join("backup.zip");
    env.store.backup_job().expect("a backup job").write_zip(&path, &meta()).expect("write the zip");
    path
}

fn backup_fault_of<T>(r: Result<T>) -> BackupFault {
    match r {
        Err(StoreError::Backup { fault, .. }) => fault,
        Err(e) => panic!("another error: {e}"),
        Ok(_) => panic!("the backup was accepted"),
    }
}

fn keyed(path: &Path) -> Connection {
    crate::store::open_keyed(path, &TEST_KEY, OpenFlags::SQLITE_OPEN_READ_ONLY).expect("open a keyed file")
}

fn entries(zip: &Path) -> Vec<String> {
    let mut a = ZipArchive::new(fs::File::open(zip).expect("open the zip")).expect("read the zip");
    (0..a.len()).map(|i| a.by_index(i).expect("an entry").name().expect("a name").into_owned()).collect()
}

// ---- rows 96 to 102, ported ---------------------------------------------------------------------------------------

/// Row 96 (2.x `CreateBackup_ProducesAZipFileContainingTheDatabase`): the zip has the data file and the manifest (and the key).
#[test]
fn backup_zip_holds_the_data_file_the_key_and_the_manifest() {
    let env = seeded("bk-zip");
    let out = TestDir::new("bk-out");
    let zip = zip_of(&env, &out);
    assert_eq!(entries(&zip), vec![DB_NAME.to_string(), KEY_NAME.to_string(), MANIFEST_NAME.to_string()]);
}

/// Row 97 (`CreateBackup_ThenRestoreBackup_DataRoundTrips`): the data survives a backup and a restore, into the open file.
#[test]
fn backup_then_restore_round_trips_every_day_total() {
    let mut env = seeded("bk-round");
    let out = TestDir::new("bk-out");
    let zip = zip_of(&env, &out);
    let before = totals(&env.store, env.user);
    assert_eq!(before.len(), 3);
    // More rows after the backup, and a person who is not in the backup: they are gone after the restore.
    let u = env.user;
    screen_row(&mut env.store, u, at(TODAY, 9, 0), at(TODAY, 9, 20)).expect("a later row");
    assert_ne!(totals(&env.store, u), before);

    let staged = stage(&env, &zip, SYS_ID).expect("the backup is good");
    assert_eq!(staged.kind, BackupKind::Pulse3);
    assert_eq!(staged.days, 3);
    assert_eq!(staged.made_ms, Some(NOW));
    let kept = env.store.keep_before_restore(NOW + 1).expect("keep the data");
    let done = env.store.restore_staged(&staged.path, "3.0.0").expect("restore");
    assert_eq!(done.days, 3);
    let user = env.store.user_for_system(1, SYS_ID, NOW).expect("the person").id;
    assert_eq!(totals(&env.store, user), before, "every day total is the one of the backup");
    // The data from before is in the kept copy: four days.
    let copy = env.dir.join(SAFETY_DIR).join(&kept);
    let n: i64 = keyed(&copy).query_row("SELECT count(DISTINCT day) FROM day_total", [], |r| r.get(0)).expect("count");
    assert_eq!(n, 4);
    // The file works after the swap: a new row gets a counter value that no restored row has, and a clean restart opens it.
    screen_row(&mut env.store, user, at(TODAY, 11, 0), at(TODAY, 11, 5)).expect("a row after the restore");
    let env = env.restart();
    assert_eq!(totals(&env.store, user).len(), 4);
    assert!(env.store.totals_mismatches().expect("the check").is_empty(), "the totals still equal the sums of the rows");
}

/// Row 98 (`CreateBackup_IncludesSettingsJsonWhenPresent`) is `replaced by` this test: the settings of Pulse 3 live in the data
/// file, so they travel with it. A setting that was changed after the backup is back at its old value after the restore.
#[test]
fn backup_restore_brings_back_the_settings_of_the_backup() {
    let mut env = seeded("bk-settings");
    let u = env.user;
    env.store.set_setting(u, "goal.minutes", Some(SettingValue::Int(240)), NOW).expect("a setting");
    let out = TestDir::new("bk-out");
    let zip = zip_of(&env, &out);
    env.store.set_setting(u, "goal.minutes", Some(SettingValue::Int(60)), NOW + 1).expect("a later setting");
    let staged = stage(&env, &zip, SYS_ID).expect("good");
    env.store.restore_staged(&staged.path, "3.0.0").expect("restore");
    assert_eq!(env.store.setting_int(u, "goal.minutes").expect("read"), Some(240));
}

/// Row 99 (`ReadManifest_ReturnsCreationTimestamp`): the manifest says when the backup was made; the zip and the folder agree.
#[test]
fn backup_manifest_has_the_creation_time_the_version_and_the_pc() {
    let env = seeded("bk-manifest");
    let out = TestDir::new("bk-out");
    let zip = zip_of(&env, &out);
    let m = read_manifest(&zip).expect("a manifest");
    assert_eq!(m, Manifest { format: 2, app_version: "3.0.0".to_string(), created_ms: NOW, pc_name: "PC-ONE".to_string() });
    let folder = out.join("as-folder");
    let w = env.store.backup_job().expect("job").write_folder(&folder, &meta()).expect("write the folder");
    assert_eq!(w.files, vec![DB_NAME, KEY_NAME, MANIFEST_NAME]);
    assert_eq!(read_manifest(&folder), Some(m));
}

/// Row 100 (`ReadManifest_NonBackupFile_ReturnsNull`): an empty zip, a text file and a missing file have no manifest.
#[test]
fn backup_manifest_of_a_file_that_is_not_a_backup_is_none() {
    let out = TestDir::new("bk-out");
    let empty = out.join("empty.zip");
    ZipWriter::new(fs::File::create(&empty).expect("make")).finish().expect("an empty zip");
    assert_eq!(read_manifest(&empty), None);
    let text = out.join("text.zip");
    fs::write(&text, b"this is not a zip").expect("write");
    assert_eq!(read_manifest(&text), None);
    assert_eq!(read_manifest(&out.join("missing.zip")), None);
}

/// Row 101 (`RestoreBackup_MissingFile_Throws`): a restore of a file that is not there is refused, and nothing changes.
#[test]
fn backup_restore_of_a_missing_file_is_refused() {
    let env = seeded("bk-missing");
    let before = totals(&env.store, env.user);
    assert_eq!(backup_fault_of(stage(&env, &env.dir.join("nope.zip"), SYS_ID)), BackupFault::Missing);
    assert_eq!(totals(&env.store, env.user), before);
}

/// Row 102 (`RestoreBackup_ArchiveMissingDatabase_ThrowsInvalidData`): a zip without a data file is refused.
#[test]
fn backup_restore_of_a_zip_without_a_data_file_is_refused() {
    let env = seeded("bk-nodb");
    let out = TestDir::new("bk-out");
    let path = out.join("nodb.zip");
    let mut zw = ZipWriter::new(fs::File::create(&path).expect("make"));
    zw.start_file(MANIFEST_NAME, SimpleFileOptions::default()).expect("start");
    zw.write_all(meta().created_ms.to_string().as_bytes()).expect("write");
    zw.finish().expect("finish");
    assert_eq!(backup_fault_of(stage(&env, &path, SYS_ID)), BackupFault::NotABackup);
}

// ---- new: a damaged file restores nothing and changes nothing ------------------------------------------------------

/// The wrong way of the card: a restore that deletes first. A damaged file is stopped by the check; the current data and
/// every day total are the same after it as before, and no safety copy was made.
#[test]
fn backup_damaged_file_restores_nothing_and_changes_nothing() {
    let mut env = seeded("bk-damaged");
    let out = TestDir::new("bk-out");
    let folder = out.join("good");
    env.store.backup_job().expect("job").write_folder(&folder, &meta()).expect("write");
    // The live data now differs from the backup, so that "unchanged" means something.
    let u = env.user;
    screen_row(&mut env.store, u, at(TODAY, 9, 0), at(TODAY, 9, 20)).expect("a later row");
    let before = totals(&env.store, u);
    let live_days = before.len();

    // (1) A byte of the data file is changed deep inside.
    let bad = out.join("bad-byte");
    fs::create_dir(&bad).expect("make");
    for n in [DB_NAME, KEY_NAME, MANIFEST_NAME] {
        fs::copy(folder.join(n), bad.join(n)).expect("copy");
    }
    let mut bytes = fs::read(bad.join(DB_NAME)).expect("read");
    assert!(bytes.len() > 4096 * 4, "the file has several pages ({})", bytes.len());
    let at_byte = 4096 * 3 + 100;
    bytes[at_byte] ^= 0xff;
    fs::write(bad.join(DB_NAME), &bytes).expect("write");
    assert_eq!(backup_fault_of(stage(&env, &bad, SYS_ID)), BackupFault::Damaged);

    // (2) The file is cut short.
    let cut = out.join("cut");
    fs::create_dir(&cut).expect("make");
    for n in [DB_NAME, KEY_NAME, MANIFEST_NAME] {
        fs::copy(folder.join(n), cut.join(n)).expect("copy");
    }
    let bytes = fs::read(cut.join(DB_NAME)).expect("read");
    fs::write(cut.join(DB_NAME), &bytes[..bytes.len() / 2]).expect("write");
    assert_eq!(backup_fault_of(stage(&env, &cut, SYS_ID)), BackupFault::Damaged);

    // (3) The key does not fit.
    let wrong = out.join("wrong-key");
    fs::create_dir(&wrong).expect("make");
    for n in [DB_NAME, MANIFEST_NAME] {
        fs::copy(folder.join(n), wrong.join(n)).expect("copy");
    }
    crate::keyfile::write_key_file(&wrong, KEY_NAME, &[7u8; 32]).expect("another key");
    assert_eq!(backup_fault_of(stage(&env, &wrong, SYS_ID)), BackupFault::Damaged);

    // (4) The file of a zip that is cut.
    let zip = zip_of(&env, &out);
    let z = fs::read(&zip).expect("read");
    let cut_zip = out.join("cut.zip");
    fs::write(&cut_zip, &z[..z.len() / 2]).expect("write");
    assert_eq!(backup_fault_of(stage(&env, &cut_zip, SYS_ID)), BackupFault::Damaged);

    // (5) Not a zip and not a folder with a data file.
    let text = out.join("text.zip");
    fs::write(&text, b"hello").expect("write");
    assert_eq!(backup_fault_of(stage(&env, &text, SYS_ID)), BackupFault::Damaged);
    let empty_dir = out.join("empty-dir");
    fs::create_dir(&empty_dir).expect("make");
    assert_eq!(backup_fault_of(stage(&env, &empty_dir, SYS_ID)), BackupFault::NotABackup);

    // Nothing of the live data changed, and no safety copy of a restore was made.
    assert_eq!(totals(&env.store, u), before);
    assert_eq!(before.len(), live_days);
    assert!(env.store.quick_check().is_ok());
    let kept: Vec<String> = fs::read_dir(env.dir.join(SAFETY_DIR))
        .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    assert!(kept.iter().all(|n| !n.starts_with(BEFORE_RESTORE_PREFIX)), "{kept:?}");
    // The scratch folder is removed by the caller; its content is of the checks only.
    assert!(remove_scratch_folders(&env.dir).is_empty());
    assert!(!env.dir.join(RESTORE_TMP).exists());
}

/// A backup with a higher format number is refused, whether the manifest or the data file says it. Nothing changes.
#[test]
fn backup_of_a_newer_format_is_refused() {
    let env = seeded("bk-newer");
    let out = TestDir::new("bk-out");
    let folder = out.join("good");
    env.store.backup_job().expect("job").write_folder(&folder, &meta()).expect("write");
    // The manifest says format 3.
    let newer = out.join("manifest-3");
    fs::create_dir(&newer).expect("make");
    for n in [DB_NAME, KEY_NAME] {
        fs::copy(folder.join(n), newer.join(n)).expect("copy");
    }
    let m = Manifest { format: 3, ..read_manifest(&folder).expect("a manifest") };
    fs::write(newer.join(MANIFEST_NAME), m.to_json()).expect("write");
    assert_eq!(backup_fault_of(stage(&env, &newer, SYS_ID)), BackupFault::NewerFormat);
    // The data file says format 3 (`PRAGMA user_version`).
    let file3 = out.join("file-3");
    fs::create_dir(&file3).expect("make");
    for n in [DB_NAME, KEY_NAME, MANIFEST_NAME] {
        fs::copy(folder.join(n), file3.join(n)).expect("copy");
    }
    {
        let c = crate::store::open_keyed(&file3.join(DB_NAME), &TEST_KEY, OpenFlags::default()).expect("open");
        c.execute_batch("PRAGMA user_version = 3").expect("set");
        c.close().map_err(|(_, e)| e).expect("close");
    }
    assert_eq!(backup_fault_of(stage(&env, &file3, SYS_ID)), BackupFault::NewerFormat);
}

/// A backup of another PC: its person has another system user. The data goes to the person of this PC.
#[test]
fn backup_of_another_pc_restores_to_the_person_of_this_pc() {
    let one = seeded("bk-pc-one");
    let out = TestDir::new("bk-out");
    let zip = zip_of(&one, &out);
    let want = totals(&one.store, one.user);
    // The second PC: a new file, with its own person and a day of its own.
    let mut two = Env::new("bk-pc-two");
    let other = "S-1-5-21-999-888-777-1001";
    let u2 = two.store.user_for_system(1, other, NOW).expect("the person").id;
    screen_row(&mut two.store, u2, at(TODAY, 8, 0), at(TODAY, 8, 10)).expect("a row");
    let staged = stage(&two, &zip, other).expect("good");
    two.store.keep_before_restore(NOW + 1).expect("keep");
    two.store.restore_staged(&staged.path, "3.0.0").expect("restore");
    let me = two.store.user_for_system(1, other, NOW + 2).expect("the person").id;
    assert_eq!(totals(&two.store, me), want, "the days of the backup are the days of this person");
    // The counter of the second file is at least the counter of the backup: a new row cannot repeat an id.
    screen_row(&mut two.store, me, at(TODAY, 12, 0), at(TODAY, 12, 5)).expect("a row after the restore");
    assert!(two.store.totals_mismatches().expect("the check").is_empty());
}

/// A backup that was made while Pulse ran holds an open row. The restore closes it at its last seen time, like the repair after a crash.
#[test]
fn backup_with_an_open_row_closes_it_at_the_restore() {
    let mut env = seeded("bk-open");
    let u = env.user;
    env.store
        .transaction(|t| t.open_row(&NewRow { user: u, start_ms: at(TODAY, 9, 0), off_min: 0, detail: NewDetail::Screen }))
        .expect("an open row");
    assert_eq!(env.store.open_rows_of_all().expect("open rows").len(), 1);
    let out = TestDir::new("bk-out");
    let zip = zip_of(&env, &out);
    let staged = stage(&env, &zip, SYS_ID).expect("good");
    let done = env.store.restore_staged(&staged.path, "3.0.0").expect("restore");
    assert_eq!(done.open_rows_dropped.len(), 1, "the core must forget the row that was open");
    assert_eq!(done.rows_closed, 1, "the open row of the backup is closed");
    assert!(env.store.open_rows_of_all().expect("open rows").is_empty());
}

// ---- new: a Pulse 2.x backup zip --------------------------------------------------------------------------------------

const SCHEMA_2X: &str = r#"
create table "AppUsageSession"("Id" integer primary key autoincrement not null, "AppName" varchar, "ExecutablePath" varchar, "WindowTitle" varchar, "StartTime" bigint, "EndTime" bigint);
create table "ScreenTimePeriod"("Id" integer primary key autoincrement not null, "SessionDate" varchar, "SessionStartTime" varchar, "LastRecordedTime" varchar, "AccumulatedActiveSeconds" integer);
create table "ScreenTimeSession"("Id" integer primary key autoincrement not null, "SessionDate" varchar, "StartTime" bigint, "DurationSeconds" integer);
create table "UserSettings"("Key" varchar primary key not null, "Value" varchar);
"#;

const TICKS_1970: i64 = 621_355_968_000_000_000;

/// A 2.x data folder with `days` days up to 2026-12-12 and a zip of it, as 2.x made it (`manifest.json` with `AppVersion` and
/// `CreatedUtc`, `digital_wellbeing.db`, `settings.json`).
fn make_2x_zip(out: &Path) -> (PathBuf, PathBuf) {
    let folder = out.join("old2x");
    fs::create_dir(&folder).expect("make");
    let conn = Connection::open(folder.join("digital_wellbeing.db")).expect("make the old file");
    conn.execute_batch(SCHEMA_2X).expect("make the tables");
    conn.execute_batch("PRAGMA user_version = 1").expect("set the version");
    for back in 0..3i64 {
        let day = TODAY - 1 - back;
        let (y, m, d) = civil_from_days(day);
        let date = format!("{y:04}-{m:02}-{d:02}");
        let secs = 3600 * (2 + back);
        let start = (day * 86_400 + 9 * 3600) * 10_000_000 + TICKS_1970;
        conn.execute(
            r#"INSERT INTO ScreenTimeSession(SessionDate, StartTime, DurationSeconds) VALUES (?1,?2,?3)"#,
            rusqlite::params![date, start, secs],
        )
        .expect("a segment");
        conn.execute(
            r#"INSERT INTO ScreenTimePeriod(SessionDate, SessionStartTime, LastRecordedTime, AccumulatedActiveSeconds) VALUES (?1,'09:00:00','22:00:00',?2)"#,
            rusqlite::params![date, secs],
        )
        .expect("a day");
        conn.execute(
            r#"INSERT INTO AppUsageSession(AppName, ExecutablePath, WindowTitle, StartTime, EndTime) VALUES ('Code', 'C:\Code.exe', 'x', ?1, ?2)"#,
            rusqlite::params![start, start + secs * 10_000_000],
        )
        .expect("an app row");
    }
    conn.execute(r#"INSERT INTO UserSettings(Key, Value) VALUES ('ScreenTimeGoal', '240')"#, []).expect("the goal");
    conn.close().map_err(|(_, e)| e).expect("close the old file");
    fs::write(folder.join("settings.json"), b"{}").expect("settings.json");
    let zip = out.join("pulse-backup-2026-12-12_210000.zip");
    let mut zw = ZipWriter::new(fs::File::create(&zip).expect("make the zip"));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zw.start_file("manifest.json", opts).expect("start");
    zw.write_all(br#"{"AppVersion":"2.6.0.0","CreatedUtc":"2026-12-12T20:00:00.1234567Z"}"#).expect("write");
    for n in ["digital_wellbeing.db", "settings.json"] {
        zw.start_file(n, opts).expect("start");
        zw.write_all(&fs::read(folder.join(n)).expect("read")).expect("write");
    }
    zw.finish().expect("finish");
    (folder, zip)
}

/// A Pulse 2.x backup zip restores through the importer into a new file: every day total is the one that a plain import of
/// the same 2.x data gives, and the manifest of 2.x is read.
#[test]
fn backup_of_pulse_2_zip_restores_with_every_day_total_equal() {
    let out = TestDir::new("bk-out");
    let (folder, zip) = make_2x_zip(&out);
    // The control: the same 2.x folder, imported the usual way into a new file.
    let control = TestDir::new("bk-control");
    let mut c = Store::open(&control, &params()).expect("open");
    let cu = c.user_for_system(1, SYS_ID, NOW).expect("person").id;
    c.import_2x(
        &[ImportSource { label: LABEL_DIGITAL_WELLBEING, dir: folder.clone() }],
        &ImportParams { user: cu, now_ms: NOW, offset_at: &|_| 0 },
    )
    .expect("import");
    let want = totals(&c, cu);
    assert_eq!(want.len(), 3);

    let m = read_manifest(&zip).expect("the 2.x manifest");
    assert_eq!((m.format, m.app_version.as_str()), (1, "2.6.0.0"));
    assert_eq!(m.created_ms, (days_from_civil(2026, 12, 12) * 86_400 + 20 * 3600) * 1000);

    // The live file has other days; the restore replaces them.
    let mut env = seeded("bk-2x-live");
    let staged = stage(&env, &zip, SYS_ID).expect("the 2.x backup is good");
    assert_eq!(staged.kind, BackupKind::Pulse2);
    env.store.keep_before_restore(NOW + 1).expect("keep");
    let done = env.store.restore_staged(&staged.path, "3.0.0").expect("restore");
    assert_eq!(done.days, 3);
    let me = env.store.user_for_system(1, SYS_ID, NOW).expect("person").id;
    assert_eq!(totals(&env.store, me), want, "every day total equals the plain import of the same 2.x data");
    assert!(env.store.totals_mismatches().expect("check").is_empty());
    // The import log says where it came from.
    let label: String = env.store.conn.query_row("SELECT src_label FROM import_log LIMIT 1", [], |r| r.get(0)).expect("a log row");
    assert_eq!(label, "backup zip");
}

/// A damaged 2.x zip (the data file is not a database) is refused and changes nothing.
#[test]
fn backup_of_a_damaged_pulse_2_zip_changes_nothing() {
    let env = seeded("bk-2x-bad");
    let before = totals(&env.store, env.user);
    let out = TestDir::new("bk-out");
    let zip = out.join("bad2x.zip");
    let mut zw = ZipWriter::new(fs::File::create(&zip).expect("make"));
    let opts = SimpleFileOptions::default();
    zw.start_file("digital_wellbeing.db", opts).expect("start");
    zw.write_all(&[0x42u8; 9000]).expect("write");
    zw.finish().expect("finish");
    assert_eq!(backup_fault_of(stage(&env, &zip, SYS_ID)), BackupFault::Damaged);
    assert_eq!(totals(&env.store, env.user), before);
}

/// A delete of data removes the safety copies that a restore kept (they hold the data of before).
#[test]
fn backup_kept_copies_go_with_a_delete_of_all_data() {
    let mut env = seeded("bk-delete");
    let kept = env.store.keep_before_restore(NOW).expect("keep");
    let path = env.dir.join(SAFETY_DIR).join(&kept);
    assert!(path.is_file());
    let u = env.user;
    env.store.delete_all(u, &when(TODAY)).expect("delete all");
    assert!(!path.exists(), "the kept copy is removed with the data");
}

/// At most three of the kept copies stay.
#[test]
fn backup_keeps_the_newest_three_copies_of_restores() {
    let mut env = seeded("bk-prune");
    for i in 0..5 {
        env.store.keep_before_restore(NOW + i).expect("keep");
    }
    let mut names: Vec<String> = fs::read_dir(env.dir.join(SAFETY_DIR))
        .expect("the safety folder")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(BEFORE_RESTORE_PREFIX))
        .collect();
    names.sort();
    assert_eq!(names, (2..5).map(|i| format!("{BEFORE_RESTORE_PREFIX}{}.db", NOW + i)).collect::<Vec<_>>());
}
