//! Tests of the way back (`Store::export_for_pulse_2`, data-format 8). One test for each step of 8.2, one for
//! the stop in the middle, and one on a 2.x fixture folder. The old folder is a real Pulse 2.x layout (see `import.rs`).

use std::fs;
use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use super::import::{Old, simple_day, tk};
use super::*;
use crate::import::{ImportParams, ImportSource, LABEL_PULSE, hash_folder, sha256_file, time::berlin_2026};

const TABLES: [&str; 6] = ["AppUsageSession", "ScreenTimePeriod", "ScreenTimeSession", "SoundUsageSession", "FocusSession", "WebsiteUsageSession"];
/// The day (local, offset 0) of the rows that Pulse 3 tracked itself: 2026-12-03.
const OWN_DAY: i64 = 20_790;

/// Every row of every usage table of an old file, as text, and its `user_version`.
fn dump(file: &Path) -> (Vec<String>, i64) {
    let c = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY).expect("open the old file to read it");
    let mut out = Vec::new();
    for t in TABLES {
        let mut st = c.prepare(&format!("SELECT * FROM {t} ORDER BY Id")).expect("prepare");
        let n = st.column_count();
        let rows = st
            .query_map([], |r| {
                let mut v = Vec::new();
                for i in 0..n {
                    v.push(format!("{:?}", r.get::<_, rusqlite::types::Value>(i)?));
                }
                Ok(format!("{t}: {}", v.join("|")))
            })
            .expect("read");
        out.extend(rows.map(|r| r.expect("a row")));
    }
    let v: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).expect("user_version");
    (out, v)
}

fn count(file: &Path, table: &str) -> i64 {
    let c = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY).expect("open");
    c.query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).expect("count")
}

/// A Pulse 3 file that imported one old folder (2026-12-01, one app block), and then tracked a day itself: an app row and
/// a 60 minute screen segment (08:00 to 09:00), a 20 s screen segment, and an open screen row.
fn way(name: &str) -> (Env, TestDir) {
    let old = Old::new(&format!("{name}-old"));
    simple_day(&old, (2026, 12, 1), &[("a", (9, 0), (10, 0))], 3600);
    let dir = old.finish();
    let mut env = Env::new(&format!("{name}-new"));
    let z = berlin_2026;
    let ip = ImportParams { user: env.user, now_ms: NOW, offset_at: &z };
    env.store.import_2x(&[ImportSource { label: LABEL_PULSE, dir: dir.to_path_buf() }], &ip).expect("the import");
    let user = env.user;
    app_row(&mut env.store, user, "code", at(OWN_DAY, 8, 0), at(OWN_DAY, 9, 0)).expect("an app row");
    screen_row(&mut env.store, user, at(OWN_DAY, 8, 0), at(OWN_DAY, 9, 0)).expect("a segment");
    screen_row(&mut env.store, user, at(OWN_DAY, 10, 0), at(OWN_DAY, 10, 0) + 20_000).expect("a short segment");
    env.store
        .transaction(|t| t.open_row(&NewRow { user, start_ms: at(OWN_DAY, 12, 0), off_min: 0, detail: NewDetail::Screen }))
        .expect("an open row");
    (env, dir)
}

fn params(env: &Env, dir: &Path) -> Export2xParams {
    Export2xParams::new(env.user, dir.to_path_buf())
}

fn old_file(dir: &Path) -> std::path::PathBuf {
    dir.join("digital_wellbeing.db")
}

#[test]
fn export_for_pulse_2_step_1_stops_while_the_old_file_is_locked() {
    let (env, dir) = way("x1");
    let before = hash_folder(&dir).expect("hash");
    let holder = Connection::open(old_file(&dir)).expect("open as Pulse 2.x does");
    holder.execute_batch("BEGIN EXCLUSIVE").expect("hold the file");
    assert!(old_file_is_locked(&dir), "the check sees the lock");
    let e = env.store.export_for_pulse_2(&params(&env, &dir)).expect_err("a file that 2.x has open is not written");
    assert!(matches!(e, StoreError::Pulse2Running { .. }), "{e}");
    assert!(e.to_string().contains("Close Pulse 2"), "{e}");
    holder.execute_batch("ROLLBACK").expect("let go");
    drop(holder);
    assert!(!old_file_is_locked(&dir));
    assert_eq!(hash_folder(&dir).expect("hash"), before, "no file of the old folder changed, no copy was made");
}

