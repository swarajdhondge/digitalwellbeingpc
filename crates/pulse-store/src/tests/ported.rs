//! The 24 tests of the 2.x checklist (spec/checklist.md) that an earlier step ports: `DatabaseServiceTests` (rows 135 to
//! 146), the settings tests of `SettingsServiceTests` that live in the data file (rows 197 to 209) and the store
//! side of `WebsiteUsageServiceTests` (rows 234 to 237). Each test keeps the expected values of the 2.x test; the
//! old name is in the comment. Where Pulse 3 stores a number in milliseconds and 2.x stored seconds, the value is
//! the same time (999 seconds is 999,000 ms).

use super::*;
use rusqlite::Connection;
use std::sync::Arc;

fn local_day_of(year: i64, month: u32, day: u32) -> i64 {
    days_from_civil(year, month, day)
}

/// `CanInsertAndRetrieveSession`: insert and read back one row. 2.x wrote a `ScreenTimePeriod` of 999 seconds for
/// the date 9999-12-31 and read it back. Pulse 3 writes a 999 s screen stretch for that day; the day total holds it.
#[test]
fn can_insert_and_retrieve_session() {
    let mut env = Env::new("p135");
    let user = env.user;
    let day = local_day_of(9999, 12, 31);
    screen_row(&mut env.store, user, at(day, 13, 23), at(day, 13, 23) + 999_000).unwrap();
    let saved = env.store.day_totals(user, day, day).unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].screen_ms, 999 * 1000);
    // cleanup, as the 2.x test does
    env.store.delete_range(user, day, day, &when(TODAY)).unwrap();
    assert!(env.store.day_totals(user, day, day).unwrap().is_empty());
}

/// `DataFileVersion_NewFileGetsCurrent_HigherNumberIsKept`: a new file gets the current number; a stored higher
/// number stays and its data is kept. 2.x wrote 5 and reopened. Pulse 3 refuses to open a higher number and does
/// not touch the file: the number is still 5 and the 42 seconds are still there.
#[test]
fn data_file_version_new_file_gets_current_higher_number_is_kept() {
    let mut env = Env::new("p136");
    let user = env.user;
    assert_eq!(env.store.format_version().unwrap(), FORMAT_VERSION);
    let day = local_day_of(2026, 1, 1);
    screen_row(&mut env.store, user, at(day, 13, 0), at(day, 13, 0) + 42_000).unwrap();
    let Env { dir, store, .. } = env;
    store.close().unwrap();
    {
        let c = Connection::open(dir.join(DB_NAME)).unwrap();
        crate::store::apply_key(&c, &TEST_KEY).unwrap();
        c.execute_batch("PRAGMA user_version = 5").unwrap();
    }
    let hash = fnv(&dir.join(DB_NAME));
    assert!(matches!(Store::open(&dir, &params()), Err(StoreError::NewerFormat { found: 5, .. })));
    assert_eq!(hash, fnv(&dir.join(DB_NAME)));
    let c = Connection::open(dir.join(DB_NAME)).unwrap();
    crate::store::apply_key(&c, &TEST_KEY).unwrap();
    assert_eq!(c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0)).unwrap(), 5);
    assert_eq!(c.query_row("SELECT screen_ms FROM day_total", [], |r| r.get::<_, i64>(0)).unwrap(), 42_000);
}

/// `GetDatabaseFileSize_ReturnsPositiveValue`: the file exists and has a size.
#[test]
fn get_database_file_size_returns_positive_value() {
    let env = Env::new("p137");
    let size = env.store.data_file_size().unwrap();
    assert!(size > 0, "DB file size should be positive, got {size}");
}

/// `ConcurrentReads_DoNotThrow`: parallel reads are safe. Ten threads each open a read connection and read.
#[test]
fn concurrent_reads_do_not_throw() {
    let mut env = Env::new("p138");
    let user = env.user;
    app_row(&mut env.store, user, "chrome", at(TODAY, 9, 0), at(TODAY, 9, 5)).unwrap();
    let dir = Arc::new(env.dir.to_path_buf());
    let handles: Vec<_> = (0..10)
        .map(|_| {
            let dir = Arc::clone(&dir);
            std::thread::spawn(move || -> Result<usize> {
                let r = Reader::open_with_key(&dir, &TEST_KEY)?;
                let periods = r.day_totals(user, 0, i64::MAX)?;
                Ok(periods.len())
            })
        })
        .collect();
    let mut exceptions = Vec::new();
    for h in handles {
        match h.join() {
            Ok(Ok(n)) => assert_eq!(n, 1),
            Ok(Err(e)) => exceptions.push(e.to_string()),
            Err(_) => exceptions.push("a reader thread panicked".to_string()),
        }
    }
    assert!(exceptions.is_empty(), "{exceptions:?}");
}

