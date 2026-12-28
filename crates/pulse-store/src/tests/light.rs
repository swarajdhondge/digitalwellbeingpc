//!: the move from the light version to the full version (data-format 6.7). The light file is a real user-mode file
//! (its own key files, a person, rows made by the same code as the service, 2.x screen time, a limit, a category, a setting).

use super::*;
use crate::import::{LightParams, hash_folder};
use crate::synth::{SynthParams, write_synthetic_days};

const SID: &str = "S-1-5-21-111-222-333-1001";

fn params_for_light() -> LightParams<'static> {
    LightParams { sys_kind: 1, sys_id: SID, now_ms: NOW }
}

#[derive(Default, Clone, Copy)]
struct Make {
    /// Add a wrong number to one day total of the light file (the compare must refuse the move).
    tamper: bool,
    /// Leave one row open, as a light service that is killed leaves it.
    open_row: bool,
}

type Totals = Vec<(i64, i64, i64, i64, i64, i64, i64, i64, i64, i64)>;

/// A light data folder that was closed cleanly, and what the light file said before it was closed.
struct Light {
    dir: TestDir,
    totals: Totals,
    apps: Vec<(i64, String, i64, i64)>,
    device_uuid: Vec<u8>,
}

fn light(name: &str, make: Make) -> Light {
    let dir = TestDir::new(name);
    let mut s = Store::open(&dir, &OpenParams::new(NOW, 1, "test")).expect("open the light file");
    let user = s.user_for_system(1, SID, NOW).expect("the person").id;
    let p = SynthParams {
        days: 5,
        app_switches_per_hour: 20,
        active_hours: 4,
        segments_per_day: 4,
        apps: 6,
        seed: 7,
        first_day: TODAY - 6,
        off_min: 60,
    };
    write_synthetic_days(&mut s, user, &p).expect("rows of five days");
    // A day that only 2.x counted (`imp_ms`), a website row, a limit, a category and a setting.
    s.transaction(|t| t.add_imported_screen_ms(user, TODAY - 30, 3 * HOUR)).expect("2.x screen time");
    let site = s.site_id("example.org").expect("a site");
    let app = s.app_id("app01", "Application 01", "").expect("an app");
    s.transaction(|t| {
        t.save_closed_row(
            &NewRow { user, start_ms: at(TODAY - 2, 12, 0), off_min: 0, detail: NewDetail::Web { app_id: app, site_id: site } },
            at(TODAY - 2, 12, 20),
            0,
            None,
            None,
        )
    })
    .expect("a website row");
    s.set_limit(
        &LimitRow {
            user,
            app_id: app,
            enabled: true,
            daily_min: 45,
            sched_on: false,
            sched_sh: 9,
            sched_sm: 0,
            sched_eh: 17,
            sched_em: 0,
            level: 1,
            remind_min: None,
            changed_ms: 0,
            changed_dev: 0,
        },
        NOW,
    )
    .expect("a limit");
    s.set_category(user, app, 2, 1, NOW).expect("a category");
    s.set_setting(user, "ui.theme", Some(SettingValue::Text("Light".into())), NOW).expect("a setting");
    if make.open_row {
        s.transaction(|t| t.open_row(&NewRow { user, start_ms: at(TODAY, 8, 0), off_min: 0, detail: NewDetail::App { app_id: app } }))
            .expect("an open row");
    }
    if make.tamper {
        s.conn()
            .execute("UPDATE day_total SET screen_ms = screen_ms + 1000 WHERE day = ?1", [TODAY - 2])
            .expect("a wrong total");
    }
    let totals = totals_of(&s, user);
    let apps = apps_of(&s, user);
    let uuid = device_uuid(s.conn(), 1);
    s.close().expect("close the light file");
    Light { dir, totals, apps, device_uuid: uuid }
}

fn totals_of(r: &Reader, user: i64) -> Totals {
    r.day_totals(user, 0, i64::MAX)
        .expect("the totals")
        .into_iter()
        .map(|t| (t.day, t.screen_ms, t.imp_ms, t.segs, t.app_ms, t.web_ms, t.listen_ms, t.harm_ms, t.focus_n, t.focus_ms))
        .collect()
}