#[test]
fn export_for_pulse_2_step_2_makes_the_copy_first_and_never_overwrites_one() {
    let (env, dir) = way("x2");
    let (state, _) = dump(&old_file(&dir));
    let r = env.store.export_for_pulse_2(&params(&env, &dir)).expect("the export");
    assert_eq!(r.undo_copy.as_deref(), Some("digital_wellbeing.db.before-pulse3"));
    let copy = dir.join("digital_wellbeing.db.before-pulse3");
    assert!(copy.is_file());
    let (copy_state, v) = dump(&copy);
    assert_eq!(copy_state, state, "the copy holds the file as it was before the write");
    assert_eq!(v, 1, "the copy keeps the format number of the old file");
    assert_ne!(dump(&old_file(&dir)).0, state, "the old file got the rows");
    // A second write makes a second copy, with another name: the first copy is the way back to the first state.
    let c = Connection::open(old_file(&dir)).expect("open");
    c.execute("DELETE FROM AppUsageSession WHERE AppName = 'code'", []).expect("take a row away");
    drop(c);
    let r2 = env.store.export_for_pulse_2(&params(&env, &dir)).expect("the export again");
    assert_eq!(r2.undo_copy.as_deref(), Some("digital_wellbeing.db.before-pulse3-2"));
    assert_eq!(dump(&copy).0, copy_state, "the first copy is not changed");
}

/// A link with the name of the undo copy must not be followed: the copy goes to a free name and the link target is not made.
#[cfg(unix)]
#[test]
fn export_for_pulse_2_step_2_does_not_follow_a_link_with_the_name_of_the_copy() {
    let (env, dir) = way("undo-link");
    let outside = dir.join("outside-target");
    std::os::unix::fs::symlink(&outside, dir.join("digital_wellbeing.db.before-pulse3")).expect("a dangling link");
    let r = env.store.export_for_pulse_2(&params(&env, &dir)).expect("export");
    assert_eq!(r.undo_copy.as_deref(), Some("digital_wellbeing.db.before-pulse3-2"));
    assert!(!outside.exists(), "the link was followed");
}

#[test]
fn export_for_pulse_2_step_3_writes_all_rows_in_one_transaction() {
    let (env, dir) = way("x3");
    let (state, version) = dump(&old_file(&dir));
    let mut p = params(&env, &dir);
    p.fail_after_rows = Some(2);
    env.store.export_for_pulse_2(&p).expect_err("the write stops in the middle");
    let copy = dir.join("digital_wellbeing.db.before-pulse3");
    assert_eq!(dump(&old_file(&dir)).0, state, "a stop in the middle leaves the old state, never a state between");
    assert_eq!(dump(&copy).0, state, "and the copy holds the same");
    // The finished state: all rows, the format number is the one of 2.x.
    let r = env.store.export_for_pulse_2(&params(&env, &dir)).expect("the export");
    assert_eq!(r.written, 3);
    let (after, v) = dump(&old_file(&dir));
    assert_eq!(v, version, "user_version is left as it is");
    assert_eq!(after.len(), state.len() + 3);
}