/// `SaveAppUsageSession_RejectsReversedInterval`: an app row with end before start is not saved.
#[test]
fn save_app_usage_session_rejects_reversed_interval() {
    let mut env = Env::new("p139");
    let user = env.user;
    let now = at(TODAY, 12, 0);
    let e = app_row(&mut env.store, user, "x", now, now - 5 * MIN);
    assert!(matches!(e, Err(StoreError::ReversedInterval { .. })), "{e:?}");
    assert!(env.store.rows_for_day(UsageTable::AppUse, user, TODAY).unwrap().is_empty());
}

/// `SaveAppUsageSession_RejectsDurationOver24h`: an app row longer than 24 h is not saved.
#[test]
fn save_app_usage_session_rejects_duration_over_24h() {
    let mut env = Env::new("p140");
    let user = env.user;
    let now = at(TODAY, 12, 0);
    let e = app_row(&mut env.store, user, "x", now - 25 * HOUR, now);
    assert!(matches!(e, Err(StoreError::TooLong { .. })), "{e:?}");
    assert!(env.store.rows_for_range(UsageTable::AppUse, user, TODAY - 2, TODAY).unwrap().is_empty());
}

/// `SaveAppUsageSession_AcceptsValidInterval`: a valid app row is saved.
#[test]
fn save_app_usage_session_accepts_valid_interval() {
    let mut env = Env::new("p141");
    let user = env.user;
    let now = at(TODAY, 12, 0);
    app_row(&mut env.store, user, "x", now - 40 * MIN, now - 38 * MIN).unwrap();
    assert_eq!(env.store.rows_for_day(UsageTable::AppUse, user, TODAY).unwrap().len(), 1);
}

/// `GetAppUsageSessionsForRange_FiltersPreexistingCorruptRows`: reversed rows already in the file are hidden from
/// reads. In format 2 the file cannot hold such a row (a CHECK of the table refuses it, data-format 3.4), so the
/// row is refused at the write even when the checks of the store are bypassed, and no read can return it.
#[test]
fn get_app_usage_sessions_for_range_filters_preexisting_corrupt_rows() {
    let mut env = Env::new("p142");
    let user = env.user;
    let now = at(TODAY, 12, 0);
    let app = env.store.app_id("bad", "bad", "C:\\bad.exe").unwrap();
    // bypass the store's own validation and write straight into the table
    let bypass = env.store.reader.conn.execute(
        "INSERT INTO app_use(dev, seq, user_id, app_id, day, start_ms, end_ms, off_min, flags) VALUES (1, 900, ?1, ?2, ?3, ?4, ?5, 0, 0)",
        rusqlite::params![user, app, TODAY, now, now - 10 * MIN],
    );
    assert!(bypass.is_err(), "the table must refuse a reversed row");
    let range = env.store.rows_for_range(UsageTable::AppUse, user, TODAY, TODAY).unwrap();
    assert!(!range.iter().any(|s| s.app_name.as_deref() == Some("bad")));
}

/// `SaveSoundSession_RejectsReversedInterval`: a sound row with end before start is not saved.
#[test]
fn save_sound_session_rejects_reversed_interval() {
    let mut env = Env::new("p143");
    let user = env.user;
    let now = at(TODAY, 12, 0);
    let audio = env.store.audio_id("Speakers", 4).unwrap();
    let e = env.store.transaction(|t| {
        t.save_closed_row(
            &NewRow { user, start_ms: now, off_min: 0, detail: NewDetail::Sound { audio_id: audio } },
            now - MIN,
            0,
            None,
            None,
        )
    });
    assert!(matches!(e, Err(StoreError::ReversedInterval { .. })), "{e:?}");
    assert!(env.store.rows_for_day(UsageTable::SoundUse, user, TODAY).unwrap().is_empty());
}