fn apps_of(r: &Reader, user: i64) -> Vec<(i64, String, i64, i64)> {
    r.day_apps(user, 0, i64::MAX).expect("the app totals").into_iter().map(|a| (a.day, a.app_key, a.ms, a.n)).collect()
}

fn count(s: &Store, table: &str) -> i64 {
    s.conn().query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).expect("count")
}

fn device_uuid(c: &rusqlite::Connection, dev: i64) -> Vec<u8> {
    c.query_row("SELECT uuid FROM device WHERE dev = ?1", [dev], |r| r.get(0)).expect("a device")
}

#[test]
fn the_move_keeps_every_day_total_and_takes_over_the_device_of_the_light_file() {
    let l = light("light-from", Make::default());
    let want = l.totals.clone();
    assert!(want.len() >= 6, "five days and the 2.x day: {want:?}");
    assert!(want.iter().any(|t| t.2 > 0), "the 2.x day keeps its imp_ms");
    let before = hash_folder(&l.dir).expect("hash the light folder");
    let listing = std::fs::read_dir(&*l.dir).unwrap().count();

    let mut e = Env::new("light-to");
    let rep = e.store.import_user_mode(&l.dir, &params_for_light()).expect("the move");
    assert!(rep.device_taken_over, "a new file takes over the device of the same PC: {rep:?}");
    assert!(rep.rows > 0 && rep.days_compared as usize >= want.len(), "{rep:?}");
    assert_eq!(rep.open_skipped, 0);

    // Every day total, every app total: the same numbers, under the person of this file.
    let dst_reader = e.store.new_reader().expect("a reader");
    assert_eq!(totals_of(&dst_reader, e.user), want);
    assert_eq!(apps_of(&dst_reader, e.user), l.apps);
    assert!(dst_reader.totals_mismatches().expect("the doctor").is_empty(), "the totals follow the rows");
    // The same PC: the device of this file has the uuid of the light file, and the counter is above every moved row.
    assert_eq!(device_uuid(e.store.conn(), 1), l.device_uuid);
    let top: i64 = e.store.conn().query_row("SELECT max(seq) FROM app_use WHERE dev = 1", [], |r| r.get(0)).unwrap();
    app_row(&mut e.store, e.user, "after", at(TODAY, 9, 0), at(TODAY, 9, 5)).expect("a new row after the move");
    let newest: i64 = e.store.conn().query_row("SELECT max(seq) FROM app_use WHERE dev = 1", [], |r| r.get(0)).unwrap();
    assert!(newest > top, "a new row has a number above the moved ones ({newest} vs {top})");
    // The config came too.
    assert_eq!(e.store.setting_text(e.user, "ui.theme").unwrap().as_deref(), Some("Light"));
    assert_eq!(e.store.limits(e.user).unwrap().len(), 1);
    assert_eq!(e.store.categories(e.user).unwrap().len(), 1);
    assert_eq!(count(&e.store, "import_log"), 1);
    assert!(!e.dir.join("import-tmp/light.db").exists(), "the private copy is removed");
    // The light folder is as it was: same bytes, no new file.
    assert_eq!(hash_folder(&l.dir).unwrap(), before);
    assert_eq!(std::fs::read_dir(&*l.dir).unwrap().count(), listing);
}

#[test]
fn a_total_that_does_not_match_stops_the_move_and_leaves_this_file_as_it_was() {
    let l = light("light-bad", Make { tamper: true, ..Make::default() });
    let mut e = Env::new("light-bad-to");
    let uuid_before = device_uuid(e.store.conn(), 1);
    let err = e.store.import_user_mode(&l.dir, &params_for_light()).expect_err("the compare refuses");
    let text = err.to_string();
    assert!(text.contains("day totals are not the same"), "{text}");
    // Nothing of the move stays: no row, no total, no log, the device is the old one, the person has the old uuid.
    for table in ["app_use", "screen_seg", "web_use", "sound_use", "focus_session", "day_total", "day_app", "day_site", "import_log"] {
        assert_eq!(count(&e.store, table), 0, "{table} is empty again");
    }
    assert_eq!(device_uuid(e.store.conn(), 1), uuid_before);
    assert!(!e.dir.join("import-tmp/light.db").exists(), "the private copy is removed after a failure too");
}