#[test]
fn export_for_pulse_2_step_4_writes_only_rows_that_pulse_3_tracked() {
    let (env, dir) = way("x4");
    let f = old_file(&dir);
    let (apps, segs, periods) = (count(&f, "AppUsageSession"), count(&f, "ScreenTimeSession"), count(&f, "ScreenTimePeriod"));
    let r = env.store.export_for_pulse_2(&params(&env, &dir)).expect("the export");
    // Written: the app row, the 60 minute segment and the day row. Not written: the imported rows (they are in the old
    // file already), the open row and the segment under 30 s.
    assert_eq!((r.written, r.skipped_overlap, r.not_written), (3, 0, 2));
    assert_eq!(count(&f, "AppUsageSession"), apps + 1);
    assert_eq!(count(&f, "ScreenTimeSession"), segs + 1, "the segment of 20 s is not written (8.4)");
    assert_eq!(count(&f, "ScreenTimePeriod"), periods + 1);
    let c = Connection::open_with_flags(&f, OpenFlags::SQLITE_OPEN_READ_ONLY).expect("open");
    let (name, path, s, e): (String, String, i64, i64) = c
        .query_row("SELECT AppName, ExecutablePath, StartTime, EndTime FROM AppUsageSession WHERE AppName = 'code'", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .expect("the written app row");
    assert_eq!((name.as_str(), path.as_str()), ("code", "C:\\code.exe"));
    assert_eq!(s, tk(2026, 12, 3, 8, 0, 0), "wall clock ticks (8.3)");
    assert_eq!(e - s, 3600 * 10_000_000);
    let secs: i64 = c.query_row("SELECT AccumulatedActiveSeconds FROM ScreenTimePeriod WHERE SessionDate = '2026-12-03'", [], |r| r.get(0)).expect("day row");
    assert_eq!(secs, 3620, "the day total counts the short segment");
    // `--from` limits the days.
    let (env2, dir2) = way("x4b");
    let mut p = params(&env2, &dir2);
    p.from_day = Some(OWN_DAY + 1);
    let r = env2.store.export_for_pulse_2(&p).expect("the export from a later day");
    assert_eq!(r.written, 0);
    assert_eq!(r.undo_copy, None, "nothing to write: no copy");
}

#[test]
fn export_for_pulse_2_step_5_skips_a_row_that_overlaps_so_a_second_run_writes_nothing() {
    let (env, dir) = way("x5");
    let f = old_file(&dir);
    // 2.x tracked the same time of day for 15 minutes (wall 08:30 to 08:45).
    let c = Connection::open(&f).expect("open");
    c.execute(
        "INSERT INTO AppUsageSession(AppName, ExecutablePath, WindowTitle, StartTime, EndTime) VALUES ('other', '', NULL, ?1, ?2)",
        [tk(2026, 12, 3, 8, 30, 0), tk(2026, 12, 3, 8, 45, 0)],
    )
    .expect("a 2.x row");
    drop(c);
    let r = env.store.export_for_pulse_2(&params(&env, &dir)).expect("the export");
    assert_eq!((r.written, r.skipped_overlap), (2, 1), "the app row overlaps; the segment and the day row are written");
    let again = env.store.export_for_pulse_2(&params(&env, &dir)).expect("the second export");
    assert_eq!(again.written, 0, "a second run writes nothing");
    assert_eq!(again.skipped_overlap, 3, "the app row still overlaps the row of 2.x; the segment and the day row are there already");
    assert_eq!(again.undo_copy, None);
    assert_eq!(count(&f, "AppUsageSession"), 2, "the imported row and the row of 2.x; the Pulse 3 row was skipped");
}

#[test]
fn export_for_pulse_2_step_6_reports_and_a_dry_run_writes_nothing() {
    let (env, dir) = way("x6");
    let before = hash_folder(&dir).expect("hash");
    let mut p = params(&env, &dir);
    p.dry_run = true;
    let r = env.store.export_for_pulse_2(&p).expect("a dry run");
    assert_eq!((r.written, r.skipped_overlap, r.not_written, r.undo_copy), (3, 0, 2, None), "the counts of a real run, and no copy");
    assert_eq!(hash_folder(&dir).expect("hash"), before, "a dry run changes no file and adds none");
    // The default target is the folder of the latest import.
    let target = env.store.pulse2_default_target(env.user).expect("a target");
    assert_eq!(target.as_deref(), Some(&*dir.to_string_lossy()));
    // No old file at the target.
    let empty = TestDir::new("x6-empty");
    let e = env.store.export_for_pulse_2(&Export2xParams::new(env.user, empty.to_path_buf())).expect_err("no old file");
    assert!(matches!(e, StoreError::Pulse2FileMissing { .. }), "{e}");
}

#[test]
fn export_for_pulse_2_on_a_2x_fixture_folder_changes_no_other_file_and_a_later_import_does_not_count_twice() {
    let old = Old::new("xf-old");
    old.seed_fixture();
    let dir = old.finish();
    let others = |dir: &Path| -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = fs::read_dir(dir)
            .expect("list")
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n != "digital_wellbeing.db" && !n.starts_with("digital_wellbeing.db.before-pulse3"))
            .map(|n| (n.clone(), crate::import::sha256_hex(&fs::read(dir.join(&n)).expect("read"))))
            .collect();
        v.sort();
        v
    };
    let others_before = others(&dir);
    assert!(others_before.len() >= 2, "settings.json and theme.json: {others_before:?}");
    let mut env = Env::new("xf-new");
    let z = berlin_2026;
    let ip = ImportParams { user: env.user, now_ms: NOW, offset_at: &z };
    let src = [ImportSource { label: LABEL_PULSE, dir: dir.to_path_buf() }];
    env.store.import_2x(&src, &ip).expect("the first import");
    let user = env.user;
    app_row(&mut env.store, user, "code", at(TODAY, 8, 0), at(TODAY, 9, 30)).expect("an app row");
    screen_row(&mut env.store, user, at(TODAY, 8, 0), at(TODAY, 9, 30)).expect("a segment");
    let f = old_file(&dir);
    let before_rows = count(&f, "AppUsageSession");
    let r = env.store.export_for_pulse_2(&params(&env, &dir)).expect("the export");
    assert_eq!((r.written, r.skipped_overlap), (3, 0));
    assert_eq!(count(&f, "AppUsageSession"), before_rows + 1);
    assert_eq!(others(&dir), others_before, "every other file of the old folder has the same hash");
    assert_eq!(dump(&f).1, 1, "the 2.x format number");
    assert_eq!(sha256_file(&dir.join("digital_wellbeing.db.before-pulse3")).is_ok(), true);
    assert_eq!(env.store.export_for_pulse_2(&params(&env, &dir)).expect("again").written, 0);
    // The person goes back to Pulse 3: a later import reads the written rows and does not count the day twice.
    let day_before = env.store.day_totals(user, TODAY, TODAY).expect("totals")[0].screen_ms;
    let rows_before = env.store.rows_for_range(UsageTable::AppUse, user, TODAY, TODAY).expect("rows").len();
    let later = env.store.import_2x(&src, &ip).expect("the later import");
    assert!(later.skipped.is_empty());
    assert_eq!(env.store.day_totals(user, TODAY, TODAY).expect("totals")[0].screen_ms, day_before, "the day is counted once");
    assert_eq!(env.store.rows_for_range(UsageTable::AppUse, user, TODAY, TODAY).expect("rows").len(), rows_before);
    assert_eq!(env.store.totals_mismatches().expect("check"), Vec::<String>::new());
    assert_eq!(others(&dir), others_before);
}

#[test]
fn delete_old_folders_removes_only_pulse_2_folders_and_counts_them() {
    let a = TestDir::new("del-a");
    fs::write(a.join("digital_wellbeing.db"), b"x").expect("write");
    fs::create_dir_all(a.join("backups")).expect("dir");
    fs::write(a.join("backups/one.zip"), b"y").expect("write");
    let b = TestDir::new("del-b");
    fs::write(b.join("settings.json"), b"{}").expect("write");
    let data = TestDir::new("del-data");
    fs::write(data.join("pulse3.db"), b"z").expect("write");
    let d = delete_old_folders(&[a.to_path_buf(), b.to_path_buf()], &data).expect("delete");
    assert_eq!((d.folders, d.files), (2, 3));
    assert!(!a.exists() && !b.exists());
    // A folder that holds the data of Pulse 3 is never removed.
    let e = delete_old_folders(&[data.to_path_buf()], &data).expect_err("the data of Pulse 3 stays");
    assert!(matches!(e, StoreError::BadArgument(_)), "{e}");
    assert!(data.join("pulse3.db").exists());
}