/// `SaveScreenTimeSession_RejectsNegativeOrHugeDuration`: a screen row with a duration outside 0 to 86400 s is not
/// saved. A duration of -5 s is an end 5 s before the start; 90000 s is more than 24 h.
#[test]
fn save_screen_time_session_rejects_negative_or_huge_duration() {
    let mut env = Env::new("p144");
    let user = env.user;
    let start = at(TODAY, 12, 0);
    let a = screen_row(&mut env.store, user, start, start - 5_000);
    let b = screen_row(&mut env.store, user, start, start + 90_000_000);
    assert!(matches!(a, Err(StoreError::ReversedInterval { .. })), "{a:?}");
    assert!(matches!(b, Err(StoreError::TooLong { .. })), "{b:?}");
    assert!(env.store.rows_for_day(UsageTable::ScreenSeg, user, TODAY).unwrap().is_empty());
    assert!(env.store.day_totals(user, TODAY, TODAY).unwrap().is_empty());
}

/// `PurgeDataOlderThan_RemovesOldRows_KeepsRecent`: the retention purge removes old rows and keeps recent ones.
/// 2.x purged with `now.AddMonths(-12)`; Pulse 3 runs retention with the default `retention.months` of 12.
#[test]
fn purge_data_older_than_removes_old_rows_keeps_recent() {
    let mut env = Env::new("p145");
    let user = env.user;
    let today = TODAY;
    let two_years_ago = local_day_of(2024, 12, 13);
    let yesterday = today - 1;
    app_row(&mut env.store, user, "old", at(two_years_ago, 12, 0), at(two_years_ago, 12, 5)).unwrap();
    app_row(&mut env.store, user, "recent", at(yesterday, 12, 0), at(yesterday, 12, 5)).unwrap();
    env.store.transaction(|t| t.add_imported_screen_ms(user, two_years_ago, 100_000)).unwrap();
    env.store.transaction(|t| t.add_imported_screen_ms(user, yesterday, 200_000)).unwrap();
    assert_eq!(env.store.setting_int(user, "retention.months").unwrap(), Some(12));

    env.store.run_retention(&when(today)).unwrap();

    let apps = env.store.rows_for_range(UsageTable::AppUse, user, two_years_ago - 365, today).unwrap();
    assert!(!apps.iter().any(|a| a.app_key.as_deref() == Some("old")));
    assert!(apps.iter().any(|a| a.app_key.as_deref() == Some("recent")));
    let periods = env.store.day_totals(user, two_years_ago - 365, today).unwrap();
    assert!(!periods.iter().any(|p| p.day == two_years_ago));
    assert!(periods.iter().any(|p| p.day == yesterday && p.screen_ms == 200_000));
}

/// `DeleteDataInRange_RemovesOnlyRowsInRange`: delete range removes only rows of the chosen days.
#[test]
fn delete_data_in_range_removes_only_rows_in_range() {
    let mut env = Env::new("p146");
    let user = env.user;
    let in_range = local_day_of(2025, 3, 10);
    let outside = local_day_of(2025, 4, 1);
    app_row(&mut env.store, user, "in", at(in_range, 9, 0), at(in_range, 9, 10)).unwrap();
    app_row(&mut env.store, user, "out", at(outside, 9, 0), at(outside, 9, 10)).unwrap();

    env.store.delete_range(user, local_day_of(2025, 3, 1), local_day_of(2025, 3, 31), &when(TODAY)).unwrap();

    let all = env
        .store
        .rows_for_range(UsageTable::AppUse, user, local_day_of(2025, 1, 1), local_day_of(2025, 12, 31))
        .unwrap();
    assert!(!all.iter().any(|x| x.app_key.as_deref() == Some("in")));
    assert!(all.iter().any(|x| x.app_key.as_deref() == Some("out")));
}

/// `LoadHarmfulThreshold_ReturnsReasonableValue`: the default harmful level is a sane dB value.
#[test]
fn load_harmful_threshold_returns_reasonable_value() {
    let env = Env::new("p197");
    let threshold = env.store.setting_real(env.user, "hearing.threshold_db").unwrap().unwrap();
    assert!(
        threshold > 0.0 && threshold <= 120.0,
        "Harmful threshold {threshold} should be in a reasonable range (0-120 dB)"
    );
}

/// `SaveAndLoadBreakReminderInterval_RoundTrips`: the break interval round-trips.
#[test]
fn save_and_load_break_reminder_interval_round_trips() {
    let mut env = Env::new("p198");
    let user = env.user;
    let original = env.store.setting_int(user, "rule.break.interval_min").unwrap().unwrap();
    assert_eq!(original, 20);
    env.store.set_setting(user, "rule.break.interval_min", Some(SettingValue::Int(45)), NOW).unwrap();
    assert_eq!(env.store.setting_int(user, "rule.break.interval_min").unwrap(), Some(45));
    env.store.set_setting(user, "rule.break.interval_min", Some(SettingValue::Int(original)), NOW).unwrap();
    assert_eq!(env.store.setting_int(user, "rule.break.interval_min").unwrap(), Some(original));
}

