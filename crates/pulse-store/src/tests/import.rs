//! Tests of the import of a 2.x data folder. The old files are built here with the table layout that
//! sqlite-net makes (`Orm.SqlType`, data-format 6.2) and the rows of the 2.x `FixtureSeeder` (a believable two weeks:
//! ten apps, listening sessions, focus sessions, a day row and a segment for each block, first-run `settings.json`).
//! Every test that imports checks that every file of the old folder has the same SHA-256 before and after.

use std::fs;
use std::path::Path;

use rusqlite::Connection;

use super::*;
use crate::import::{
    ImportParams, ImportSource, LABEL_DIGITAL_WELLBEING, LABEL_PULSE, find_sources, hash_folder, sha256_hex,
    time::berlin_2026,
};

const TICKS_1970: i64 = 621_355_968_000_000_000;

/// The.NET tick count of a wall clock time.
pub(super) fn tk(y: i64, mo: u32, d: u32, h: i64, mi: i64, s: i64) -> i64 {
    (days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + s) * 10_000_000 + TICKS_1970
}

const SCHEMA: &str = r#"
create table "AppUsageSession"("Id" integer primary key autoincrement not null, "AppName" varchar, "ExecutablePath" varchar, "WindowTitle" varchar, "StartTime" bigint, "EndTime" bigint);
create table "ScreenTimePeriod"("Id" integer primary key autoincrement not null, "SessionDate" varchar, "SessionStartTime" varchar, "LastRecordedTime" varchar, "AccumulatedActiveSeconds" integer);
create table "ScreenTimeSession"("Id" integer primary key autoincrement not null, "SessionDate" varchar, "StartTime" bigint, "DurationSeconds" integer);
create table "SoundUsageSession"("Id" integer primary key autoincrement not null, "StartTime" bigint, "EndTime" bigint, "AvgVolume" float, "EstimatedMaxSPL" float, "DeviceName" varchar, "DeviceType" varchar, "WasHarmful" integer, "HarmfulDuration" bigint, "ActualListeningDuration" bigint);
create table "UserSettings"("Key" varchar primary key not null, "Value" varchar);
create table "FocusSession"("Id" integer primary key autoincrement not null, "StartTime" bigint, "EndTime" bigint, "PlannedDurationMinutes" integer, "EnforcementLevel" integer, "Completed" integer, "DistractionWarnings" integer, "DistractionOverrides" integer, "SessionDate" varchar, "LastSeenUtc" bigint);
create table "AppCategory"("Id" integer primary key autoincrement not null, "AppIdentifier" varchar, "AppName" varchar, "ExecutablePath" varchar, "Category" integer, "Source" integer, "LastUpdated" bigint);
create table "AppLimit"("Id" integer primary key autoincrement not null, "AppIdentifier" varchar, "AppName" varchar, "ExecutablePath" varchar, "IsEnabled" integer, "DailyLimitMinutes" integer, "ScheduleEnabled" integer, "ScheduleStartHour" integer, "ScheduleStartMinute" integer, "ScheduleEndHour" integer, "ScheduleEndMinute" integer, "EnforcementLevel" integer, "RemindEveryMinutes" integer, "LastUpdated" bigint);
create table "WebsiteUsageSession"("Id" integer primary key autoincrement not null, "BrowserProcessName" varchar, "Hostname" varchar, "StartTime" bigint, "EndTime" bigint);
create table "TrackerHeartbeat"("TrackerName" varchar primary key not null, "LastSeenUtc" bigint, "TickCount" integer, "LastError" varchar);
create index "idx_appusage_start" on "AppUsageSession"("StartTime");
"#;

/// A 2.x data folder under construction. The connection is closed (so no side file is left) by `finish`.
pub(super) struct Old {
    pub(super) dir: TestDir,
    pub(super) conn: Connection,
}

impl Old {
    pub(super) fn new(name: &str) -> Old {
        let dir = TestDir::new(name);
        let conn = Connection::open(dir.join("digital_wellbeing.db")).expect("make the old file");
        conn.execute_batch(SCHEMA).expect("make the old tables");
        conn.execute_batch("PRAGMA user_version = 1").expect("set the old version");
        Old { dir, conn }
    }

    pub(super) fn finish(self) -> TestDir {
        let Old { dir, conn } = self;
        conn.close().map_err(|(_, e)| e).expect("close the old file");
        dir
    }

