//! The file, the key, the lock, crash repair, the safety copies, deletes and retention.

use super::*;
use rusqlite::{Connection, OpenFlags};

fn raw_open(dir: &Path, key: &Key) -> Connection {
    let c = Connection::open_with_flags(dir.join(DB_NAME), OpenFlags::default()).expect("open");
    crate::store::apply_key(&c, key).expect("key");
    c
}

fn count(c: &Connection, q: &str) -> i64 {
    c.query_row(q, [], |r| r.get(0)).expect(q)
}

#[test]
fn schema_file_equals_the_spec_appendix() {
    let spec = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec/data-format.md"))
        .expect("read the spec");
    let i = spec.find("## Appendix A").expect("appendix");
    let j = spec[i..].find("```sql\n").expect("sql block") + i + 7;
    let k = spec[j..].find("-- first meta rows").expect("first meta rows") + j;
    let in_spec = spec[j..k].trim_end().to_string();
    let ours = include_str!("../schema.sql");
    let body: String = ours.lines().filter(|l| !l.starts_with("-- ")).collect::<Vec<_>>().join("\n");
    assert_eq!(body.trim_end(), in_spec.trim_end(), "src/schema.sql differs from Appendix A of spec/data-format.md");
}

#[test]
fn a_new_folder_gets_format_2_with_the_first_rows() {
    let env = Env::new("new");
    let c = &env.store.reader.conn;
    assert_eq!(env.store.format_version().unwrap(), FORMAT_VERSION);
    assert_eq!(FORMAT_VERSION, 2);
    assert_eq!(count(c, "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'"), 21);
    let mode: String = c.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
    assert_eq!(mode, "wal");
    assert_eq!(count(c, "PRAGMA synchronous"), 1, "NORMAL");
    assert_eq!(count(c, "PRAGMA temp_store"), 2, "MEMORY");
    assert_eq!(count(c, "PRAGMA foreign_keys"), 1);
    assert_eq!(count(c, "PRAGMA page_size"), 4096);
    let mc: String = c.query_row("SELECT sqlite3mc_version()", [], |r| r.get(0)).unwrap();
    assert!(mc.starts_with("SQLite3 Multiple Ciphers 2.8.0"), "{mc}");
    assert_eq!(count(c, "SELECT value FROM meta WHERE key = 'created_ms'"), NOW);
    assert_eq!(count(c, "SELECT count(*) FROM device WHERE dev = 1 AND flags = 1 AND os = 1 AND length(uuid) = 16"), 1);
    assert_eq!(env.store.dev(), 1);
    assert!(env.store.open_report().created);
    // the uuid of the person and of the device are version 4
    let u: Vec<u8> = c.query_row("SELECT uuid FROM device", [], |r| r.get(0)).unwrap();
    assert_eq!(u[6] >> 4, 4);
    assert_eq!(u[8] >> 6, 0b10);
}

#[test]
fn the_file_is_really_encrypted() {
    const MARKER: &str = "PULSE-STORE-MARKER-9d41c7e2";
    let mut env = Env::new("enc");
    let user = env.user;
    // the marker goes into rows as an app name, an app path and a site host
    let app = env.store.app_id("markerapp", MARKER, &format!("C:\\{MARKER}\\x.exe")).unwrap();
    let site = env.store.site_id(&format!("{MARKER}.example")).unwrap();
    env.store
        .transaction(|t| {
            for i in 0..300 {
                let s = at(TODAY, 1, 0) + i * 10 * 1000;
                t.save_closed_row(
                    &NewRow { user, start_ms: s, off_min: 0, detail: NewDetail::App { app_id: app } },
                    s + 5000,
                    0,
                    None,
                    None,
                )?;
                t.save_closed_row(
                    &NewRow { user, start_ms: s, off_min: 0, detail: NewDetail::Web { app_id: app, site_id: site } },
                    s + 5000,
                    0,
                    None,
                    None,
                )?;
            }
            Ok(())
        })
        .unwrap();
    let db = env.dir.join(DB_NAME);
    let wal = env.dir.join("pulse3.db-wal");
    // control: the same text in a plain file is found by the scan, and the header of a plain file is plain
    let plain = env.dir.join("control.db");
    {
        let c = Connection::open(&plain).unwrap();
        c.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE t(v TEXT)").unwrap();
        c.execute("INSERT INTO t VALUES (?1)", [MARKER]).unwrap();
        c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    }
    let contains =
        |p: &Path| std::fs::read(p).map(|b| b.windows(MARKER.len()).any(|w| w == MARKER.as_bytes())).unwrap_or(false);
    assert!(contains(&plain), "the control scan must find the text in a plain file");
    assert_eq!(&file_bytes(&plain)[..16], b"SQLite format 3\0");
    // with the connection open: the WAL has data, and neither file holds the text
    assert!(
        std::fs::metadata(&wal).map(|m| m.len()).unwrap_or(0) > 0,
        "the WAL must have data, else it was not tested"
    );
    assert!(!contains(&wal), "the text is in the WAL file");
    assert!(!contains(&db), "the text is in the data file");
    // plain SQLite cannot open the file
    env.store.reader.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
    assert_ne!(&file_bytes(&db)[..16], b"SQLite format 3\0", "the header must not be the plain header");
    assert!(!contains(&db));
    let store = env.store;
    store.close().unwrap();
    assert!(plain_read_fails(&db), "plain SQLite opened an encrypted file");
    assert!(!contains(&db) && !contains(&wal));
    // the right key reads it
    let c = raw_open(&env.dir, &TEST_KEY);
    assert_eq!(count(&c, "SELECT count(*) FROM app_use"), 300);
    assert_eq!(count(&c, &format!("SELECT count(*) FROM app WHERE name = '{MARKER}'")), 1);
}