/// `SaveAndLoadWindDownSettings_RoundTrips`: the wind-down values round-trip.
#[test]
fn save_and_load_wind_down_settings_round_trips() {
    let mut env = Env::new("p201");
    let user = env.user;
    let set = |s: &mut Store, k: &str, v: i64| s.set_setting(user, k, Some(SettingValue::Int(v)), NOW).unwrap();
    set(&mut env.store, "rule.winddown.enabled", 1);
    set(&mut env.store, "rule.winddown.start_hour", 22);
    set(&mut env.store, "rule.winddown.start_minute", 30);
    set(&mut env.store, "rule.winddown.end_hour", 6);
    set(&mut env.store, "rule.winddown.end_minute", 0);

    let get = |s: &Store, k: &str| s.setting_int(user, k).unwrap().unwrap();
    assert_eq!(get(&env.store, "rule.winddown.enabled"), 1);
    assert_eq!(get(&env.store, "rule.winddown.start_hour"), 22);
    assert_eq!(get(&env.store, "rule.winddown.start_minute"), 30);
    assert_eq!(get(&env.store, "rule.winddown.end_hour"), 6);
    assert_eq!(get(&env.store, "rule.winddown.end_minute"), 0);

    set(&mut env.store, "rule.winddown.enabled", 0);
    assert_eq!(get(&env.store, "rule.winddown.enabled"), 0);
}

/// `SaveAndLoadBreakReminderEnabled_RoundTrips`: the break reminder flag round-trips.
#[test]
fn save_and_load_break_reminder_enabled_round_trips() {
    let mut env = Env::new("p202");
    let user = env.user;
    env.store.set_setting(user, "rule.break.enabled", Some(SettingValue::Int(1)), NOW).unwrap();
    assert_eq!(env.store.setting_int(user, "rule.break.enabled").unwrap(), Some(1));
    env.store.set_setting(user, "rule.break.enabled", Some(SettingValue::Int(0)), NOW).unwrap();
    assert_eq!(env.store.setting_int(user, "rule.break.enabled").unwrap(), Some(0));
}

/// `PersistenceSurvivesNewInstance`: a new instance reads what was saved. A new `Store` on the same folder.
#[test]
fn persistence_survives_new_instance() {
    let mut env = Env::new("p206");
    let user = env.user;
    env.store.set_setting(user, "ui.first_run_done", Some(SettingValue::Int(1)), NOW).unwrap();
    let env2 = env.restart();
    assert_eq!(
        env2.store.setting_int(user, "ui.first_run_done").unwrap(),
        Some(1),
        "FirstRunCompleted should persist across instances"
    );
    // also after a crash (no clean stop): the WAL keeps the commit
    let mut env2 = env2;
    env2.store.set_setting(user, "ui.close_to_tray", Some(SettingValue::Int(0)), NOW).unwrap();
    let env3 = env2.crash();
    assert_eq!(env3.store.setting_int(user, "ui.close_to_tray").unwrap(), Some(0));
}

/// `SaveAndLoadDeviceTypeOverride_RoundTrips`: the device type override round-trips.
#[test]
fn save_and_load_device_type_override_round_trips() {
    let mut env = Env::new("p207");
    let user = env.user;
    env.store.set_setting(user, "hearing.device_type", Some(SettingValue::Text("Headphones".into())), NOW).unwrap();
    assert_eq!(env.store.setting_text(user, "hearing.device_type").unwrap().as_deref(), Some("Headphones"));
    // restore to auto-detect
    env.store.set_setting(user, "hearing.device_type", None, NOW).unwrap();
    assert_eq!(env.store.setting_text(user, "hearing.device_type").unwrap(), None);
    // the row stays, with the time and the device of the change
    let row = env.store.setting_row(user, "hearing.device_type").unwrap().unwrap();
    assert_eq!((row.value, row.changed_ms, row.changed_dev), (None, NOW, 1));
}

/// `SaveDeviceTypeOverride_EmptyString_LoadsAsNull`: an empty override reads back as null.
#[test]
fn save_device_type_override_empty_string_loads_as_null() {
    let mut env = Env::new("p208");
    let user = env.user;
    env.store.set_setting(user, "hearing.device_type", Some(SettingValue::Text(String::new())), NOW).unwrap();
    assert_eq!(env.store.setting_text(user, "hearing.device_type").unwrap(), None);
}