    pub(super) fn app(&self, name: &str, path: &str, title: Option<&str>, s: i64, e: i64) {
        self.conn
            .execute(
                r#"INSERT INTO AppUsageSession(AppName, ExecutablePath, WindowTitle, StartTime, EndTime) VALUES (?1,?2,?3,?4,?5)"#,
                rusqlite::params![name, path, title, s, e],
            )
            .expect("add an app row");
    }
    pub(super) fn period(&self, date: &str, secs: i64) {
        self.conn
            .execute(
                r#"INSERT INTO ScreenTimePeriod(SessionDate, SessionStartTime, LastRecordedTime, AccumulatedActiveSeconds) VALUES (?1,'08:00:00','22:00:00',?2)"#,
                rusqlite::params![date, secs],
            )
            .expect("add a day row");
    }
    pub(super) fn seg(&self, date: &str, start: i64, dur: i64) {
        self.conn
            .execute(
                r#"INSERT INTO ScreenTimeSession(SessionDate, StartTime, DurationSeconds) VALUES (?1,?2,?3)"#,
                rusqlite::params![date, start, dur],
            )
            .expect("add a segment");
    }
    #[allow(clippy::too_many_arguments)]
    fn sound(&self, s: i64, e: i64, vol: f64, spl: f64, dev: &str, ty: &str, harmful: bool, harm: i64, listen: i64) {
        self.conn
            .execute(
                r#"INSERT INTO SoundUsageSession(StartTime, EndTime, AvgVolume, EstimatedMaxSPL, DeviceName, DeviceType, WasHarmful, HarmfulDuration, ActualListeningDuration) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)"#,
                rusqlite::params![s, e, vol, spl, dev, ty, harmful as i64, harm, listen],
            )
            .expect("add a sound row");
    }
    #[allow(clippy::too_many_arguments)]
    fn focus(&self, s: i64, e: Option<i64>, planned: i64, level: i64, done: bool, w: i64, o: i64, date: &str, seen: i64) {
        self.conn
            .execute(
                r#"INSERT INTO FocusSession(StartTime, EndTime, PlannedDurationMinutes, EnforcementLevel, Completed, DistractionWarnings, DistractionOverrides, SessionDate, LastSeenUtc) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)"#,
                rusqlite::params![s, e, planned, level, done as i64, w, o, date, seen],
            )
            .expect("add a focus row");
    }
    fn cat(&self, ident: &str, name: &str, path: &str, cat: i64, src: i64, updated: i64) {
        self.conn
            .execute(
                r#"INSERT INTO AppCategory(AppIdentifier, AppName, ExecutablePath, Category, Source, LastUpdated) VALUES (?1,?2,?3,?4,?5,?6)"#,
                rusqlite::params![ident, name, path, cat, src, updated],
            )
            .expect("add a category");
    }
    #[allow(clippy::too_many_arguments)]
    fn limit(&self, ident: &str, name: &str, path: &str, enabled: bool, daily: i64, level: i64, remind: Option<i64>, updated: i64) {
        self.conn
            .execute(
                r#"INSERT INTO AppLimit(AppIdentifier, AppName, ExecutablePath, IsEnabled, DailyLimitMinutes, ScheduleEnabled, ScheduleStartHour, ScheduleStartMinute, ScheduleEndHour, ScheduleEndMinute, EnforcementLevel, RemindEveryMinutes, LastUpdated) VALUES (?1,?2,?3,?4,?5,1,9,30,17,45,?6,?7,?8)"#,
                rusqlite::params![ident, name, path, enabled as i64, daily, level, remind, updated],
            )
            .expect("add a limit");
    }
    fn web(&self, browser: &str, host: &str, s: i64, e: i64) {
        self.conn
            .execute(
                r#"INSERT INTO WebsiteUsageSession(BrowserProcessName, Hostname, StartTime, EndTime) VALUES (?1,?2,?3,?4)"#,
                rusqlite::params![browser, host, s, e],
            )
            .expect("add a website row");
    }
    fn setting(&self, k: &str, v: &str) {
        self.conn
            .execute(r#"INSERT OR REPLACE INTO UserSettings(Key, Value) VALUES (?1,?2)"#, rusqlite::params![k, v])
            .expect("add a setting");
    }
    fn beat(&self, name: &str) {
        self.conn
            .execute(
                r#"INSERT INTO TrackerHeartbeat(TrackerName, LastSeenUtc, TickCount, LastError) VALUES (?1,?2,7,NULL)"#,
                rusqlite::params![name, tk(2026, 12, 12, 13, 0, 0)],
            )
            .expect("add a heartbeat");
    }
    fn count(&self, table: &str) -> i64 {
        self.conn.query_row(&format!(r#"SELECT count(*) FROM "{table}""#), [], |r| r.get(0)).expect("count")
    }

    /// The rows of the 2.x `FixtureSeeder` (tools/FixtureSeeder/Program.cs), with a fixed random sequence: 14 days up to
    /// 2026-12-12, ten apps, a segment and maybe a listening row for each block, a day row, focus sessions.
    pub(super) fn seed_fixture(&self) {
        struct Def(&'static str, &'static str, &'static str, i64, i64);
        let apps = [
            Def("Visual Studio Code", "Code.exe", r"C:\Program Files\Microsoft VS Code\Code.exe", 1, 6),
            Def("Google Chrome", "chrome.exe", r"C:\Program Files\Google\Chrome\Application\chrome.exe", 0, 5),
            Def("Microsoft Teams", "Teams.exe", r"C:\Users\Alex\AppData\Local\Microsoft\Teams\Teams.exe", 1, 3),
            Def("Slack", "slack.exe", r"C:\Users\Alex\AppData\Local\slack\slack.exe", 1, 2),
            Def("Notion", "Notion.exe", r"C:\Users\Alex\AppData\Local\Programs\Notion\Notion.exe", 1, 2),
            Def("Figma", "Figma.exe", r"C:\Users\Alex\AppData\Local\Figma\Figma.exe", 1, 2),
            Def("Spotify", "Spotify.exe", r"C:\Users\Alex\AppData\Roaming\Spotify\Spotify.exe", 2, 3),
            Def("Discord", "Discord.exe", r"C:\Users\Alex\AppData\Local\Discord\app-1.0\Discord.exe", 2, 2),
            Def("Steam", "steam.exe", r"C:\Program Files (x86)\Steam\steam.exe", 2, 2),
            Def("VLC media player", "vlc.exe", r"C:\Program Files\VideoLAN\VLC\vlc.exe", 2, 1),
        ];
        let devices = [("Sony WH-1000XM4", "Headphones"), ("Realtek High Definition Audio", "Speakers"), ("Galaxy Buds Pro", "Earphones")];
        let updated = tk(2026, 12, 12, 8, 0, 0);
        for a in &apps {
            self.cat(a.1, a.0, a.2, a.3, 0, updated);
        }
        let mut seed: u64 = 20_260_705;
        let mut next = |n: u64| -> u64 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) % n
        };
        let total_w: u64 = apps.iter().map(|a| a.4 as u64).sum();
        for back in (0..=13i64).rev() {
            let day = days_from_civil(2026, 12, 12) - back;
            let date = day_text(day);
            let weekend = matches!((day + 4).rem_euclid(7), 0 | 6);
            let target_min = if weekend { 150 } else { 320 } + next(100) as i64 - 40;
            let mut cursor = (day * 86_400 + if weekend { 10 } else { 8 } * 3600 + next(45) as i64 * 60) * 10_000_000 + TICKS_1970;
            let day_end = (day * 86_400 + 22 * 3600) * 10_000_000 + TICKS_1970;
            let mut acc = 0i64;
            while cursor < day_end && acc < target_min * 60 {
                let mut pick = next(total_w);
                let app = apps
                    .iter()
                    .find(|a| {
                        if pick < a.4 as u64 {
                            true
                        } else {
                            pick -= a.4 as u64;
                            false
                        }
                    })
                    .unwrap_or(&apps[0]);
                let block_min = 8 + next(47) as i64;
                let start = cursor;
                let end = (start + block_min * 60 * 10_000_000).min(day_end);
                let secs = (end - start) / 10_000_000;
                if secs < 60 {
                    break;
                }
                self.app(app.0, app.2, Some("A window title"), start, end);
                self.seg(&date, start, secs);
                acc += secs;
                if next(100) < 35 {
                    let dev = devices[next(3) as usize];
                    let listen = secs * 7 / 10;
                    let harmful = next(2) == 0;
                    self.sound(start, end, 0.5, 75.5, dev.0, dev.1, harmful, if harmful { secs * 3 / 10 * 10_000_000 } else { 0 }, listen * 10_000_000);
                }
                cursor = end + (2 + next(16) as i64) * 60 * 10_000_000;
            }
            self.period(&date, acc);
            for f in 0..(if weekend { next(2) } else { 1 + next(3) }) {
                let planned = [25, 45, 60, 90][next(4) as usize];
                let fs = (day * 86_400 + (9 + f as i64 * 3) * 3600 + next(40) as i64 * 60) * 10_000_000 + TICKS_1970;
                let done = next(100) < 75;
                let actual = if done { planned } else { 8 + next(planned as u64 - 8) as i64 };
                self.focus(fs, Some(fs + actual * 60 * 10_000_000), planned, next(2) as i64, done, next(5) as i64, next(2) as i64, &date, fs);
            }
        }
        self.beat("AppUsageTracker");
        self.beat("ScreenTimeTracker");
        self.setting("ScreenTimeGoal", "240");
        self.setting("GoalNotificationsEnabled", "True");
        self.setting("GoalRemindEveryMinutes", "30");
        self.setting("GoalLastReminder", "2026-12-12T14:03:22.1234567+01:00");
        self.limit("discord", "Discord", r"C:\Users\Alex\AppData\Local\Discord\app-1.0\Discord.exe", true, 60, 1, None, updated);
        self.web("chrome", "github.com", tk(2026, 12, 12, 10, 0, 0), tk(2026, 12, 12, 10, 20, 0));
        fs::write(
            self.dir.join("settings.json"),
            r#"{"FirstRunCompleted":true,"Theme":"Dark","LaunchAtStartup":false,"CloseToTray":true,"RetentionMonths":24,"HarmfulThreshold":80,"LastRetentionPurgeDay":739961,"WindowLeft":120.5,"WindowWidth":1100.0,"WindowMaximized":false,"UpdateMode":"Manual","Language":"zh-Hans","HearingDeviceTypeOverride":"","BreakReminder_Enabled":true,"BreakReminder_Interval":15,"WindDown_VisualOpacity":0.3,"Unknown_Key":1}"#,
        )
        .expect("write settings.json");
        fs::write(self.dir.join("theme.json"), r#"{"Mode":"Light"}"#).expect("write theme.json");
    }
}

/// A new store with one person, and the parameters of an import with the table of Europe/Berlin 2026.
fn new_env(name: &str) -> Env {
    Env::new(name)
}

fn berlin() -> impl Fn(i64) -> i32 {
    berlin_2026
}

fn src(label: &'static str, dir: &Path) -> ImportSource {
    ImportSource { label, dir: dir.to_path_buf() }
}

fn run(env: &mut Env, sources: &[ImportSource]) -> crate::import::ImportReport {
    let z = berlin();
    let ip = ImportParams { user: env.user, now_ms: NOW, offset_at: &z };
    env.store.import_2x(sources, &ip).expect("the import")
}

fn counts(r: &crate::import::SourceReport, table: &str) -> (i64, i64, i64, i64, i64) {
    let c = &r.counts[table];
    let g = |k: &str| c[k].as_i64().unwrap_or_else(|| panic!("counts of {table} has no {k}: {}", r.counts));
    (g("read"), g("carried"), g("quarantined"), g("merged"), g("dropped_by_design"))
}

fn assert_balanced(r: &crate::import::SourceReport) {
    for (table, c) in r.counts.as_object().expect("counts is an object") {
        let g = |k: &str| c[k].as_i64().unwrap();
        assert_eq!(
            g("read"),
            g("carried") + g("quarantined") + g("merged") + g("dropped_by_design"),
            "read = carried + quarantined + merged + dropped for {table}: {c}"
        );
    }
}

fn scalar(env: &Env, sql: &str) -> i64 {
    env.store.conn.query_row(sql, [], |r| r.get(0)).expect("a number")
}

fn rows(env: &Env, table: UsageTable, from: i64, to: i64) -> Vec<UsageRow> {
    env.store.rows_for_range(table, env.user, from, to).expect("rows")
}

// ---------------------------------------------------------------------------------------------------------------
// The FixtureSeeder folder

#[test]
fn import_fixture_folder_carries_every_row_and_leaves_the_old_folder_as_it_was() {
    let old = Old::new("old-fixture");
    old.seed_fixture();
    let (n_app, n_seg, n_snd, n_foc, n_cat) =
        (old.count("AppUsageSession"), old.count("ScreenTimeSession"), old.count("SoundUsageSession"), old.count("FocusSession"), old.count("AppCategory"));
    assert!(n_app > 100 && n_snd > 10 && n_foc > 10, "the fixture is believable: {n_app} {n_snd} {n_foc}");
    let periods: Vec<(String, i64)> = {
        let mut st = old.conn.prepare("SELECT SessionDate, AccumulatedActiveSeconds FROM ScreenTimePeriod ORDER BY Id").unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|x| x.unwrap()).collect()
    };
    let olddir = old.finish();
    let before = hash_folder(&olddir).unwrap();
    assert_eq!(before.len(), 3, "the db, settings.json and theme.json: {before:?}");

    let mut env = new_env("new-fixture");
    let report = run(&mut env, &[src(LABEL_PULSE, &olddir)]);
    let r = &report.sources[0];
    assert_eq!(r.result, 1, "nothing is kept aside: {}", r.message);
    assert_balanced(r);
    assert_eq!(counts(r, "AppUsageSession"), (n_app, n_app, 0, 0, 0));
    assert_eq!(counts(r, "ScreenTimeSession"), (n_seg, n_seg, 0, 0, 0));
    assert_eq!(counts(r, "SoundUsageSession"), (n_snd, n_snd, 0, 0, 0));
    assert_eq!(counts(r, "FocusSession"), (n_foc, n_foc, 0, 0, 0));
    assert_eq!(counts(r, "AppCategory"), (n_cat, n_cat, 0, 0, 0));
    assert_eq!(counts(r, "ScreenTimePeriod"), (14, 14, 0, 0, 0));
    assert_eq!(counts(r, "TrackerHeartbeat"), (2, 0, 0, 0, 2), "the two heartbeat rows are dropped by design");
    assert_eq!(counts(r, "UserSettings"), (4, 4, 0, 0, 0));
    assert_eq!(counts(r, "settings.json"), (17, 11, 0, 0, 6), "Theme, three Window keys, the unknown key and the empty override are not carried");
    assert_eq!(counts(r, "theme.json"), (1, 1, 0, 0, 0));
    assert!(r.message.contains(&format!("Imported {n_app} app rows")), "{}", r.message);

    // The old folder: same files, same bytes.
    assert_eq!(hash_folder(&olddir).unwrap(), before, "every file of the old folder has the same SHA-256");

    // The day totals equal the 2.x day rows to the second, and the totals of the rows equal the rows.
    let totals = env.store.day_totals(env.user, 0, 1_000_000).unwrap();
    for (date, secs) in &periods {
        let day = parse_day_text(date).unwrap();
        let t = totals.iter().find(|t| t.day == day).unwrap_or_else(|| panic!("a total for {date}"));
        assert_eq!(t.imp_ms, secs * 1000, "{date}");
        assert_eq!(t.screen_ms, secs * 1000, "{date}: imported segments add nothing to the day total");
    }
    assert_eq!(env.store.totals_mismatches().unwrap(), Vec::<String>::new());
    assert_eq!(totals.iter().map(|t| t.segs).sum::<i64>(), n_seg);

    // Every app row has the flags of a 2.x row; the time is End minus Start of the wall clock.
    let all = rows(&env, UsageTable::AppUse, 0, 1_000_000);
    assert_eq!(all.len() as i64, n_app);
    assert!(all.iter().all(|r| r.flags == flags::IMPORTED | flags::OFFSET_ASSUMED), "typical value 24");
    let sum_old: i64 = {
        let c = old_conn(&olddir);
        c.query_row("SELECT sum(EndTime - StartTime) FROM AppUsageSession", [], |r| r.get::<_, i64>(0)).unwrap() / 10_000
    };
    assert_eq!(all.iter().map(|r| r.duration_ms()).sum::<i64>(), sum_old);
    // The first row of an app gives the name; the path is the path of the last row.
    let code = env.store.app_by_key("code").unwrap().expect("the app code");
    assert_eq!(code.name, "Visual Studio Code");
    assert_eq!(code.path, r"C:\Program Files\Microsoft VS Code\Code.exe");
    assert_eq!(scalar(&env, "SELECT flags FROM app WHERE key = 'code'"), 1, "the name is still the raw 2.x name");
    // Settings, theme, goal and categories landed.
    let u = env.user;
    assert_eq!(env.store.setting_int(u, "ui.first_run_done").unwrap(), Some(1));
    assert_eq!(env.store.setting_int(0, "retention.months").unwrap(), Some(24), "scope M: one row for the PC");
    assert_eq!(env.store.setting_text(0, "update.mode").unwrap().as_deref(), Some("Manual"));
    assert_eq!(env.store.setting_real(u, "hearing.threshold_db").unwrap(), Some(80.0));
    assert_eq!(env.store.setting_int(u, "device.retention.done_day").unwrap(), Some(20_799), "739,961 - 719,162");
    assert_eq!(env.store.setting_text(u, "ui.language").unwrap().as_deref(), Some("zh-Hans"));
    assert_eq!(env.store.setting_text(u, "ui.theme").unwrap().as_deref(), Some("Light"));
    assert_eq!(env.store.setting(u, "hearing.device_type").unwrap(), None, "an empty override is not carried");
    assert_eq!(env.store.setting_int(u, "goal.minutes").unwrap(), Some(240));
    assert_eq!(env.store.setting_int(u, "goal.notify").unwrap(), Some(1));
    assert_eq!(env.store.setting_int(u, "goal.remind_every_min").unwrap(), Some(30));
    assert_eq!(env.store.setting_int(u, "device.goal.last_reminder_ms").unwrap(), Some(tk_ms(2026, 12, 12, 13, 3, 22) + 123), "the exact UTC moment");
    assert_eq!(env.store.categories(u).unwrap().len() as i64, n_cat);
    assert_eq!(env.store.limits(u).unwrap().len(), 1);
    let lim = &env.store.limits(u).unwrap()[0];
    assert_eq!((lim.daily_min, lim.level, lim.sched_on, lim.sched_sm, lim.remind_min), (60, 1, true, 30, None));
    assert_eq!(scalar(&env, "SELECT count(*) FROM site WHERE host = 'github.com'"), 1);
    // A window title is never in the new file.
    assert_eq!(scalar(&env, "SELECT count(*) FROM quarantine"), 0);
    // The record.
    let (res, msg): (i64, String) = env.store.conn.query_row("SELECT result, message FROM import_log", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(res, 1);
    assert!(msg.starts_with("Imported "));
    assert!(!env.dir.join("import-tmp").exists(), "no scratch folder is left");
}

fn old_conn(dir: &Path) -> Connection {
    Connection::open_with_flags(dir.join("digital_wellbeing.db"), rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
}

fn tk_ms(y: i64, mo: u32, d: u32, h: i64, mi: i64, s: i64) -> i64 {
    (days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + s) * 1000
}

#[test]
fn import_reads_a_wal_file_from_a_private_copy_and_changes_no_file() {
    let dir = TestDir::new("old-wal");
    {
        // A file in WAL mode, with changes that are still only in the -wal file.
        let c = Connection::open(dir.join("digital_wellbeing.db")).unwrap();
        c.execute_batch(SCHEMA).unwrap();
        c.execute_batch("PRAGMA user_version = 1; PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;").unwrap();
        c.execute(
            r#"INSERT INTO AppUsageSession(AppName, ExecutablePath, WindowTitle, StartTime, EndTime) VALUES ('chrome', 'C:\x\chrome.exe', NULL, ?1, ?2)"#,
            [tk(2026, 12, 12, 9, 0, 0), tk(2026, 12, 12, 9, 5, 0)],
        )
        .unwrap();
        // Copy the three files while the connection holds the WAL, then let the connection go (it would checkpoint).
        let copy = TestDir::new("old-wal-copy");
        for n in ["digital_wellbeing.db", "digital_wellbeing.db-wal", "digital_wellbeing.db-shm"] {
            if dir.join(n).exists() {
                fs::copy(dir.join(n), copy.join(n)).unwrap();
            }
        }
        assert!(copy.join("digital_wellbeing.db-wal").exists(), "the test needs a -wal file");
        drop(c);
        let before = hash_folder(&copy).unwrap();
        let listing = file_names(&copy);
        let mut env = new_env("new-wal");
        let report = run(&mut env, &[src(LABEL_PULSE, &copy)]);
        assert_eq!(counts(&report.sources[0], "AppUsageSession"), (1, 1, 0, 0, 0), "the row that only the -wal file holds");
        assert_eq!(hash_folder(&copy).unwrap(), before);
        assert_eq!(file_names(&copy), listing, "no file was made or removed in the old folder");
        assert!(!env.dir.join("import-tmp").exists(), "the private copy is removed");
    }
}

fn file_names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

#[test]
fn import_of_a_folder_with_no_database_is_nothing_and_no_error() {
    let dir = TestDir::new("old-empty");
    fs::write(dir.join("settings.json"), "{}").unwrap();
    let mut env = new_env("new-empty");
    let report = run(&mut env, &[src(LABEL_PULSE, &dir)]);
    assert!(report.nothing_to_import());
    assert_eq!(scalar(&env, "SELECT count(*) FROM import_log"), 0);
}

#[test]
fn import_of_an_old_file_that_lacks_tables_and_columns_still_works() {
    // A 2.0 file: no AppLimit, no WebsiteUsageSession, no TrackerHeartbeat, no UserSettings; user_version 0; the
    // AppUsageSession table has no WindowTitle column (data-format 6.2 step 7).
    let dir = TestDir::new("old-v0");
    {
        let c = Connection::open(dir.join("digital_wellbeing.db")).unwrap();
        c.execute_batch(
            r#"create table "AppUsageSession"("Id" integer primary key autoincrement not null, "AppName" varchar, "ExecutablePath" varchar, "StartTime" bigint, "EndTime" bigint);
               create table "ScreenTimePeriod"("Id" integer primary key autoincrement not null, "SessionDate" varchar, "AccumulatedActiveSeconds" integer);"#,
        )
        .unwrap();
        c.execute(
            r#"INSERT INTO AppUsageSession(AppName, ExecutablePath, StartTime, EndTime) VALUES ('Notepad', '', ?1, ?2)"#,
            [tk(2026, 12, 1, 9, 0, 0), tk(2026, 12, 1, 9, 10, 0)],
        )
        .unwrap();
        c.execute(r#"INSERT INTO ScreenTimePeriod(SessionDate, AccumulatedActiveSeconds) VALUES ('2026-12-01', 600)"#, []).unwrap();
        c.close().map_err(|(_, e)| e).unwrap();
    }
    let before = hash_folder(&dir).unwrap();
    let mut env = new_env("new-v0");
    let report = run(&mut env, &[src(LABEL_PULSE, &dir)]);
    let r = &report.sources[0];
    assert_eq!(r.result, 1);
    assert_balanced(r);
    assert_eq!(counts(r, "AppUsageSession"), (1, 1, 0, 0, 0));
    assert_eq!(counts(r, "AppLimit"), (0, 0, 0, 0, 0), "a table that does not exist counts as empty");
    assert!(env.store.app_by_key("notepad").unwrap().is_some(), "the key comes from the name when the path is blank");
    assert_eq!(hash_folder(&dir).unwrap(), before);
}

// ---------------------------------------------------------------------------------------------------------------
// Rows that are kept aside

#[test]
fn import_keeps_unusable_rows_aside_with_the_reason_and_counts_them() {
    let old = Old::new("old-bad");
    let ok_s = tk(2026, 12, 10, 9, 0, 0);
    let ok_e = tk(2026, 12, 10, 9, 30, 0);
    old.app("good", r"C:\g\good.exe", None, ok_s, ok_e); // 1: carried
    old.app("rev", "", Some("A secret title"), ok_e, ok_s); // 2: reason 1
    old.app("long", "", None, ok_s, ok_s + 25 * 3600 * 10_000_000); // 3: reason 2
    old.app("zero", "", None, 0, ok_e); // 4: reason 4
    old.app("pre70", "", None, tk(1969, 12, 31, 0, 0, 0).max(1), ok_e); // 5: reason 4 (a tick count below 1970)
    old.conn.execute(r#"INSERT INTO AppUsageSession(AppName, ExecutablePath, WindowTitle, StartTime, EndTime) VALUES ('null', '', NULL, NULL, ?1)"#, [ok_e]).unwrap(); // 6: reason 4
    old.period("2026-12-10", 1800); // winner
    // 2.x can save a day row with Id 0 (a copy of real data has such rows): it is a row like any other.
    old.conn.execute(r#"INSERT INTO ScreenTimePeriod(Id, SessionDate, SessionStartTime, LastRecordedTime, AccumulatedActiveSeconds) VALUES (0, '2026-12-09', '', '', 120)"#, []).unwrap();
    old.period("2026-12-10", 99); // reason 3
    old.period("not a date", 5); // reason 8
    old.period("2026-12-11", -4); // reason 5
    old.period("2026-12-12", 90_000); // carried and counted over_day
    old.seg("2026-12-10", ok_s, 1800);
    old.seg("2026-12-10", ok_s, -1); // reason 5
    old.seg("2026-12-10", ok_s, 90_000); // reason 5
    old.seg("2026-12-11", ok_s, 60); // moved_day: the text names another day than the start
    old.sound(ok_s, ok_e, 0.5, 70.0, "Speaker 1", "Weird", false, -5, 0); // reason 5
    old.focus(ok_e, Some(ok_s), 25, 0, false, 0, 0, "2026-12-10", ok_s); // reason 1 (focus has no 24 h limit)
    old.focus(ok_s, Some(ok_s + 30 * 3600 * 10_000_000), 25, 0, true, 0, 0, "2026-12-10", ok_s); // carried: no 24 h limit
    old.setting("Mystery", "1"); // reason 4
    old.setting("ScreenTimeGoal", "0"); // dropped invalid
    fs::write(old.dir.join("settings.json"), r#"{"CloseToTray":"yes","RetentionMonths":12.5,"LaunchAtStartup":true}"#).unwrap();
    let dir = old.finish();
    let before = hash_folder(&dir).unwrap();

    let mut env = new_env("new-bad");
    let report = run(&mut env, &[src(LABEL_PULSE, &dir)]);
    let r = &report.sources[0];
    assert_eq!(r.result, 3, "{}", r.message);
    assert_balanced(r);
    assert_eq!(counts(r, "AppUsageSession"), (6, 1, 5, 0, 0));
    assert_eq!(counts(r, "ScreenTimePeriod"), (6, 3, 3, 0, 0));
    assert_eq!(r.counts["ScreenTimePeriod"]["over_day"], 1);
    assert_eq!(counts(r, "ScreenTimeSession"), (3 + 1, 2, 2, 0, 0));
    assert_eq!(r.counts["ScreenTimeSession"]["moved_day"], 1);
    assert_eq!(counts(r, "SoundUsageSession"), (1, 0, 1, 0, 0));
    assert_eq!(counts(r, "FocusSession"), (2, 1, 1, 0, 0));
    assert_eq!(counts(r, "UserSettings"), (2, 0, 1, 0, 1));
    assert_eq!(r.counts["UserSettings"]["dropped_invalid"], 1);
    assert_eq!(counts(r, "settings.json"), (3, 1, 2, 0, 0), "two keys with the wrong type go aside");
    assert!(r.message.contains("kept aside"), "{}", r.message);
    assert_eq!(hash_folder(&dir).unwrap(), before);

    let by = |table: &str, reason: i64| scalar(&env, &format!("SELECT count(*) FROM quarantine WHERE src_table = '{table}' AND reason = {reason}"));
    assert_eq!((by("AppUsageSession", 1), by("AppUsageSession", 2), by("AppUsageSession", 4)), (1, 1, 3));
    assert_eq!((by("ScreenTimePeriod", 3), by("ScreenTimePeriod", 8), by("ScreenTimePeriod", 5)), (1, 1, 1));
    assert_eq!(by("settings.json", 5), 2);
    assert_eq!(by("UserSettings", 4), 1);
    // The window title never reaches the new file, not even in a row kept aside; the times stay as 2.x ticks.
    let json: String = env.store.conn.query_row("SELECT row_json FROM quarantine WHERE src_table = 'AppUsageSession' AND reason = 1", [], |r| r.get(0)).unwrap();
    assert!(!json.contains("secret") && !json.contains("WindowTitle"), "{json}");
    assert!(json.contains(&ok_s.to_string()) && json.contains("\"AppName\":\"rev\""), "{json}");
    let day: i64 = env.store.conn.query_row("SELECT day FROM quarantine WHERE src_table = 'AppUsageSession' AND reason = 1", [], |r| r.get(0)).unwrap();
    assert_eq!(day, days_from_civil(2026, 12, 10), "the wall clock date of the row");
    // The 90,000 s day row is carried as it is.
    let t = env.store.day_totals(env.user, 0, 1_000_000).unwrap();
    assert_eq!(t.iter().find(|x| x.day == days_from_civil(2026, 12, 12)).unwrap().imp_ms, 90_000_000);
    assert_eq!(t.iter().find(|x| x.day == days_from_civil(2026, 12, 9)).unwrap().imp_ms, 120_000, "a day row with Id 0 is imported");
    assert!(t.iter().all(|x| x.day != days_from_civil(2026, 12, 11)), "no total for a day with a bad day row and no rows");
    assert_eq!(env.store.setting_int(env.user, "device.os.launch_at_login").unwrap(), Some(1));
    assert!(env.store.setting_row(env.user, "ui.close_to_tray").unwrap().is_none(), "a key with the wrong type has no row");
}

// ---------------------------------------------------------------------------------------------------------------
// Categories and limits

#[test]
fn import_normalizes_category_keys_keeps_the_newest_and_the_highest_limit() {
    // Row 147 of the checklist: path keys become process names; rows that collapse to one key keep the newest.
    let old = Old::new("old-cfg");
    let t1 = tk(2020, 1, 1, 0, 0, 0);
    let t2 = tk(2026, 5, 1, 0, 0, 0);
    old.cat(r"C:\Legacy\slack.exe", "slack", r"C:\Legacy\slack.exe", 1, 0, t1); // key slack, older
    old.cat("slack", "Slack", r"C:\New\Slack.exe", 2, 1, t2); // key slack, newer: stays
    old.cat("Code.EXE", "Code", "", 1, 0, t1); // key code from the identifier
    old.cat("", "", "", 1, 0, t1); // empty key: aside
    old.limit("Discord", "Discord", "", true, 30, 0, Some(10), t1); // replaced by the later row
    old.limit("discord", "Discord", r"C:\d\discord.exe", true, 45, 1, None, t2); // stays (highest Id)
    old.limit("  ", "", "", true, 5, 0, None, t1); // blank identifier: aside
    old.limit("Some App.exe", "x", "", true, 5, 0, None, t1); // not normalized: kept and counted legacy_key
    let dir = old.finish();
    let before = hash_folder(&dir).unwrap();
    let mut env = new_env("new-cfg");
    let report = run(&mut env, &[src(LABEL_PULSE, &dir)]);
    let r = &report.sources[0];
    assert_balanced(r);
    assert_eq!(counts(r, "AppCategory"), (4, 2, 2, 0, 0));
    assert_eq!(counts(r, "AppLimit"), (4, 2, 2, 0, 0));
    assert_eq!(r.counts["AppLimit"]["legacy_key"], 1);
    let u = env.user;
    let slack = env.store.app_by_key("slack").unwrap().unwrap();
    let c = env.store.category(u, slack.id).unwrap().unwrap();
    assert_eq!((c.category, c.source), (2, 1), "the newest row of the key stays");
    assert_eq!(c.changed_ms, tk_ms(2026, 5, 1, 0, 0, 0) - 2 * HOUR, "LastUpdated in UTC (CEST)");
    assert_eq!(slack.name, "Slack", "a new app takes the name of the row that made it");
    let d = env.store.app_by_key("discord").unwrap().unwrap();
    let l = env.store.limit(u, d.id).unwrap().unwrap();
    assert_eq!((l.daily_min, l.level, l.remind_min), (45, 1, None));
    assert!(env.store.app_by_key("some app.exe").unwrap().is_some(), "an identifier that is not normalized is kept as it is, in lower case");
    assert_eq!(hash_folder(&dir).unwrap(), before);
}

// ---------------------------------------------------------------------------------------------------------------
// Two old folders

pub(super) fn simple_day(old: &Old, day: (i64, u32, u32), apps: &[(&str, (i64, i64), (i64, i64))], period: i64) {
    let date = day_text(days_from_civil(day.0, day.1, day.2));
    for (name, s, e) in apps {
        let st = tk(day.0, day.1, day.2, s.0, s.1, 0);
        let en = tk(day.0, day.1, day.2, e.0, e.1, 0);
        old.app(name, &format!(r"C:\a\{name}.exe"), None, st, en);
        old.seg(&date, st, (en - st) / 10_000_000);
    }
    old.period(&date, period);
}

#[test]
fn import_joins_two_old_folders_oldest_first() {
    // Digital Wellbeing: 1 Dec (alone), 2 Dec (a copy of what Pulse has), 3 Dec (the first part of the day).
    let dw = Old::new("old-dw");
    simple_day(&dw, (2026, 12, 1), &[("alpha", (9, 0), (10, 0))], 3600);
    simple_day(&dw, (2026, 12, 2), &[("alpha", (9, 0), (9, 30)), ("beta", (10, 0), (10, 15))], 2700);
    simple_day(&dw, (2026, 12, 3), &[("alpha", (8, 0), (9, 0))], 3600);
    dw.setting("ScreenTimeGoal", "100");
    dw.setting("GoalRemindEveryMinutes", "5");
    fs::write(dw.dir.join("settings.json"), r#"{"RetentionMonths":6,"Language":"de","FirstRunCompleted":true}"#).unwrap();
    dw.cat("alpha", "Alpha", "", 1, 0, tk(2026, 1, 1, 0, 0, 0));
    dw.limit("alpha", "Alpha", "", true, 10, 0, None, tk(2026, 1, 1, 0, 0, 0));
    dw.limit("onlyold", "Only", "", true, 20, 0, None, tk(2026, 1, 1, 0, 0, 0));
    let dw_dir = dw.finish();

    // Pulse: 2 Dec (the same rows, so exact duplicates), 3 Dec (the later part: no overlap, the totals add up),
    // 4 Dec (alone), and 5 Dec which overlaps nothing.
    let pu = Old::new("old-pulse");
    simple_day(&pu, (2026, 12, 2), &[("alpha", (9, 0), (9, 30)), ("beta", (10, 0), (10, 15))], 2700);
    simple_day(&pu, (2026, 12, 3), &[("alpha", (14, 0), (15, 30))], 5400);
    simple_day(&pu, (2026, 12, 4), &[("alpha", (9, 0), (9, 10))], 600);
    pu.setting("ScreenTimeGoal", "200");
    fs::write(pu.dir.join("settings.json"), r#"{"Language":"fr","Focus_DefaultDuration":50}"#).unwrap();
    pu.cat("alpha", "Alpha", "", 2, 0, tk(2026, 6, 1, 0, 0, 0));
    pu.limit("alpha", "Alpha", "", true, 99, 1, None, tk(2026, 6, 1, 0, 0, 0));
    let pu_dir = pu.finish();
    let (hd, hp) = (hash_folder(&dw_dir).unwrap(), hash_folder(&pu_dir).unwrap());

    let mut env = new_env("new-join");
    // The caller gives the folders in any order; the importer order is the caller's (find_sources gives oldest first).
    let report = run(&mut env, &[src(LABEL_DIGITAL_WELLBEING, &dw_dir), src(LABEL_PULSE, &pu_dir)]);
    assert_eq!(report.sources.len(), 2);
    let (a, b) = (&report.sources[0], &report.sources[1]);
    assert_balanced(a);
    assert_balanced(b);
    assert_eq!(counts(a, "AppUsageSession"), (4, 4, 0, 0, 0));
    assert_eq!(counts(b, "AppUsageSession"), (4, 2, 0, 2, 0), "the two rows of 2 Dec are exact duplicates (merged)");
    assert_eq!(counts(b, "ScreenTimePeriod"), (3, 2, 0, 1, 0), "the day row of the copied day is a duplicate too");
    assert_eq!(counts(b, "ScreenTimeSession"), (4, 2, 0, 2, 0));

    let d = |m: u32, dd: u32| days_from_civil(2026, m, dd);
    let t = env.store.day_totals(env.user, 0, 1_000_000).unwrap();
    let imp = |day: i64| t.iter().find(|x| x.day == day).map(|x| x.imp_ms);
    assert_eq!(imp(d(12, 1)), Some(3_600_000));
    assert_eq!(imp(d(12, 2)), Some(2_700_000), "not doubled");
    assert_eq!(imp(d(12, 3)), Some(3_600_000 + 5_400_000), "two parts of one day add up");
    assert_eq!(imp(d(12, 4)), Some(600_000));
    // Later wins: settings key by key, categories by LastUpdated, limits.
    let u = env.user;
    assert_eq!(env.store.setting_int(u, "goal.minutes").unwrap(), Some(200));
    assert_eq!(env.store.setting_int(u, "goal.remind_every_min").unwrap(), Some(5), "a key that only the older folder has is carried");
    assert_eq!(env.store.setting_text(u, "ui.language").unwrap().as_deref(), Some("fr"));
    assert_eq!(env.store.setting_int(0, "retention.months").unwrap(), Some(6));
    assert_eq!(env.store.setting_int(u, "rule.focus.default_min").unwrap(), Some(50));
    let alpha = env.store.app_by_key("alpha").unwrap().unwrap();
    assert_eq!(env.store.category(u, alpha.id).unwrap().unwrap().category, 2);
    assert_eq!(env.store.limit(u, alpha.id).unwrap().unwrap().daily_min, 99);
    assert_eq!(env.store.limits(u).unwrap().len(), 2, "the limit that only the older folder has is carried");
    assert_eq!(env.store.totals_mismatches().unwrap(), Vec::<String>::new());
    // The proof of the real-data run: every date of the old folders against the new file.
    let proof = env.store.prove_day_totals(env.user, &[src(LABEL_DIGITAL_WELLBEING, &dw_dir), src(LABEL_PULSE, &pu_dir)]).unwrap();
    assert_eq!(
        (proof.days_compared, proof.single_source_days, proof.single_source_differ, proof.joined_days, proof.joined_equal_sum, proof.joined_equal_one_source, proof.joined_other),
        (4, 2, 0, 2, 1, 1, 0)
    );
    assert_eq!(proof.unexplained_differences(), 0);
    assert_eq!((hash_folder(&dw_dir).unwrap(), hash_folder(&pu_dir).unwrap()), (hd, hp));
    assert_eq!(scalar(&env, "SELECT count(*) FROM import_log WHERE result IN (1, 3)"), 2, "each folder is its own import");
}

#[test]
fn import_of_two_folders_that_counted_the_same_time_keeps_the_bigger_total() {
    // 10 Dec: Digital Wellbeing 1 hour in the morning; Pulse 3 hours that cover the same time. Pulse is bigger: the
    // other folder's day goes to quarantine, reason 7, with its day row. 11 Dec: the older folder is bigger.
    let dw = Old::new("old-dw2");
    simple_day(&dw, (2026, 12, 10), &[("a", (9, 0), (10, 0))], 3600);
    simple_day(&dw, (2026, 12, 11), &[("a", (9, 0), (12, 0))], 10800);
    let dw_dir = dw.finish();
    let pu = Old::new("old-pulse2");
    simple_day(&pu, (2026, 12, 10), &[("a", (9, 30), (12, 30))], 10800);
    simple_day(&pu, (2026, 12, 11), &[("a", (9, 30), (10, 30))], 3600);
    let pu_dir = pu.finish();
    let mut env = new_env("new-join2");
    let report = run(&mut env, &[src(LABEL_DIGITAL_WELLBEING, &dw_dir), src(LABEL_PULSE, &pu_dir)]);
    let (a, b) = (&report.sources[0], &report.sources[1]);
    assert_balanced(a);
    assert_balanced(b);
    assert_eq!(counts(a, "AppUsageSession"), (2, 1, 1, 0, 0));
    assert_eq!(counts(a, "ScreenTimePeriod"), (2, 1, 1, 0, 0));
    assert_eq!(counts(b, "AppUsageSession"), (2, 1, 1, 0, 0));
    assert_eq!(a.result, 3);
    let t = env.store.day_totals(env.user, 0, 1_000_000).unwrap();
    let imp = |m: u32, d: u32| t.iter().find(|x| x.day == days_from_civil(2026, m, d)).map(|x| x.imp_ms);
    assert_eq!((imp(12, 10), imp(12, 11)), (Some(10_800_000), Some(10_800_000)));
    assert_eq!(scalar(&env, "SELECT count(*) FROM quarantine WHERE reason = 7"), 6, "an app row, a segment and a day row of each folder");
    let same_day: i64 = scalar(&env, "SELECT count(*) FROM quarantine WHERE reason = 7 AND day = 20797");
    assert_eq!(same_day, 3);
}

#[test]
fn import_of_a_day_that_was_copied_by_hand_and_went_on_is_counted_once() {
    //. Digital Wellbeing holds the morning of 7 Dec (3000 s). Pulse holds the same morning (copied by hand,
    // exact duplicates) and an afternoon (1980 s more); its day row says 4980 s. The two folders are one history for
    // that day: the day is 4980 s, not 7980 s.
    let dw = Old::new("old-dw-copy");
    simple_day(&dw, (2026, 12, 7), &[("a", (9, 0), (9, 50))], 3000);
    let dw_dir = dw.finish();
    let pu = Old::new("old-pulse-copy");
    simple_day(&pu, (2026, 12, 7), &[("a", (9, 0), (9, 50)), ("a", (14, 0), (14, 33))], 4980);
    let pu_dir = pu.finish();
    let mut env = new_env("new-join-copy");
    let report = run(&mut env, &[src(LABEL_DIGITAL_WELLBEING, &dw_dir), src(LABEL_PULSE, &pu_dir)]);
    let (a, b) = (&report.sources[0], &report.sources[1]);
    assert_balanced(a);
    assert_balanced(b);
    assert_eq!(counts(b, "AppUsageSession"), (2, 1, 0, 1, 0));
    assert_eq!(counts(a, "ScreenTimePeriod"), (1, 0, 0, 1, 0), "the smaller day row is merged");
    assert_eq!(counts(b, "ScreenTimePeriod"), (1, 1, 0, 0, 0));
    let t = env.store.day_totals(env.user, 0, 1_000_000).unwrap();
    let day = days_from_civil(2026, 12, 7);
    assert_eq!(t.iter().find(|x| x.day == day).map(|x| x.imp_ms), Some(4_980_000));
}

#[test]
fn import_finds_the_folders_oldest_first() {
    let root = TestDir::new("old-find");
    for (sub, name) in [("Pulse", "p"), ("Digital Wellbeing", "d")] {
        fs::create_dir_all(root.join(sub)).unwrap();
        fs::write(root.join(sub).join("digital_wellbeing.db"), name).unwrap();
    }
    fs::create_dir_all(root.join("Packages")).unwrap();
    let found: Vec<&str> = find_sources(&root).iter().map(|s| s.label).collect();
    assert_eq!(found, ["Digital Wellbeing", "Pulse"]);
    fs::remove_file(root.join("Pulse").join("digital_wellbeing.db")).unwrap();
    let only: Vec<&str> = find_sources(&root).iter().map(|s| s.label).collect();
    assert_eq!(only, ["Digital Wellbeing"], "if only the old folder holds a database, it is imported alone");
}

// ---------------------------------------------------------------------------------------------------------------
// A later import after a time back on 2.x

#[test]
fn import_again_takes_only_the_rows_that_are_newer() {
    let old = Old::new("old-again");
    simple_day(&old, (2026, 12, 1), &[("a", (9, 0), (10, 0)), ("b", (11, 0), (11, 30))], 5400);
    old.setting("ScreenTimeGoal", "100");
    old.cat("a", "A", "", 1, 0, tk(2026, 1, 1, 0, 0, 0));
    let dir = old.finish();
    let mut env = new_env("new-again");
    let first = run(&mut env, &[src(LABEL_PULSE, &dir)]);
    assert_eq!(counts(&first.sources[0], "AppUsageSession"), (2, 2, 0, 0, 0));
    assert_eq!(first.sources[0].counts["AppUsageSession"]["max_id"], 2);

    // Nothing new: a second import reads no row of the Id tables; it reads the settings and categories again.
    let again = run(&mut env, &[src(LABEL_PULSE, &dir)]);
    let r = &again.sources[0];
    assert_balanced(r);
    assert_eq!(counts(r, "AppUsageSession"), (0, 0, 0, 0, 0));
    assert_eq!(counts(r, "AppCategory"), (1, 0, 0, 1, 0), "the same category is already in the file: merged, not written twice");
    assert_eq!(rows(&env, UsageTable::AppUse, 0, 1_000_000).len(), 2);

    // The person goes back to 2.x for two days: new rows, a changed setting, a day row that grew.
    let c = Connection::open(dir.join("digital_wellbeing.db")).unwrap();
    for (n, h) in [("c", 9), ("c", 13)] {
        let (s, e) = (tk(2026, 12, 3, h, 0, 0), tk(2026, 12, 3, h, 20, 0));
        c.execute(r#"INSERT INTO AppUsageSession(AppName, ExecutablePath, WindowTitle, StartTime, EndTime) VALUES (?1,'',NULL,?2,?3)"#, rusqlite::params![n, s, e]).unwrap();
    }
    c.execute(r#"INSERT INTO ScreenTimePeriod(SessionDate, SessionStartTime, LastRecordedTime, AccumulatedActiveSeconds) VALUES ('2026-12-03','','',2400)"#, []).unwrap();
    c.execute(r#"UPDATE ScreenTimePeriod SET AccumulatedActiveSeconds = 9999 WHERE SessionDate = '2026-12-01'"#, []).unwrap();
    c.execute(r#"UPDATE UserSettings SET Value = '300' WHERE Key = 'ScreenTimeGoal'"#, []).unwrap();
    c.close().map_err(|(_, e)| e).unwrap();
    let before = hash_folder(&dir).unwrap();
    let third = run(&mut env, &[src(LABEL_PULSE, &dir)]);
    let r = &third.sources[0];
    assert_balanced(r);
    assert_eq!(counts(r, "AppUsageSession"), (2, 2, 0, 0, 0), "only the two newer rows");
    // Data-format 6.1 c: the day rows go by date, so both rows are read: the new date and the date that grew.
    assert_eq!(counts(r, "ScreenTimePeriod"), (2, 2, 0, 0, 0), "the new day row and the day row that grew");
    assert_eq!(rows(&env, UsageTable::AppUse, 0, 1_000_000).len(), 4);
    let t = env.store.day_totals(env.user, 0, 1_000_000).unwrap();
    let imp = |d: u32| t.iter().find(|x| x.day == days_from_civil(2026, 12, d)).map(|x| x.imp_ms);
    assert_eq!(imp(3), Some(2_400_000));
    // Data-format 6.1 c: 2.x keeps the Id of a day row when it adds seconds, so the later
    // import goes by date: a day that grew in 2.x takes the larger number (this was a known limit before).
    assert_eq!(imp(1), Some(9_999_000), "the day that grew in 2.x takes the larger number");
    assert_eq!(env.store.totals_mismatches().unwrap(), Vec::<String>::new());
    // The UserSettings value is newer than the first import: it is read again and the later change wins. The file
    // changed time of the old file is "now" (the test just wrote it), which is later than the first import's time.
    assert_eq!(env.store.setting_int(env.user, "goal.minutes").unwrap(), Some(300), "a setting that changed in 2.x is read again");
    assert_eq!(hash_folder(&dir).unwrap(), before);
    assert_eq!(scalar(&env, "SELECT count(*) FROM import_log WHERE result IN (1, 3)"), 3);
}

#[test]
fn import_again_sets_aside_rows_that_pulse_3_tracked_itself() {
    // The person used Pulse 3 on 5 Dec, then went back to 2.x, which counted the same time (data-format 6.1 a, b).
    let old = Old::new("old-own");
    simple_day(&old, (2026, 12, 1), &[("a", (9, 0), (10, 0))], 3600);
    let dir = old.finish();
    let mut env = new_env("new-own");
    run(&mut env, &[src(LABEL_PULSE, &dir)]);
    let day5 = days_from_civil(2026, 12, 5);
    app_row(&mut env.store, env.user, "a", at(day5, 8, 0), at(day5, 9, 0)).unwrap();
    screen_row(&mut env.store, env.user, at(day5, 8, 0), at(day5, 9, 0)).unwrap();
    let c = Connection::open(dir.join("digital_wellbeing.db")).unwrap();
    // 09:30 to 10:30 on the wall is 08:30 to 09:30 UTC: it overlaps Pulse 3's row by 30 minutes. 15:00 to 16:00 does not.
    for (h, m, h2, m2) in [(8, 30, 9, 30), (14, 0, 15, 0)] {
        c.execute(
            r#"INSERT INTO AppUsageSession(AppName, ExecutablePath, WindowTitle, StartTime, EndTime) VALUES ('a','',NULL,?1,?2)"#,
            [tk(2026, 12, 5, h + 1, m, 0), tk(2026, 12, 5, h2 + 1, m2, 0)],
        )
        .unwrap();
    }
    c.execute(r#"INSERT INTO ScreenTimePeriod(SessionDate, SessionStartTime, LastRecordedTime, AccumulatedActiveSeconds) VALUES ('2026-12-05','','',7200)"#, []).unwrap();
    c.close().map_err(|(_, e)| e).unwrap();
    let report = run(&mut env, &[src(LABEL_PULSE, &dir)]);
    let r = &report.sources[0];
    assert_balanced(r);
    assert_eq!(counts(r, "AppUsageSession"), (2, 1, 1, 0, 0));
    assert_eq!(counts(r, "ScreenTimePeriod"), (1, 0, 1, 0, 0), "the day that Pulse 3 tracked keeps the Pulse 3 total");
    assert_eq!(scalar(&env, "SELECT count(*) FROM quarantine WHERE reason = 7"), 2);
    let t = env.store.day_totals(env.user, day5, day5).unwrap();
    assert_eq!(t[0].imp_ms, 0);
    assert_eq!(t[0].screen_ms, 3_600_000);
}

// ---------------------------------------------------------------------------------------------------------------
// A failed import

#[test]
fn import_that_fails_removes_the_half_made_file_and_leaves_the_old_folder() {
    let old = Old::new("old-newer");
    old.app("a", "", None, tk(2026, 12, 1, 9, 0, 0), tk(2026, 12, 1, 10, 0, 0));
    old.conn.execute_batch("PRAGMA user_version = 9").unwrap();
    let dir = old.finish();
    let before = hash_folder(&dir).unwrap();

    let data = TestDir::new("new-failed");
    let mut store = Store::open(&data, &params()).expect("a new file");
    assert!(store.open_report().created);
    let user = store.user_for_system(1, "S-1-5-21-111-222-333-1001", NOW).unwrap().id;
    let z = berlin();
    let ip = ImportParams { user, now_ms: NOW, offset_at: &z };
    let e = store.import_2x(&[src(LABEL_PULSE, &dir)], &ip).expect_err("a file from a newer Pulse is refused");
    let text = e.to_string();
    assert!(text.contains("newer Pulse") && text.contains("The old folder was not changed"), "{text}");
    assert_eq!(
        scalar_store(&store, "SELECT count(*) FROM import_log WHERE result = 2"),
        1,
        "a record of the failure exists in the file while the file exists"
    );
    store.abandon_new_file().expect("remove the half-made file");
    assert!(!data.join("pulse3.db").exists(), "the half-made file is removed");
    assert!(!data.join("pulse3.db-wal").exists() && !data.join("pulse3.db-shm").exists());
    assert_eq!(hash_folder(&dir).unwrap(), before);
    // The next start makes a new file with the same key files.
    let again = Store::open(&data, &params()).expect("a new file again");
    assert!(again.open_report().created);

    // A damaged file: a plain message, nothing changed.
    let bad = TestDir::new("old-damaged");
    fs::write(bad.join("digital_wellbeing.db"), vec![7u8; 8192]).unwrap();
    let before_bad = hash_folder(&bad).unwrap();
    let mut env = new_env("new-failed2");
    let z = berlin();
    let ip = ImportParams { user: env.user, now_ms: NOW, offset_at: &z };
    let e = env.store.import_2x(&[src(LABEL_PULSE, &bad)], &ip).expect_err("a file that is no database");
    assert!(e.to_string().contains("cannot be read"), "{e}");
    assert_eq!(hash_folder(&bad).unwrap(), before_bad);
    assert_eq!(scalar(&env, "SELECT count(*) FROM app_use"), 0);
}

fn scalar_store(s: &Store, sql: &str) -> i64 {
    s.conn.query_row(sql, [], |r| r.get(0)).expect("a number")
}

// ---------------------------------------------------------------------------------------------------------------
// Time: the worked examples of data-format 7.8, through a real import

#[test]
fn import_places_rows_by_the_clock_rule_of_each_date_not_by_todays_offset() {
    // Examples 1 and 2 of 7.8, with the rows A and B on each side of the spring change; example 4 rows C, D, E.
    let old = Old::new("old-clock");
    old.app("chrome", "", None, tk(2026, 12, 12, 9, 0, 0), tk(2026, 12, 12, 9, 5, 0)); // example 1
    old.app("rowa", "", None, tk(2026, 3, 29, 1, 30, 0), tk(2026, 3, 29, 1, 40, 0)); // A
    old.app("rowb", "", None, tk(2026, 3, 29, 3, 30, 0), tk(2026, 3, 29, 3, 40, 0)); // B
    old.app("rowg", "", None, tk(2026, 3, 29, 2, 30, 0), tk(2026, 3, 29, 2, 40, 0)); // G: the time that never happened
    old.app("rowc", "", None, tk(2026, 10, 25, 1, 30, 0), tk(2026, 10, 25, 1, 40, 0)); // C
    old.app("rowd", "", None, tk(2026, 10, 25, 3, 30, 0), tk(2026, 10, 25, 3, 40, 0)); // D
    old.app("rowe", "", None, tk(2026, 10, 25, 2, 30, 0), tk(2026, 10, 25, 2, 40, 0)); // E, with no evidence
    let dir = old.finish();
    let before = hash_folder(&dir).unwrap();
    let mut env = new_env("new-clock");
    run(&mut env, &[src(LABEL_PULSE, &dir)]);
    let by = |name: &str| -> UsageRow {
        let app = env.store.app_by_key(name).unwrap().unwrap();
        rows(&env, UsageTable::AppUse, 0, 1_000_000).into_iter().find(|r| r.app_id == Some(app.id)).unwrap()
    };
    let check = |r: UsageRow, start: i64, off: i32, end: i64, day: i64, fl: i64| {
        assert_eq!((r.start_ms, r.off_min, r.end_ms, r.day, r.flags), (start, off, end, day, fl));
    };
    check(by("chrome"), 1_797_062_400_000, 60, 1_797_062_700_000, 20_799, 24); // example 1
    check(by("rowa"), 1_774_744_200_000, 60, 1_774_744_800_000, 20_541, 24);
    check(by("rowb"), 1_774_747_800_000, 120, 1_774_748_400_000, 20_541, 24);
    check(by("rowg"), 1_774_747_800_000, 120, 1_774_748_400_000, 20_541, 88); // example 3
    check(by("rowc"), 1_792_884_600_000, 120, 1_792_885_200_000, 20_751, 24);
    check(by("rowd"), 1_792_895_400_000, 60, 1_792_896_000_000, 20_751, 24);
    check(by("rowe"), 1_792_888_200_000, 120, 1_792_888_800_000, 20_751, 56); // example 4, row E: FOLD, first time
    assert_eq!(hash_folder(&dir).unwrap(), before);
    assert_eq!(env.store.totals_mismatches().unwrap(), Vec::<String>::new());
}

#[test]
fn import_uses_the_order_of_the_ids_to_tell_the_two_passes_of_the_repeated_hour() {
    // Example 4, the four rows in Id order: 02:10, 02:50 (first pass), 02:05, 02:20 (second pass).
    let old = Old::new("old-fold");
    for (name, h, mi, len) in [("r100", 2, 10, 10), ("r101", 2, 50, 9), ("r102", 2, 5, 10), ("r103", 2, 20, 10)] {
        old.app(name, "", None, tk(2026, 10, 25, h, mi, 0), tk(2026, 10, 25, h, mi + len, 0));
    }
    let dir = old.finish();
    let mut env = new_env("new-fold");
    run(&mut env, &[src(LABEL_PULSE, &dir)]);
    let get = |name: &str| {
        let app = env.store.app_by_key(name).unwrap().unwrap();
        let r = rows(&env, UsageTable::AppUse, 0, 1_000_000).into_iter().find(|r| r.app_id == Some(app.id)).unwrap();
        (r.start_ms, r.off_min, r.flags)
    };
    assert_eq!(get("r100"), (1_792_887_000_000, 120, 56));
    assert_eq!(get("r101"), (1_792_889_400_000, 120, 56));
    assert_eq!(get("r102"), (1_792_890_300_000, 60, 56));
    assert_eq!(get("r103"), (1_792_891_200_000, 60, 56));
}

#[test]
fn import_focus_orphan_is_closed_and_a_focus_row_may_be_longer_than_a_day() {
    // Example 5 of 7.8: an orphan focus row, wall start 14:00:00, LastSeenUtc 13:25:10 UTC.
    let old = Old::new("old-orphan");
    let seen = 639_326_787_100_000_000;
    old.focus(tk(2026, 12, 12, 14, 0, 0), None, 45, 1, false, 2, 1, "2026-12-12", seen);
    old.focus(tk(2026, 12, 11, 14, 0, 0), Some(0), 45, 0, false, 0, 0, "2026-12-11", 0); // no usable LastSeenUtc: start + planned
    let dir = old.finish();
    let mut env = new_env("new-orphan");
    let report = run(&mut env, &[src(LABEL_PULSE, &dir)]);
    assert_eq!(counts(&report.sources[0], "FocusSession"), (2, 2, 0, 0, 0));
    let f = rows(&env, UsageTable::FocusSession, 0, 1_000_000);
    let a = f.iter().find(|r| r.start_ms == 1_797_080_400_000).expect("the orphan row");
    assert_eq!((a.end_ms, a.flags, a.off_min), (1_797_081_910_000, 26, 60), "CRASH + IMPORTED + OFFSET_ASSUMED");
    let fo = a.focus.unwrap();
    assert!(!fo.completed);
    assert_eq!((fo.planned_min, fo.level, fo.warnings, fo.overrides), (45, 1, 2, 1));
    let b = f.iter().find(|r| r.start_ms != 1_797_080_400_000).unwrap();
    assert_eq!(b.end_ms, b.start_ms + 45 * 60_000);
    assert_eq!(scalar(&env, "SELECT count(*) FROM day_total WHERE focus_n > 0"), 0, "an orphan is not completed");
}

#[test]
fn import_round_trip_goal_time_text_with_and_without_an_offset() {
    let z = berlin();
    let p = |s: &str| crate::import::cfg2x::parse_round_trip(s, &z);
    assert_eq!(p("2026-12-12T14:03:22.1234567+01:00"), Some(tk_ms(2026, 12, 12, 13, 3, 22) + 123));
    assert_eq!(p("2026-12-12T14:03:22Z"), Some(tk_ms(2026, 12, 12, 14, 3, 22)));
    assert_eq!(p("2026-07-01T10:00:00-05:30"), Some(tk_ms(2026, 7, 1, 15, 30, 0)));
    assert_eq!(p("2026-07-01T10:00:00"), Some(tk_ms(2026, 7, 1, 8, 0, 0)), "no offset: a local time, with the rule of data-format 7 (CEST)");
    assert_eq!(p("yesterday"), None);
    assert_eq!(p("2026-13-01T10:00:00Z"), None);
}

#[test]
fn import_sha256_of_a_folder_changes_when_a_byte_changes() {
    let d = TestDir::new("sha-dir");
    fs::write(d.join("a.txt"), "abc").unwrap();
    let h1 = hash_folder(&d).unwrap();
    assert_eq!(h1, vec![("a.txt".to_string(), sha256_hex(b"abc"))]);
    fs::write(d.join("a.txt"), "abd").unwrap();
    assert_ne!(hash_folder(&d).unwrap(), h1);
}

#[test]
fn import_every_2x_setting_key_lands_or_is_counted_as_not_carried() {
    // data-format 10: 38 settings.json keys; 32 land in `setting`, 6 are not carried (Theme and five Window keys).
    let old = Old::new("old-keys");
    let json = r#"{"Theme":"Dark","LaunchAtStartup":true,"CloseToTray":false,"CloseToTrayHintShown":true,"WindowsFocusIntegrationEnabled":false,
      "HearingDeviceTypeOverride":"Speakers","HearingAlertsEnabled":false,"HarmfulThreshold":82.5,"Language":"fr","UpdateMode":"Automatic",
      "LastNotifiedUpdateVersion":"2.6.0","AutoInstallVersion":"2.5.0","WebsiteTrackingEnabled":true,"BreakReminder_Enabled":true,
      "BreakReminder_Interval":30,"BreakReminder_Sound":false,"Focus_EnforcementLevel":2,"Focus_DefaultDuration":40,
      "Focus_BlockEntertainment":false,"Focus_AllowWorkApps":false,"Focus_SoundOnComplete":false,"FirstRunCompleted":true,
      "RetentionMonths":0,"LastRetentionPurgeDay":739961,"WindDown_Enabled":true,"WindDown_StartHour":22,"WindDown_StartMinute":15,
      "WindDown_EndHour":6,"WindDown_EndMinute":45,"WindDown_ShowNotification":false,"WindDown_ShowVisualCue":false,
      "WindDown_VisualStyle":2,"WindDown_VisualOpacity":0.5,"WindowLeft":1.5,"WindowTop":2.5,"WindowWidth":3.5,"WindowHeight":4.5,"WindowMaximized":true}"#;
    fs::write(old.dir.join("settings.json"), json).unwrap();
    let dir = old.finish();
    let mut env = new_env("new-keys");
    let report = run(&mut env, &[src(LABEL_PULSE, &dir)]);
    let r = &report.sources[0];
    assert_balanced(r);
    assert_eq!(counts(r, "settings.json"), (38, 32, 0, 0, 6));
    assert_eq!(r.result, 1);
    let u = env.user;
    let int = |k: &str| env.store.setting_int(if k.starts_with("retention") || k.starts_with("update") { 0 } else { u }, k).unwrap();
    for (k, v) in [
        ("device.os.launch_at_login", 1), ("ui.close_to_tray", 0), ("ui.close_to_tray_hint_shown", 1), ("device.os.windows_focus_link", 0),
        ("hearing.alerts", 0), ("track.websites", 1), ("rule.break.enabled", 1), ("rule.break.interval_min", 30), ("rule.break.sound", 0),
        ("rule.focus.level", 2), ("rule.focus.default_min", 40), ("rule.focus.block_entertainment", 0), ("rule.focus.allow_work", 0),
        ("rule.focus.sound_on_complete", 0), ("ui.first_run_done", 1), ("retention.months", 0), ("device.retention.done_day", 20_799),
        ("rule.winddown.enabled", 1), ("rule.winddown.start_hour", 22), ("rule.winddown.start_minute", 15), ("rule.winddown.end_hour", 6),
        ("rule.winddown.end_minute", 45), ("rule.winddown.show_notification", 0), ("rule.winddown.show_visual_cue", 0), ("rule.winddown.visual_style", 2),
    ] {
        assert_eq!(int(k), Some(v), "{k}");
    }
    assert_eq!(env.store.setting_text(u, "hearing.device_type").unwrap().as_deref(), Some("Speakers"));
    assert_eq!(env.store.setting_real(u, "hearing.threshold_db").unwrap(), Some(82.5));
    assert_eq!(env.store.setting_real(u, "rule.winddown.visual_opacity").unwrap(), Some(0.5));
    assert_eq!(env.store.setting_text(0, "update.mode").unwrap().as_deref(), Some("Automatic"));
    assert_eq!(env.store.setting_text(0, "device.update.last_notified").unwrap().as_deref(), Some("2.6.0"));
    assert_eq!(env.store.setting_text(0, "device.update.auto_install").unwrap().as_deref(), Some("2.5.0"));
    //: the bedtime of 2.x was on, so its lock switch is written off (one row that 2.x did not have).
    assert_eq!(int("rule.winddown.lock"), Some(0));
    assert_eq!(scalar(&env, "SELECT count(*) FROM setting WHERE user_id IN (0, 1)"), 33);
}

#[test]
fn import_a_bedtime_that_was_off_in_2x_writes_no_lock_row() {
    // A bedtime that was off is not a bedtime that came from 2.x: when the person turns it on in Pulse 3 it has the default lock.
    let old = Old::new("old-bed-off");
    fs::write(old.dir.join("settings.json"), r#"{"WindDown_Enabled":false,"WindDown_StartHour":22}"#).unwrap();
    let dir = old.finish();
    let mut env = new_env("new-bed-off");
    run(&mut env, &[src(LABEL_PULSE, &dir)]);
    assert_eq!(env.store.setting_int(env.user, "rule.winddown.enabled").unwrap(), Some(0));
    assert_eq!(scalar(&env, "SELECT count(*) FROM setting WHERE key = 'rule.winddown.lock'"), 0);
}

#[test]
fn import_machine_settings_are_written_only_when_the_pc_has_no_value_yet() {
    let old = Old::new("old-scope");
    fs::write(old.dir.join("settings.json"), r#"{"RetentionMonths":6,"UpdateMode":"Manual","Language":"nl"}"#).unwrap();
    let dir = old.finish();
    let mut env = new_env("new-scope");
    env.store.set_setting(0, "retention.months", Some(SettingValue::Int(36)), NOW - 1000).unwrap();
    let report = run(&mut env, &[src(LABEL_PULSE, &dir)]);
    assert_eq!(counts(&report.sources[0], "settings.json"), (3, 2, 0, 1, 0), "retention.months already has a value on this PC");
    assert_eq!(env.store.setting_int(0, "retention.months").unwrap(), Some(36));
    assert_eq!(env.store.setting_text(0, "update.mode").unwrap().as_deref(), Some("Manual"));
}

#[test]
fn import_settings_json_falls_back_to_the_bak_file_and_is_never_changed() {
    let old = Old::new("old-bak");
    fs::write(old.dir.join("settings.json"), "").unwrap();
    fs::write(old.dir.join("settings.json.bak"), r#"{"Language":"es"}"#).unwrap();
    let dir = old.finish();
    let before = hash_folder(&dir).unwrap();
    let mut env = new_env("new-bak");
    run(&mut env, &[src(LABEL_PULSE, &dir)]);
    assert_eq!(env.store.setting_text(env.user, "ui.language").unwrap().as_deref(), Some("es"));
    assert_eq!(hash_folder(&dir).unwrap(), before);
}

#[test]
fn import_sound_and_web_rows_make_devices_sites_and_apps() {
    let old = Old::new("old-sw");
    let (s, e) = (tk(2026, 12, 12, 10, 0, 0), tk(2026, 12, 12, 11, 0, 0));
    old.sound(s, e, 0.4, 82.0, "Sony WH-1000XM4", "Headphones", true, 600 * 10_000_000, 1800 * 10_000_000 + 9_999);
    old.sound(s, e, 0.4, 62.0, "Desk", "Speakers", false, 0, 100 * 10_000_000);
    old.web("Chrome.exe", "github.com", s, e);
    old.web("chrome", "youtube.com", s, e);
    let dir = old.finish();
    let mut env = new_env("new-sw");
    run(&mut env, &[src(LABEL_PULSE, &dir)]);
    let sound = rows(&env, UsageTable::SoundUse, 0, 1_000_000);
    assert_eq!(sound.len(), 2);
    let a = sound.iter().find(|r| r.audio_name.as_deref() == Some("Sony WH-1000XM4")).unwrap();
    assert_eq!(a.audio_type, Some(1));
    let st = a.sound.unwrap();
    assert_eq!((st.listen_ms, st.harm_ms, st.was_harmful, st.avg_vol, st.max_spl), (1_800_000, 600_000, true, 0.4, 82.0), "ticks / 10,000, rounded down");
    assert_eq!(rows(&env, UsageTable::WebUse, 0, 1_000_000).len(), 2);
    assert_eq!(scalar(&env, "SELECT count(*) FROM app WHERE key = 'chrome'"), 1, "Chrome.exe and chrome are one browser");
    let t = env.store.day_totals(env.user, 0, 1_000_000).unwrap();
    assert_eq!((t[0].listen_ms, t[0].harm_ms, t[0].web_ms), (1_900_000, 600_000, 7_200_000));
    assert_eq!(env.store.totals_mismatches().unwrap(), Vec::<String>::new());
}

// ---------------------------------------------------------------------------------------------------------------
// R3 point 10 (data-format 6.1 c): a later import of the day rows goes by date, not by `Id`

#[test]
fn import_again_goes_by_date_for_the_day_rows_not_by_id() {
    let old = Old::new("old-bydate");
    simple_day(&old, (2026, 12, 1), &[("a", (9, 0), (10, 0))], 3600);
    let dir = old.finish();
    let mut env = new_env("new-bydate");
    run(&mut env, &[src(LABEL_PULSE, &dir)]);
    let imp = |env: &Env, d: u32| env.store.day_totals(env.user, days_from_civil(2026, 12, d), days_from_civil(2026, 12, d)).unwrap().first().map(|x| x.imp_ms);
    assert_eq!(imp(&env, 1), Some(3_600_000));

    // Scenario 1: 2.x writes a day row with `Id` 0 for a new date (the real data has such rows). It is below the highest Id.
    // Scenario 2: a second day row, with a new Id, for a date that the file has (2.x itself ignores it).
    let c = Connection::open(dir.join("digital_wellbeing.db")).unwrap();
    c.execute(r#"INSERT INTO ScreenTimePeriod(Id, SessionDate, SessionStartTime, LastRecordedTime, AccumulatedActiveSeconds) VALUES (0,'2026-12-02','','',1800)"#, []).unwrap();
    c.execute(r#"INSERT INTO ScreenTimePeriod(SessionDate, SessionStartTime, LastRecordedTime, AccumulatedActiveSeconds) VALUES ('2026-12-01','','',500)"#, []).unwrap();
    c.close().map_err(|(_, e)| e).unwrap();
    let before = hash_folder(&dir).unwrap();
    let r = run(&mut env, &[src(LABEL_PULSE, &dir)]);
    assert_balanced(&r.sources[0]);
    assert_eq!(imp(&env, 2), Some(1_800_000), "the date with Id 0 is carried");
    assert_eq!(imp(&env, 1), Some(3_600_000), "a second row for a date does not add a second total");
    assert_eq!(counts(&r.sources[0], "ScreenTimePeriod"), (2, 1, 1, 0, 0), "read two: the new date, and the second row for a date that is put aside; the date that did not change is not read again");

    // A third import reads the same rows again: nothing is added and nothing is put aside twice.
    let aside = scalar(&env, "SELECT count(*) FROM quarantine WHERE src_table = 'ScreenTimePeriod'");
    let r = run(&mut env, &[src(LABEL_PULSE, &dir)]);
    assert_balanced(&r.sources[0]);
    assert_eq!(counts(&r.sources[0], "ScreenTimePeriod"), (0, 0, 0, 0, 0), "every day row was handled by the earlier imports");
    assert_eq!(scalar(&env, "SELECT count(*) FROM quarantine WHERE src_table = 'ScreenTimePeriod'"), aside);
    assert_eq!((imp(&env, 1), imp(&env, 2)), (Some(3_600_000), Some(1_800_000)));
    assert_eq!(env.store.totals_mismatches().unwrap(), Vec::<String>::new());
    assert_eq!(hash_folder(&dir).unwrap(), before);
}

// ---------------------------------------------------------------------------------------------------------------
// Data-format 6.8 (the project notes item 12): an old folder that cannot be read is skipped, the others are imported

#[test]
fn import_skips_a_folder_that_cannot_be_read_and_imports_the_others() {
    let old = Old::new("old-skip-good");
    simple_day(&old, (2026, 12, 1), &[("a", (9, 0), (10, 0))], 3600);
    let good = old.finish();
    let bad = TestDir::new("old-skip-bad");
    fs::write(bad.join("digital_wellbeing.db"), vec![7u8; 8192]).unwrap();
    let (hg, hb) = (hash_folder(&good).unwrap(), hash_folder(&bad).unwrap());
    let mut env = new_env("new-skip");
    let r = run(&mut env, &[src(LABEL_DIGITAL_WELLBEING, &bad), src(LABEL_PULSE, &good)]);
    assert_eq!(r.sources.len(), 1);
    assert_eq!(r.skipped.len(), 1);
    assert_eq!(r.skipped[0].label, LABEL_DIGITAL_WELLBEING);
    assert!(r.skipped[0].message.contains("cannot be read") && r.skipped[0].message.contains("old folder was not changed"), "{}", r.skipped[0].message);
    assert_eq!(scalar(&env, "SELECT count(*) FROM import_log WHERE result = 2"), 1, "the skipped folder has its own row");
    assert_eq!(scalar(&env, "SELECT count(*) FROM app_use"), 1, "the readable folder is imported");
    assert_eq!(env.store.skipped_folders(env.user).unwrap(), vec![LABEL_DIGITAL_WELLBEING.to_string()]);
    assert_eq!((hash_folder(&good).unwrap(), hash_folder(&bad).unwrap()), (hg, hb));
    // When every folder is unreadable the import stops (data-format 6.8; kept for the).
    let mut env2 = new_env("new-skip-all");
    let z = berlin();
    let ip = ImportParams { user: env2.user, now_ms: NOW, offset_at: &z };
    env2.store.import_2x(&[src(LABEL_PULSE, &bad)], &ip).expect_err("nothing readable: the import stops");
}

// an earlier step, finding 5: the mark `first_start_done` is written in the transaction of the last folder, so "imported and not
// marked" cannot exist; and `has_own_tracked_rows` tells a file with tracked days from a file with imported rows only.
#[test]
fn a_first_start_job_writes_the_mark_with_the_last_folder() {
    let (a, b) = (Old::new("old-mark-a"), Old::new("old-mark-b"));
    a.app("a.exe", "C:\\a.exe", None, tk(2026, 12, 10, 9, 0, 0), tk(2026, 12, 10, 9, 10, 0));
    b.app("b.exe", "C:\\b.exe", None, tk(2026, 12, 11, 9, 0, 0), tk(2026, 12, 11, 9, 10, 0));
    let (a, b) = (a.finish(), b.finish());
    let sources = [src(LABEL_DIGITAL_WELLBEING, &a), src(LABEL_PULSE, &b)];
    let mut env = new_env("new-mark");
    assert!(!env.store.first_start_done().unwrap());
    let z = berlin();
    let ip = ImportParams { user: env.user, now_ms: NOW, offset_at: &z };
    let mut job = env.store.import_begin(&sources).for_first_start();
    let mut marked_while_running = Vec::new();
    while job.phase() != crate::import::JobPhase::Finished {
        job.step(&mut env.store, &ip).expect("a step");
        marked_while_running.push((job.phase(), env.store.first_start_done().unwrap()));
    }
    // Reading steps and the first write: no mark. The step that writes the last folder: the mark, at the same time.
    let (last_phase, last_mark) = *marked_while_running.last().expect("steps");
    assert_eq!(last_phase, crate::import::JobPhase::Finished);
    assert!(last_mark, "the last write has the mark: {marked_while_running:?}");
    assert!(marked_while_running[..marked_while_running.len() - 1].iter().all(|(_, m)| !m), "no mark before the last folder: {marked_while_running:?}");
    assert!(!env.store.has_own_tracked_rows().unwrap(), "imported rows are not tracked rows");
    // A job that is not a first start never writes the mark.
    let mut env2 = new_env("new-nomark");
    let ip2 = ImportParams { user: env2.user, now_ms: NOW, offset_at: &z };
    let mut job = env2.store.import_begin(&sources);
    while job.phase() != crate::import::JobPhase::Finished {
        job.step(&mut env2.store, &ip2).expect("a step");
    }
    assert!(!env2.store.first_start_done().unwrap());
    // A row that Pulse 3 tracked itself is found.
    app_row(&mut env2.store, env2.user, "own", at(20_000, 9, 0), at(20_000, 9, 30)).unwrap();
    assert!(env2.store.has_own_tracked_rows().unwrap());
}