#[test]
fn opening_with_the_key_takes_no_key_stretching() {
    // data-format U3: a raw key has no password step, so an open is fast. Measured and printed; the bar is loose
    // here because a test setup can be slow. A passphrase would take several hundred ms.
    let dir = TestDir::new("opentime");
    let t = std::time::Instant::now();
    let s = Store::open(&dir, &params()).unwrap();
    let new_ms = t.elapsed().as_secs_f64() * 1000.0;
    s.close().unwrap();
    let t = std::time::Instant::now();
    let s = Store::open(&dir, &params()).unwrap();
    let again_ms = t.elapsed().as_secs_f64() * 1000.0;
    s.close().unwrap();
    println!("open_new_file_ms={new_ms:.1} open_existing_file_ms={again_ms:.1}");
    assert!(again_ms < 1000.0, "opening took {again_ms} ms");
}

#[test]
fn key_files_are_made_once_and_two_folders_get_two_keys() {
    let a = TestDir::new("keya");
    let b = TestDir::new("keyb");
    let p = OpenParams::new(NOW, 1, "test"); // no fixed key: the key files are used
    let s = Store::open(&a, &p).unwrap();
    s.close().unwrap();
    let s = Store::open(&b, &p).unwrap();
    s.close().unwrap();
    let ka = file_bytes(&a.join(KEY_NAME));
    let kb = file_bytes(&b.join(KEY_NAME));
    assert_eq!(ka.len(), 40);
    assert_eq!(&ka[..8], b"PULSEK01");
    assert_eq!(ka, file_bytes(&a.join(KEY_BAK_NAME)), "the second copy is identical");
    assert_ne!(ka, kb, "two new files get two different keys");
    assert!(ka[8..].iter().any(|x| *x != 0));
    // the file is not readable with the key of the other folder
    std::fs::copy(b.join(KEY_NAME), a.join(KEY_NAME)).unwrap();
    std::fs::copy(b.join(KEY_NAME), a.join(KEY_BAK_NAME)).unwrap();
    let before = fnv(&a.join(DB_NAME));
    match Store::open(&a, &p) {
        Err(StoreError::WrongKey { .. }) => {}
        other => panic!("expected WrongKey, got {:?}", other.map(|_| ()).map_err(|e| e.to_string())),
    }
    assert_eq!(before, fnv(&a.join(DB_NAME)), "a refused open changed the file");
}

#[test]
fn a_missing_key_file_is_named_and_the_second_copy_is_tried_first() {
    let dir = TestDir::new("keymissing");
    let p = OpenParams::new(NOW, 1, "test");
    Store::open(&dir, &p).unwrap().close().unwrap();
    let key = file_bytes(&dir.join(KEY_NAME));
    // 1. pulse.key is gone: the copy is used, and pulse.key is written again
    std::fs::remove_file(dir.join(KEY_NAME)).unwrap();
    let s = Store::open(&dir, &p).unwrap();
    assert_eq!(s.open_report().restored_key_files, vec![KEY_NAME.to_string()]);
    s.close().unwrap();
    assert_eq!(file_bytes(&dir.join(KEY_NAME)), key);
    // 2. both are gone: refused, both named, nothing changed
    std::fs::remove_file(dir.join(KEY_NAME)).unwrap();
    std::fs::remove_file(dir.join(KEY_BAK_NAME)).unwrap();
    let before = fnv(&dir.join(DB_NAME));
    match Store::open(&dir, &p) {
        Err(e @ StoreError::MissingKey { .. }) => {
            let text = e.to_string();
            assert!(text.contains("pulse.key is missing") && text.contains("pulse.key.bak is missing"), "{text}");
        }
        other => panic!("expected MissingKey, got {:?}", other.map(|_| ()).map_err(|e| e.to_string())),
    }
    assert_eq!(before, fnv(&dir.join(DB_NAME)));
    assert!(!dir.join(KEY_NAME).exists(), "a refused open must not make a new key");
    // 3. a damaged key file and a good copy
    std::fs::write(dir.join(KEY_NAME), b"garbage").unwrap();
    std::fs::write(dir.join(KEY_BAK_NAME), &key).unwrap();
    let s = Store::open(&dir, &p).unwrap();
    assert_eq!(s.open_report().restored_key_files, vec![KEY_NAME.to_string()]);
    s.close().unwrap();
    assert_eq!(file_bytes(&dir.join(KEY_NAME)), key);
}

#[test]
fn a_higher_format_number_is_refused_and_the_file_is_not_changed() {
    let mut env = Env::new("higher");
    let user = env.user;
    app_row(&mut env.store, user, "chrome", at(TODAY, 9, 0), at(TODAY, 9, 5)).unwrap();
    let Env { dir, store, .. } = env;
    store.close().unwrap();
    {
        let c = raw_open(&dir, &TEST_KEY);
        c.execute_batch("PRAGMA user_version = 5").unwrap();
    }
    let db = dir.join(DB_NAME);
    let before = file_bytes(&db);
    let hash = fnv(&db);
    match Store::open(&dir, &params()) {
        Err(e @ StoreError::NewerFormat { found: 5, supported: 2 }) => {
            let t = e.to_string();
            assert!(t.contains('5') && t.contains('2'), "the message names both numbers: {t}");
        }
        other => panic!("expected NewerFormat, got {:?}", other.map(|_| ()).map_err(|e| e.to_string())),
    }
    match Reader::open_with_key_for_test(&dir) {
        Err(StoreError::NewerFormat { found: 5, supported: 2 }) => {}
        other => panic!("the reader must refuse too: {:?}", other.map(|_| ()).map_err(|e| e.to_string())),
    }
    assert_eq!(hash, fnv(&db));
    assert_eq!(before, file_bytes(&db), "the bytes of the file changed");
    assert!(!dir.join("pulse3.db-wal").exists() || std::fs::metadata(dir.join("pulse3.db-wal")).unwrap().len() == 0);
    // the number is still 5 and the data is still there
    let c = raw_open(&dir, &TEST_KEY);
    assert_eq!(count(&c, "PRAGMA user_version"), 5);
    assert_eq!(count(&c, "SELECT count(*) FROM app_use"), 1);
}