/// `RetentionMonths_DefaultsTo12_AndRoundTrips`: retention defaults to 12 months and a set value persists
/// (read by a new instance).
#[test]
fn retention_months_defaults_to_12_and_round_trips() {
    let mut env = Env::new("p209");
    let user = env.user;
    assert_eq!(env.store.setting_int(user, "retention.months").unwrap(), Some(12));
    env.store.set_setting(user, "retention.months", Some(SettingValue::Int(6)), NOW).unwrap();
    let mut env = env.restart();
    assert_eq!(env.store.setting_int(user, "retention.months").unwrap(), Some(6));
    env.store.set_setting(user, "retention.months", Some(SettingValue::Int(12)), NOW).unwrap(); // restore default
    assert_eq!(env.store.setting_int(user, "retention.months").unwrap(), Some(12));
}

fn web_row(s: &mut Store, user: i64, browser: &str, host: &str, start: i64, end: i64) -> Result<RowRef> {
    let app = s.app_id(browser, browser, "")?;
    let site = s.site_id(host)?;
    s.transaction(|t| {
        t.save_closed_row(
            &NewRow { user, start_ms: start, off_min: 0, detail: NewDetail::Web { app_id: app, site_id: site } },
            end,
            0,
            None,
            None,
        )
    })
}

/// `SaveWebsiteUsageSession_ThenGetForDate_RoundTrips`: a website session saved can be read back for its day.
#[test]
fn save_website_usage_session_then_get_for_date_round_trips() {
    let mut env = Env::new("p234");
    let user = env.user;
    web_row(&mut env.store, user, "chrome", "youtube.com", at(TODAY, 10, 0), at(TODAY, 10, 5)).unwrap();
    let sessions = env.store.rows_for_day(UsageTable::WebUse, user, TODAY).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].site_host.as_deref(), Some("youtube.com"));
    assert_eq!(sessions[0].app_key.as_deref(), Some("chrome"));
    let sites = env.store.day_sites(user, TODAY, TODAY).unwrap();
    assert_eq!((sites.len(), sites[0].host.as_str(), sites[0].ms), (1, "youtube.com", 5 * MIN));
}

/// `SaveWebsiteUsageSession_InvertedInterval_IsRejected`: a website session with end before start is not saved.
#[test]
fn save_website_usage_session_inverted_interval_is_rejected() {
    let mut env = Env::new("p235");
    let user = env.user;
    let e = web_row(&mut env.store, user, "chrome", "bad.example", at(TODAY, 10, 0), at(TODAY, 9, 0));
    assert!(matches!(e, Err(StoreError::ReversedInterval { .. })), "{e:?}");
    assert!(env.store.rows_for_day(UsageTable::WebUse, user, TODAY).unwrap().is_empty());
}

/// `GetWebsiteUsageSessionsForDate_OnlyReturnsMatchingDay`: reading a day returns only that day's website rows.
#[test]
fn get_website_usage_sessions_for_date_only_returns_matching_day() {
    let mut env = Env::new("p236");
    let user = env.user;
    web_row(&mut env.store, user, "msedge", "today.example", at(TODAY, 1, 0), at(TODAY, 1, 1)).unwrap();
    web_row(&mut env.store, user, "msedge", "yesterday.example", at(TODAY - 1, 1, 0), at(TODAY - 1, 1, 1)).unwrap();
    let today_sessions = env.store.rows_for_day(UsageTable::WebUse, user, TODAY).unwrap();
    assert_eq!(today_sessions.len(), 1);
    assert_eq!(today_sessions[0].site_host.as_deref(), Some("today.example"));
}

/// `DeleteAllData_RemovesWebsiteUsageSessions`: delete all data also removes website rows.
#[test]
fn delete_all_data_removes_website_usage_sessions() {
    let mut env = Env::new("p237");
    let user = env.user;
    web_row(&mut env.store, user, "chrome", "erase.example", at(TODAY, 1, 0), at(TODAY, 1, 1)).unwrap();
    env.store.delete_all(user, &when(TODAY)).unwrap();
    assert!(env.store.rows_for_day(UsageTable::WebUse, user, TODAY).unwrap().is_empty());
    assert!(env.store.day_sites(user, TODAY, TODAY).unwrap().is_empty());
}