#[test]
fn a_file_with_history_gets_the_light_device_as_an_earlier_file_of_this_pc() {
    let l = light("light-hist", Make::default());
    let want = l.totals.clone();
    let mut e = Env::new("light-hist-to");
    // This file tracked a little on its own first (the full service ran for a minute before the move).
    app_row(&mut e.store, e.user, "own", at(TODAY, 8, 0), at(TODAY, 8, 10)).unwrap();
    let uuid_own = device_uuid(e.store.conn(), 1);
    let rep = e.store.import_user_mode(&l.dir, &params_for_light()).expect("the move");
    assert!(!rep.device_taken_over);
    assert_eq!(count(&e.store, "device"), 2);
    let (flags_of_new, uuid_new): (i64, Vec<u8>) =
        e.store.conn().query_row("SELECT flags, uuid FROM device WHERE dev = 2", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(flags_of_new, 2, "bit 2: an earlier file of this PC");
    assert_ne!(uuid_new, uuid_own);
    assert_eq!(device_uuid(e.store.conn(), 1), uuid_own, "the device of this file stays");
    // The moved days are the light device's rows and match; the row that this file tracked is still there.
    let moved: Totals = totals_of(&e.store.new_reader().unwrap(), e.user);
    let dev2: Vec<_> = e.store.day_totals(e.user, 0, i64::MAX).unwrap().into_iter().filter(|t| t.dev == 2).collect();
    assert_eq!(dev2.len(), want.len());
    for (a, b) in dev2.iter().zip(want.iter()) {
        assert_eq!((a.day, a.screen_ms, a.imp_ms, a.segs, a.app_ms, a.web_ms, a.listen_ms, a.harm_ms, a.focus_n, a.focus_ms), *b);
    }
    assert!(moved.len() > want.len(), "the day of the own row is in the totals too");
    assert!(e.store.new_reader().unwrap().totals_mismatches().unwrap().is_empty());
}

#[test]
fn an_open_row_stays_behind_and_a_second_run_changes_nothing() {
    let l = light("light-open", Make { open_row: true, ..Make::default() });
    let want = l.totals.clone();
    let mut e = Env::new("light-open-to");
    let rep = e.store.import_user_mode(&l.dir, &params_for_light()).expect("the move");
    assert_eq!(rep.open_skipped, 1, "the row that was open is not carried");
    assert_eq!(count(&e.store, "app_use WHERE flags & 1 = 1"), 0);
    let rows = rep.rows;
    let again = e.store.import_user_mode(&l.dir, &params_for_light()).expect("the same move again");
    assert_eq!(again.rows, 0, "no row is written twice");
    assert_eq!(again.already_there, rows);
    assert_eq!(totals_of(&e.store.new_reader().unwrap(), e.user), want);
    assert_eq!(count(&e.store, "device"), 1);
}

#[test]
fn a_folder_with_no_data_file_or_a_wrong_key_is_refused_before_anything_is_written() {
    let mut e = Env::new("light-none");
    let empty = TestDir::new("light-empty");
    let err = e.store.import_user_mode(&empty, &params_for_light()).expect_err("no file").to_string();
    assert!(err.contains("no data file"), "{err}");
    let l = light("light-key", Make::default());
    std::fs::write(l.dir.join("pulse.key"), [0u8; 40]).unwrap();
    std::fs::write(l.dir.join("pulse.key.bak"), [0u8; 40]).unwrap();
    assert!(e.store.import_user_mode(&l.dir, &params_for_light()).is_err(), "damaged key files");
    assert_eq!(count(&e.store, "app_use"), 0);
}