impl Reader {
    fn open_with_key_for_test(dir: &Path) -> Result<Reader> {
        Reader::open_with_key(dir, &TEST_KEY)
    }
}

#[test]
fn a_file_that_is_not_a_database_is_refused_and_not_changed() {
    // a text file
    let dir = TestDir::new("text");
    std::fs::write(dir.join(DB_NAME), b"this is just a note, not a database").unwrap();
    let before = fnv(&dir.join(DB_NAME));
    match Store::open(&dir, &params()) {
        Err(StoreError::NotADatabase { .. }) => {}
        other => {
            panic!("expected NotADatabase for a text file, got {:?}", other.map(|_| ()).map_err(|e| e.to_string()))
        }
    }
    assert_eq!(before, fnv(&dir.join(DB_NAME)));
    // a plain SQLite file (what a Pulse 2.x file looks like)
    let dir = TestDir::new("plainsqlite");
    {
        let c = Connection::open(dir.join(DB_NAME)).unwrap();
        c.execute_batch("PRAGMA user_version = 1; CREATE TABLE ScreenTimePeriod(Id INTEGER)").unwrap();
    }
    let before = fnv(&dir.join(DB_NAME));
    match Store::open(&dir, &params()) {
        Err(e @ StoreError::NotADatabase { .. }) => assert!(e.to_string().contains("plain SQLite"), "{e}"),
        other => {
            panic!("expected NotADatabase for a plain file, got {:?}", other.map(|_| ()).map_err(|e| e.to_string()))
        }
    }
    assert_eq!(before, fnv(&dir.join(DB_NAME)));
}

#[test]
fn a_wrong_key_is_refused_and_the_file_is_not_changed() {
    let env = Env::new("wrongkey");
    let Env { dir, store, .. } = env;
    store.close().unwrap();
    let hash = fnv(&dir.join(DB_NAME));
    let other = OpenParams::new(NOW, 1, "test").with_fixed_key([0x42; 32]);
    match Store::open(&dir, &other) {
        Err(StoreError::WrongKey { .. }) => {}
        r => panic!("expected WrongKey, got {:?}", r.map(|_| ()).map_err(|e| e.to_string())),
    }
    assert_eq!(hash, fnv(&dir.join(DB_NAME)));
    assert!(Store::open(&dir, &params()).is_ok(), "the right key still opens it");
}

#[test]
fn a_second_writer_is_refused_with_a_clear_error() {
    let env = Env::new("lock");
    match Store::open(&env.dir, &params()) {
        Err(e @ StoreError::AlreadyOpen { .. }) => {
            assert!(e.to_string().contains("already has the data folder"), "{e}")
        }
        other => panic!("expected AlreadyOpen, got {:?}", other.map(|_| ()).map_err(|e| e.to_string())),
    }
    // a reader is not a writer
    assert!(env.store.new_reader().is_ok());
    let Env { dir, store, .. } = env;
    store.close().unwrap();
    assert!(Store::open(&dir, &params()).is_ok(), "after the first writer stops, a new one can open");
}

/// The child of `a_second_process_is_refused_too`: with the folder in the environment it tries to open it for writing
/// and must be refused. Without the variable (a normal test run) it does nothing.
#[test]
fn lock_child() {
    let Some(dir) = std::env::var_os("PULSE_STORE_LOCK_CHILD_DIR") else { return };
    match Store::open(Path::new(&dir), &params()) {
        Err(StoreError::AlreadyOpen { .. }) => {}
        other => panic!("the second process must be refused, got {:?}", other.map(|_| ()).map_err(|e| e.to_string())),
    }
}

#[test]
fn a_second_process_is_refused_too() {
    let env = Env::new("lockproc");
    let exe = std::env::current_exe().unwrap();
    let out = std::process::Command::new(exe)
        .args(["--exact", "tests::format::lock_child", "--test-threads=1"])
        .env("PULSE_STORE_LOCK_CHILD_DIR", &*env.dir)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && text.contains("1 passed"), "the child process did not run or failed: {text}");
    assert!(text.contains("test result: ok"), "{text}");
}

#[cfg(unix)]
#[test]
fn the_folder_and_its_files_are_private_on_unix() {
    use std::os::unix::fs::PermissionsExt;
    let mut env = Env::new("perms");
    fill_days(&mut env, 100..=100);
    env.store.make_safety_copy(&when(TODAY)).unwrap();
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&env.dir.join(DB_NAME)), 0o600);
    assert_eq!(mode(&env.dir.join(LOCK_NAME)), 0o600);
    assert_eq!(mode(&env.dir.join(SAFETY_DIR).join("pulse3-2026-12-13.db")), 0o600);
    assert_eq!(mode(&env.dir.join(SAFETY_DIR)), 0o700);
    // a folder that the store makes itself is 0700, and the key files are 0600
    let dir = TestDir::new("perms2");
    let sub = dir.join("a").join("Pulse");
    Store::open(&sub, &OpenParams::new(NOW, 1, "test")).unwrap().close().unwrap();
    assert_eq!(mode(&sub), 0o700);
    assert_eq!(mode(&sub.join(KEY_NAME)), 0o600);
    assert_eq!(mode(&sub.join(KEY_BAK_NAME)), 0o600);
}

#[test]
fn a_dropped_writer_releases_the_lock() {
    let env = Env::new("lockdrop");
    let Env { dir, store, .. } = env;
    drop(store);
    assert!(Store::open(&dir, &params()).is_ok());
}

#[test]
fn crash_recovery_closes_open_rows_at_last_seen() {
    let mut env = Env::new("crash");
    let user = env.user;
    let app = env.store.app_id("chrome", "Chrome", "C:\\chrome.exe").unwrap();
    let audio = env.store.audio_id("Speakers", 4).unwrap();
    let t0 = at(TODAY, 9, 0);
    let (app_r, scr_r, snd_r, foc_r) = env
        .store
        .transaction(|t| {
            let a = t.open_row(&NewRow { user, start_ms: t0, off_min: 0, detail: NewDetail::App { app_id: app } })?;
            let s = t.open_row(&NewRow { user, start_ms: t0, off_min: 0, detail: NewDetail::Screen })?;
            let w =
                t.open_row(&NewRow { user, start_ms: t0, off_min: 0, detail: NewDetail::Sound { audio_id: audio } })?;
            let f = t.open_row(&NewRow {
                user,
                start_ms: t0,
                off_min: 0,
                detail: NewDetail::Focus { planned_min: 25, level: 0 },
            })?;
            Ok((a, s, w, f))
        })
        .unwrap();
    // no total changes when a row opens
    assert!(env.store.day_totals(user, TODAY, TODAY).unwrap().is_empty());
    // "last seen" every 10 s: the last note is 30 s after the start
    env.store
        .transaction(|t| {
            for k in 1..=3 {
                for r in [&app_r, &scr_r, &snd_r, &foc_r] {
                    t.set_last_seen(r, t0 + k * 10_000)?;
                }
            }
            t.note_sound(
                &snd_r,
                &SoundStats { avg_vol: 0.5, max_spl: 70.0, listen_ms: 25_000, harm_ms: 5_000, was_harmful: true },
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(env.store.open_rows(user).unwrap().len(), 4);
    let env = env.crash();
    let rep = env.store.open_report();
    assert!(rep.unclean_stop);
    assert_eq!(rep.recovered_rows.len(), 4, "{:?}", rep.recovered_rows);
    assert!(env.store.open_rows(user).unwrap().is_empty());
    let rows = env.store.rows_for_day(UsageTable::AppUse, user, TODAY).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].end_ms, t0 + 30_000, "closed at last seen");
    assert_eq!(rows[0].flags, flags::CRASH);
    let foc = env.store.rows_for_day(UsageTable::FocusSession, user, TODAY).unwrap();
    assert_eq!(foc[0].focus.unwrap().completed, false, "a focus row closed after a crash is not completed");
    // the totals follow the rows
    let tot = env.store.day_totals(user, TODAY, TODAY).unwrap();
    assert_eq!(tot.len(), 1);
    assert_eq!(
        (tot[0].app_ms, tot[0].screen_ms, tot[0].segs, tot[0].listen_ms, tot[0].harm_ms, tot[0].focus_n),
        (30_000, 30_000, 1, 25_000, 5_000, 0)
    );
    assert_eq!(env.store.totals_mismatches().unwrap(), Vec::<String>::new());
    // the new run goes on: new rows can open and the counter did not repeat
    let ids: Vec<RowId> = vec![app_r.id, scr_r.id, snd_r.id, foc_r.id];
    let mut env = env;
    let user = env.user;
    let n = env
        .store
        .transaction(|t| t.open_row(&NewRow { user, start_ms: t0 + 60_000, off_min: 0, detail: NewDetail::Screen }))
        .unwrap();
    assert!(!ids.contains(&n.id) && n.id.seq > ids.iter().map(|i| i.seq).max().unwrap());
}

#[test]
fn row_ids_are_the_device_and_a_counter_that_never_repeats() {
    let mut env = Env::new("rowid");
    let user = env.user;
    let r1 = screen_row(&mut env.store, user, at(TODAY, 8, 0), at(TODAY, 8, 1)).unwrap();
    let r2 = screen_row(&mut env.store, user, at(TODAY, 8, 2), at(TODAY, 8, 3)).unwrap();
    assert_eq!(r1.id, RowId { dev: 1, seq: 1 });
    assert_eq!(r2.id, RowId { dev: 1, seq: 2 });
    assert_eq!(r1.id.to_string(), "1:1");
    assert_eq!("1:41".parse::<RowId>().unwrap(), RowId { dev: 1, seq: 41 });
    // a batch that fails writes nothing and hands out no number for good
    let before = env.store.rows_for_range(UsageTable::ScreenSeg, user, 0, i64::MAX).unwrap().len();
    let err = env.store.transaction(|t| {
        t.save_closed_row(
            &NewRow { user, start_ms: at(TODAY, 9, 0), off_min: 0, detail: NewDetail::Screen },
            at(TODAY, 9, 1),
            0,
            None,
            None,
        )?;
        t.save_closed_row(
            &NewRow { user, start_ms: at(TODAY, 9, 5), off_min: 0, detail: NewDetail::Screen },
            at(TODAY, 9, 1),
            0,
            None,
            None,
        )
    });
    assert!(matches!(err, Err(StoreError::ReversedInterval { .. })));
    assert_eq!(env.store.rows_for_range(UsageTable::ScreenSeg, user, 0, i64::MAX).unwrap().len(), before);
    assert_eq!(
        env.store.day_totals(user, TODAY, TODAY).unwrap()[0].screen_ms,
        120_000,
        "the failed batch left the totals alone"
    );
    // after a crash the counter starts from the stored mark: never a number twice
    let last = screen_row(&mut env.store, user, at(TODAY, 10, 0), at(TODAY, 10, 1)).unwrap();
    let mut env = env.crash();
    let user = env.user;
    let next = screen_row(&mut env.store, user, at(TODAY, 11, 0), at(TODAY, 11, 1)).unwrap();
    assert!(next.id.seq > last.id.seq, "{} then {}", last.id, next.id);
    // after a clean stop it goes on with the exact next number
    let mut env = env.restart();
    let user = env.user;
    let again = screen_row(&mut env.store, user, at(TODAY, 12, 0), at(TODAY, 12, 1)).unwrap();
    assert_eq!(again.id.seq, next.id.seq + 1);
}

#[test]
fn one_open_row_per_person_and_table_and_a_bad_close_leaves_the_row_open() {
    let mut env = Env::new("open1");
    let user = env.user;
    let t0 = at(TODAY, 9, 0);
    let r = env
        .store
        .transaction(|t| t.open_row(&NewRow { user, start_ms: t0, off_min: 0, detail: NewDetail::Screen }))
        .unwrap();
    let e = env
        .store
        .transaction(|t| t.open_row(&NewRow { user, start_ms: t0 + 1, off_min: 0, detail: NewDetail::Screen }));
    assert!(matches!(e, Err(StoreError::OpenRowExists { .. })), "{e:?}");
    // a close before the start is refused; the row stays open
    let e = env.store.transaction(|t| t.close_row(&r, &Close::at(t0 - 5 * MIN)));
    assert!(matches!(e, Err(StoreError::ReversedInterval { .. })));
    assert!(env.store.open_row(UsageTable::ScreenSeg, user).unwrap().is_some());
    // a close after 24 hours is refused too
    let e = env.store.transaction(|t| t.close_row(&r, &Close::at(t0 + 25 * HOUR)));
    assert!(matches!(e, Err(StoreError::TooLong { .. })));
    // a good close
    let c = env.store.transaction(|t| t.close_row(&r, &Close::at(t0 + 5 * MIN))).unwrap();
    assert_eq!(c.ms, 5 * MIN);
    assert!(env.store.open_row(UsageTable::ScreenSeg, user).unwrap().is_none());
    // a closed row cannot be closed again
    let e = env.store.transaction(|t| t.close_row(&r, &Close::at(t0 + 6 * MIN)));
    assert!(matches!(e, Err(StoreError::RowNotOpen { .. })));
    // a clock close sets its flag
    let r2 = env
        .store
        .transaction(|t| t.open_row(&NewRow { user, start_ms: t0 + HOUR, off_min: 0, detail: NewDetail::Screen }))
        .unwrap();
    env.store
        .transaction(|t| t.close_row(&r2, &Close { reason: CloseReason::Clock, ..Close::at(t0 + HOUR + MIN) }))
        .unwrap();
    let rows = env.store.rows_for_day(UsageTable::ScreenSeg, user, TODAY).unwrap();
    assert_eq!(rows.iter().map(|r| r.flags).collect::<Vec<_>>(), vec![0, flags::CLOCK]);
}

#[test]
fn a_closed_row_is_never_changed_in_a_test_build() {
    let mut env = Env::new("guard");
    let user = env.user;
    let r = screen_row(&mut env.store, user, at(TODAY, 8, 0), at(TODAY, 8, 5)).unwrap();
    let e = env
        .store
        .reader
        .conn
        .execute("UPDATE screen_seg SET end_ms = end_ms + 1000 WHERE dev = ?1 AND seq = ?2", [r.id.dev, r.id.seq]);
    let msg = e.expect_err("the guard must stop the update").to_string();
    assert!(msg.contains("a closed row is never changed"), "{msg}");
    // an open row may be updated (that is how it is closed)
    let o = env
        .store
        .transaction(|t| t.open_row(&NewRow { user, start_ms: at(TODAY, 9, 0), off_min: 0, detail: NewDetail::Screen }))
        .unwrap();
    env.store.transaction(|t| t.set_last_seen(&o, at(TODAY, 9, 1))).unwrap();
}

#[test]
fn the_day_of_a_row_follows_its_start_and_its_offset() {
    let mut env = Env::new("dayoff");
    let user = env.user;
    // 2026-12-12 23:30 UTC with +60 is 2026-12-13 00:30 local: day 20800
    let start = at(TODAY - 1, 23, 30);
    let r = env
        .store
        .transaction(|t| {
            t.save_closed_row(
                &NewRow { user, start_ms: start, off_min: 60, detail: NewDetail::Screen },
                start + MIN,
                0,
                None,
                None,
            )
        })
        .unwrap();
    let row = &env.store.rows_for_range(UsageTable::ScreenSeg, user, TODAY - 1, TODAY).unwrap()[0];
    assert_eq!((row.id, row.day, row.off_min), (r.id, TODAY, 60));
    assert_eq!(civil_from_days(TODAY), (2026, 12, 13));
    assert_eq!(days_from_civil(2026, 12, 12), 20_799);
    assert_eq!(local_day(start, 60), TODAY);
    assert_eq!(local_day(start, -300), TODAY - 1);
}

#[test]
fn the_retention_cutoff_follows_the_dotnet_month_rule() {
    // 31 March 2026 minus 1 month is 28 February 2026 (data-format 5.1)
    assert_eq!(retention_cutoff_day(days_from_civil(2026, 3, 31), 1), days_from_civil(2026, 2, 28));
    assert_eq!(retention_cutoff_day(days_from_civil(2026, 12, 13), 12), days_from_civil(2025, 12, 13));
    assert_eq!(retention_cutoff_day(days_from_civil(2026, 1, 15), 2), days_from_civil(2025, 11, 15));
    assert_eq!(retention_cutoff_day(days_from_civil(2028, 3, 31), 1), days_from_civil(2028, 2, 29), "leap year");
}

// ---------------------------------------------------------------------------------------------------------------
// Deletes and retention (data-format section 5)

fn tombstones(c: &Connection) -> Vec<(i64, i64, i64, i64, i64, i64)> {
    // (scope_dev, kind, tbl, day_from, day_to, reason)
    let mut st =
        c.prepare("SELECT scope_dev, kind, tbl, day_from, day_to, reason FROM tombstone ORDER BY seq").unwrap();
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

fn fill_days(env: &mut Env, days: std::ops::RangeInclusive<i64>) {
    let user = env.user;
    for d in days {
        app_row(&mut env.store, user, &format!("app{}", d % 3), at(d, 9, 0), at(d, 9, 30)).unwrap();
        screen_row(&mut env.store, user, at(d, 9, 0), at(d, 10, 0)).unwrap();
    }
}

#[test]
fn delete_range_removes_the_days_the_totals_and_writes_a_record() {
    let mut env = Env::new("delrange");
    let user = env.user;
    fill_days(&mut env, 100..=109);
    let rep = env.store.delete_range(user, 103, 105, &when(TODAY)).unwrap();
    assert_eq!(rep.rows_deleted, 6);
    let c = &env.store.reader.conn;
    assert_eq!(count(c, "SELECT count(*) FROM app_use WHERE day BETWEEN 103 AND 105"), 0);
    assert_eq!(count(c, "SELECT count(*) FROM day_total WHERE day BETWEEN 103 AND 105"), 0);
    assert_eq!(count(c, "SELECT count(*) FROM day_app WHERE day BETWEEN 103 AND 105"), 0);
    assert_eq!(count(c, "SELECT count(*) FROM app_use"), 7);
    assert_eq!(tombstones(c), vec![(0, 2, 0, 103, 105, 1)]);
    assert_eq!(count(c, "PRAGMA freelist_count"), 0, "vacuumed: no deleted row stays in a free page");
    assert_eq!(env.store.totals_mismatches().unwrap(), Vec::<String>::new());
    assert!(matches!(env.store.delete_range(user, 5, 4, &when(TODAY)), Err(StoreError::BadArgument(_))));
}

#[test]
fn delete_all_keeps_settings_categories_and_limits_and_the_counter_goes_on() {
    let mut env = Env::new("delall");
    let user = env.user;
    fill_days(&mut env, 100..=104);
    let app = env.store.app_id("app0", "app0", "").unwrap();
    env.store.set_setting(user, "goal.minutes", Some(SettingValue::Int(240)), NOW).unwrap();
    env.store.set_category(user, app, 1, 0, NOW).unwrap();
    env.store.set_limit(&LimitRow::new(user, app, 60), NOW).unwrap();
    let last = screen_row(&mut env.store, user, at(105, 9, 0), at(105, 9, 1)).unwrap();
    let rep = env.store.delete_all(user, &when(TODAY)).unwrap();
    assert_eq!(rep.rows_deleted, 11);
    let c = &env.store.reader.conn;
    for t in ["app_use", "screen_seg", "day_total", "day_app"] {
        assert_eq!(count(c, &format!("SELECT count(*) FROM {t}")), 0, "{t}");
    }
    assert_eq!(tombstones(c), vec![(0, 2, 0, 0, DAY_END_OF_TIME, 2)]);
    assert_eq!(env.store.setting_int(user, "goal.minutes").unwrap(), Some(240));
    assert_eq!(env.store.category(user, app).unwrap().unwrap().category, 1);
    assert_eq!(env.store.limit(user, app).unwrap().unwrap().daily_min, 60);
    // the apps that settings point to stay; the sweep removed only the unused ones
    assert_eq!(env.store.apps().unwrap().iter().map(|a| a.key.as_str()).collect::<Vec<_>>(), vec!["app0"]);
    // the counter is never used twice, not even after delete all
    let next = screen_row(&mut env.store, user, at(106, 9, 0), at(106, 9, 1)).unwrap();
    assert!(next.id.seq > last.id.seq);
}

#[test]
fn forget_today_removes_the_open_rows_and_today_and_reports_them() {
    let mut env = Env::new("forget");
    let user = env.user;
    fill_days(&mut env, TODAY - 2..=TODAY);
    let app = env.store.app_id("app1", "app1", "").unwrap();
    let t0 = at(TODAY, 11, 0);
    let (o1, o2) = env
        .store
        .transaction(|t| {
            Ok((
                t.open_row(&NewRow { user, start_ms: t0, off_min: 0, detail: NewDetail::App { app_id: app } })?,
                t.open_row(&NewRow { user, start_ms: t0, off_min: 0, detail: NewDetail::Screen })?,
            ))
        })
        .unwrap();
    let rep = env.store.forget_today(user, &when(TODAY)).unwrap();
    assert_eq!(rep.rows_deleted, 4, "two closed rows of today and two open rows");
    assert_eq!(rep.open_rows_deleted.len(), 2);
    assert!(rep.open_rows_deleted.contains(&o1) && rep.open_rows_deleted.contains(&o2));
    assert!(env.store.open_rows(user).unwrap().is_empty());
    assert!(env.store.day_totals(user, TODAY, TODAY).unwrap().is_empty());
    assert_eq!(env.store.day_totals(user, TODAY - 2, TODAY - 1).unwrap().len(), 2, "earlier days stay");
    assert_eq!(tombstones(&env.store.reader.conn), vec![(0, 2, 0, TODAY, TODAY, 3)]);
    // the core's running row is gone: a close now fails clearly
    let e = env.store.transaction(|t| t.close_row(&o2, &Close::at(t0 + MIN)));
    assert!(matches!(e, Err(StoreError::RowNotOpen { .. })));
    assert_eq!(env.store.totals_mismatches().unwrap(), Vec::<String>::new());
}

#[test]
fn retention_removes_old_days_of_this_device_merges_its_record_and_sets_done_day() {
    let mut env = Env::new("retention");
    let user = env.user;
    // today is 2026-12-13; 12 months back is 2025-12-13 (the first kept day)
    let cutoff = days_from_civil(2025, 12, 13);
    fill_days(&mut env, cutoff - 3..=cutoff + 1);
    // a row of another device in the old days must stay (retention is scoped to this PC)
    env.store
        .reader
        .conn
        .execute(
            "INSERT INTO device(dev, uuid, label, os, created_ms, flags) VALUES (2, randomblob(16), NULL, 1, 0, 0)",
            [],
        )
        .unwrap();
    env.store
        .reader
        .conn
        .execute(
            "INSERT INTO screen_seg(dev, seq, user_id, day, start_ms, end_ms, off_min, flags) VALUES (2, 500, ?1, ?2, 0, 1000, 0, 0)",
            [user, cutoff - 3],
        )
        .unwrap();
    env.store
        .reader
        .conn
        .execute(
            "INSERT INTO day_total(user_id, day, dev, screen_ms, segs) VALUES (?1, ?2, 2, 1000, 1)",
            [user, cutoff - 3],
        )
        .unwrap();
    let first = env.store.run_retention(&when(TODAY)).unwrap();
    assert_eq!(
        (first.rows_deleted, first.cutoff_day, first.vacuumed),
        (6, Some(cutoff), true),
        "three old days of two rows each"
    );
    let rep = env.store.run_retention(&when(TODAY)).unwrap();
    assert_eq!(rep.rows_deleted, 0, "the second run finds nothing more");
    let c = &env.store.reader.conn;
    assert_eq!(count(c, &format!("SELECT count(*) FROM app_use WHERE day < {cutoff}")), 0);
    assert_eq!(count(c, &format!("SELECT count(*) FROM app_use WHERE day >= {cutoff}")), 2);
    assert_eq!(
        count(c, &format!("SELECT count(*) FROM screen_seg WHERE dev = 2 AND day = {}", cutoff - 3)),
        1,
        "another PC's row stays"
    );
    // one record, merged: scope_dev is this PC (1), days 0 to cutoff-1, reason 4
    assert_eq!(tombstones(c), vec![(1, 2, 0, 0, cutoff - 1, 4)]);
    assert_eq!(env.store.setting_int(user, "device.retention.done_day").unwrap(), Some(TODAY));
    assert!(!env.store.retention_due(user, TODAY).unwrap());
    assert!(env.store.retention_due(user, TODAY + 1).unwrap());
    // a later run with a later cutoff changes day_to of the same record
    let rep = env.store.run_retention(&when(TODAY + 1)).unwrap();
    assert_eq!(rep.cutoff_day, Some(cutoff + 1));
    assert_eq!(rep.rows_deleted, 2, "the day before the new cutoff goes");
    assert_eq!(tombstones(&env.store.reader.conn), vec![(1, 2, 0, 0, cutoff, 4)]);
    assert_eq!(env.store.totals_mismatches().unwrap(), Vec::<String>::new());
    // months 0 keeps everything but still notes the day
    env.store.set_setting(user, "retention.months", Some(SettingValue::Int(0)), NOW).unwrap();
    let before = count(&env.store.reader.conn, "SELECT count(*) FROM app_use");
    let rep = env.store.run_retention(&when(TODAY + 5)).unwrap();
    assert_eq!((rep.cutoff_day, rep.rows_deleted, rep.vacuumed), (None, 0, false));
    assert_eq!(count(&env.store.reader.conn, "SELECT count(*) FROM app_use"), before);
    assert_eq!(env.store.setting_int(user, "device.retention.done_day").unwrap(), Some(TODAY + 5));
}

// ---------------------------------------------------------------------------------------------------------------
// The safety copies

fn open_copy(path: &Path) -> Connection {
    let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    crate::store::apply_key(&c, &TEST_KEY).expect("a safety copy opens with the key");
    c
}

#[test]
fn the_safety_copy_opens_has_the_same_rows_and_is_one_keyed_file() {
    let mut env = Env::new("copy");
    let user = env.user;
    fill_days(&mut env, 100..=120);
    let p = env.store.make_safety_copy(&when(TODAY)).unwrap();
    assert_eq!(p.file_name().unwrap().to_string_lossy(), "pulse3-2026-12-13.db");
    let c = open_copy(&p);
    for t in ["app_use", "screen_seg", "day_total", "day_app", "app", "device", "meta"] {
        assert_eq!(
            count(&c, &format!("SELECT count(*) FROM {t}")),
            count(&env.store.reader.conn, &format!("SELECT count(*) FROM {t}")),
            "{t}"
        );
    }
    assert_eq!(count(&c, "PRAGMA user_version"), 2);
    assert!(plain_read_fails(&p), "the copy is encrypted");
    let names: Vec<String> = std::fs::read_dir(env.dir.join(SAFETY_DIR))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["pulse3-2026-12-13.db".to_string()], "one file: no -wal, -shm or .part left");
    assert_eq!(env.store.setting_int(user, "device.retention.done_day").unwrap(), Some(0), "unrelated");
    // due only once a day
    assert!(env.store.daily_safety_copy_if_due(&when(TODAY)).unwrap().is_none());
    assert!(env.store.daily_safety_copy_if_due(&when(TODAY + 1)).unwrap().is_some());
}

#[test]
fn only_the_last_seven_safety_copies_are_kept() {
    let mut env = Env::new("seven");
    fill_days(&mut env, 100..=101);
    for d in 0..10 {
        env.store.daily_safety_copy_if_due(&when(TODAY + d)).unwrap().expect("a copy is due each new day");
    }
    let days: Vec<i64> = env.store.safety_copies().iter().map(|c| c.day).collect();
    assert_eq!(days, (TODAY + 3..=TODAY + 9).rev().collect::<Vec<_>>());
    assert_eq!(days.len(), COPIES_KEPT);
}

#[test]
fn a_delete_is_gone_from_the_data_file_and_from_the_safety_copies() {
    let mut env = Env::new("delcopies");
    let user = env.user;
    fill_days(&mut env, 100..=104);
    let old_copy = env.store.make_safety_copy(&when(TODAY - 3)).unwrap();
    env.store.make_safety_copy(&when(TODAY - 2)).unwrap();
    // the copies still hold day 102
    assert_eq!(count(&open_copy(&old_copy), "SELECT count(*) FROM app_use WHERE day = 102"), 1);
    let rep = env.store.delete_range(user, 102, 102, &when(TODAY)).unwrap();
    assert_eq!(rep.safety_copies_removed, 2);
    assert!(!old_copy.exists());
    // one new copy, made after the VACUUM, holds the delete record and no day 102
    let copies = env.store.safety_copies();
    assert_eq!(copies.len(), 1);
    assert_eq!(Some(copies[0].path.clone()), rep.safety_copy_made);
    let c = open_copy(&copies[0].path);
    assert_eq!(count(&c, "SELECT count(*) FROM app_use WHERE day = 102"), 0);
    assert_eq!(count(&c, "SELECT count(*) FROM tombstone WHERE day_from = 102 AND day_to = 102 AND reason = 1"), 1);
    assert_eq!(count(&env.store.reader.conn, "SELECT count(*) FROM app_use WHERE day = 102"), 0);
    // Windows cannot replace a file that a handle holds open: close the test's own handle on the copy of today first.
    drop(c);
    // forget today removes only the copy made today; earlier copies cannot hold today's rows
    env.store.make_safety_copy(&when(TODAY - 1)).unwrap();
    env.store.make_safety_copy(&when(TODAY)).unwrap();
    let rep = env.store.forget_today(user, &when(TODAY)).unwrap();
    assert_eq!(rep.safety_copies_removed, 1);
    let days: Vec<i64> = env.store.safety_copies().iter().map(|c| c.day).collect();
    assert_eq!(days, vec![TODAY - 1], "the copy of today is gone, the copy of yesterday stays");
}

#[test]
fn a_damaged_data_file_is_replaced_by_the_newest_good_safety_copy() {
    let mut env = Env::new("recover");
    fill_days(&mut env, 100..=104);
    env.store.make_safety_copy(&when(TODAY - 1)).unwrap();
    fill_days(&mut env, 105..=106); // rows after the copy
    let newest = env.store.make_safety_copy(&when(TODAY)).unwrap();
    let Env { dir, store, .. } = env;
    store.close().unwrap();
    // damage the newest copy too: the next one must be taken
    let mut bytes = file_bytes(&newest);
    for b in bytes.iter_mut().skip(4096).take(8192) {
        *b ^= 0xA5;
    }
    bytes.truncate(bytes.len().max(8192));
    std::fs::write(&newest, &bytes).unwrap();
    // damage the data file: its first page is overwritten
    let db = dir.join(DB_NAME);
    let mut b = file_bytes(&db);
    for x in b.iter_mut().take(4096) {
        *x = 0x5A;
    }
    std::fs::write(&db, &b).unwrap();
    let e = Store::open(&dir, &params());
    assert!(
        matches!(e, Err(StoreError::WrongKey { .. }) | Err(StoreError::NotADatabase { .. })),
        "{:?}",
        e.map(|_| ()).map_err(|e| e.to_string())
    );
    let s = Store::open_or_recover(&dir, &params()).expect("recover from the copy of the day before");
    assert_eq!(s.open_report().restored_from_safety_copy.as_deref(), Some("pulse3-2026-12-12.db"));
    assert_eq!(
        count(&s.reader.conn, "SELECT count(*) FROM app_use"),
        5,
        "the rows of days 100 to 104, not those of the later days"
    );
    assert_eq!(s.format_version().unwrap(), 2);
    assert_eq!(s.totals_mismatches().unwrap(), Vec::<String>::new());
    // the damaged file is kept under another name
    let kept: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".damaged-"))
        .collect();
    assert_eq!(kept.len(), 1, "{kept:?}");
    // with no good copy nothing is changed
    s.close().unwrap();
    for c in list_copies(&dir) {
        std::fs::write(&c.path, b"gone").unwrap();
    }
    std::fs::write(&db, vec![0x5Au8; 8192]).unwrap();
    let before = fnv(&db);
    assert!(matches!(Store::open_or_recover(&dir, &params()), Err(StoreError::NoGoodSafetyCopy { .. })));
    assert_eq!(before, fnv(&db));
}

#[test]
fn a_reader_reads_while_the_writer_writes() {
    let mut env = Env::new("reader");
    let user = env.user;
    fill_days(&mut env, 100..=102);
    let r = env.store.new_reader().unwrap();
    assert_eq!(r.day_totals(user, 100, 102).unwrap().len(), 3);
    screen_row(&mut env.store, user, at(103, 9, 0), at(103, 9, 1)).unwrap();
    assert_eq!(r.day_totals(user, 100, 103).unwrap().len(), 4, "a later read sees the commit");
    let rr = Reader::open_with_key(&env.dir, &TEST_KEY).unwrap();
    assert_eq!(rr.day_totals(user, 100, 103).unwrap().len(), 4);
}
