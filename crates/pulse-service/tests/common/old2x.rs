//! A 2.x data folder for the import tests: the tables that sqlite-net makes, and 14 days up to 2026-12-12 (a goal, a
//! limit, a category). The numbers of each day are known, so a test can compare them with what the door says.

use rusqlite::Connection;
use std::path::Path;

const TICKS_1970: i64 = 621_355_968_000_000_000;
/// Days since 1970-01-01 of 2026-12-12.
pub const LAST_DAY: i64 = 20_799;

const SCHEMA: &str = r#"
create table "AppUsageSession"("Id" integer primary key autoincrement not null, "AppName" varchar, "ExecutablePath" varchar, "WindowTitle" varchar, "StartTime" bigint, "EndTime" bigint);
create table "ScreenTimePeriod"("Id" integer primary key autoincrement not null, "SessionDate" varchar, "SessionStartTime" varchar, "LastRecordedTime" varchar, "AccumulatedActiveSeconds" integer);
create table "ScreenTimeSession"("Id" integer primary key autoincrement not null, "SessionDate" varchar, "StartTime" bigint, "DurationSeconds" integer);
create table "UserSettings"("Key" varchar primary key not null, "Value" varchar);
create table "AppCategory"("Id" integer primary key autoincrement not null, "AppIdentifier" varchar, "AppName" varchar, "ExecutablePath" varchar, "Category" integer, "Source" integer, "LastUpdated" bigint);
create table "AppLimit"("Id" integer primary key autoincrement not null, "AppIdentifier" varchar, "AppName" varchar, "ExecutablePath" varchar, "IsEnabled" integer, "DailyLimitMinutes" integer, "ScheduleEnabled" integer, "ScheduleStartHour" integer, "ScheduleStartMinute" integer, "ScheduleEndHour" integer, "ScheduleEndMinute" integer, "EnforcementLevel" integer, "RemindEveryMinutes" integer, "LastUpdated" bigint);
"#;

/// The ticks of a wall clock time on day number `day` (days since 1970) at `sec` seconds after midnight.
fn ticks(day: i64, sec: i64) -> i64 {
    (day * 86_400 + sec) * 10_000_000 + TICKS_1970
}

/// What the fixture holds for one day.
#[derive(Clone, Debug)]
pub struct DayFacts {
    pub day: String,
    pub screen_seconds: i64,
    pub code_seconds: i64,
    pub chrome_seconds: i64,
}

fn date_text(day: i64) -> String {
    // The civil date of a day number (days since 1970-01-01).
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Write `digital_wellbeing.db` into `dir` (the folder exists): `days` days that end on day number `last_day`, with a goal,
/// a limit and a category. Returns the numbers of the days, oldest first.
pub fn make_folder(dir: &Path, last_day: i64, days: i64) -> Vec<DayFacts> {
    let conn = Connection::open(dir.join("digital_wellbeing.db")).expect("make the old file");
    conn.execute_batch(SCHEMA).expect("make the old tables");
    conn.execute_batch("PRAGMA user_version = 1").expect("set the old version");
    let mut out = Vec::new();
    for back in (0..days).rev() {
        let day = last_day - back;
        let date = date_text(day);
        let screen = 10_800 + 600 * (back % 5) + back;
        let chrome = 1_200;
        let code = screen - chrome;
        conn.execute(
            r#"INSERT INTO AppUsageSession(AppName, ExecutablePath, WindowTitle, StartTime, EndTime) VALUES ('Visual Studio Code', 'C:\Program Files\Microsoft VS Code\Code.exe', 'x', ?1, ?2)"#,
            rusqlite::params![ticks(day, 9 * 3600), ticks(day, 9 * 3600 + code)],
        )
        .expect("add an app row");
        conn.execute(
            r#"INSERT INTO AppUsageSession(AppName, ExecutablePath, WindowTitle, StartTime, EndTime) VALUES ('Google Chrome', 'C:\Program Files\Google\Chrome\Application\chrome.exe', 'x', ?1, ?2)"#,
            rusqlite::params![ticks(day, 20 * 3600), ticks(day, 20 * 3600 + chrome)],
        )
        .expect("add an app row");
        conn.execute(
            r#"INSERT INTO ScreenTimeSession(SessionDate, StartTime, DurationSeconds) VALUES (?1, ?2, ?3)"#,
            rusqlite::params![date, ticks(day, 9 * 3600), screen],
        )
        .expect("add a segment");
        conn.execute(
            r#"INSERT INTO ScreenTimePeriod(SessionDate, SessionStartTime, LastRecordedTime, AccumulatedActiveSeconds) VALUES (?1,'09:00:00','22:00:00',?2)"#,
            rusqlite::params![date, screen],
        )
        .expect("add a day row");
        out.push(DayFacts { day: date, screen_seconds: screen, code_seconds: code, chrome_seconds: chrome });
    }
    let updated = ticks(last_day, 8 * 3600);
    conn.execute(
        r#"INSERT INTO AppCategory(AppIdentifier, AppName, ExecutablePath, Category, Source, LastUpdated) VALUES ('code.exe', 'Visual Studio Code', 'C:\Program Files\Microsoft VS Code\Code.exe', 1, 0, ?1)"#,
        [updated],
    )
    .expect("add a category");
    conn.execute(
        r#"INSERT INTO AppLimit(AppIdentifier, AppName, ExecutablePath, IsEnabled, DailyLimitMinutes, ScheduleEnabled, ScheduleStartHour, ScheduleStartMinute, ScheduleEndHour, ScheduleEndMinute, EnforcementLevel, RemindEveryMinutes, LastUpdated) VALUES ('discord', 'Discord', 'C:\Discord.exe', 1, 60, 0, 0, 0, 0, 0, 1, NULL, ?1)"#,
        [updated],
    )
    .expect("add a limit");
    conn.execute(r#"INSERT INTO UserSettings(Key, Value) VALUES ('ScreenTimeGoal', '240')"#, []).expect("add the goal");
    conn.close().map_err(|(_, e)| e).expect("close the old file");
    out
}

/// A BIG 2.x folder for the measures of: `days` days that end on day number `last_day`, `rows_per_day` rows of
/// `AppUsageSession` in each (10 s apart, 8 s long, 12 app names), and one `ScreenTimeSession` and `ScreenTimePeriod` per day.
/// Returns the number of `AppUsageSession` rows. Numbers only; the rows have no real names.
pub fn make_big(dir: &Path, last_day: i64, days: i64, rows_per_day: i64) -> i64 {
    let mut conn = Connection::open(dir.join("digital_wellbeing.db")).expect("make the old file");
    conn.execute_batch(SCHEMA).expect("make the old tables");
    conn.execute_batch("PRAGMA user_version = 1; PRAGMA synchronous = OFF; PRAGMA journal_mode = MEMORY").expect("set the old version");
    let tx = conn.transaction().expect("begin");
    let mut rows = 0;
    {
        let mut app = tx
            .prepare("INSERT INTO AppUsageSession(AppName, ExecutablePath, WindowTitle, StartTime, EndTime) VALUES (?1, ?2, 'x', ?3, ?4)")
            .expect("prepare the app rows");
        let mut seg = tx.prepare("INSERT INTO ScreenTimeSession(SessionDate, StartTime, DurationSeconds) VALUES (?1, ?2, ?3)").expect("prepare");
        let mut per = tx
            .prepare("INSERT INTO ScreenTimePeriod(SessionDate, SessionStartTime, LastRecordedTime, AccumulatedActiveSeconds) VALUES (?1,'06:00:00','22:00:00',?2)")
            .expect("prepare");
        for back in (0..days).rev() {
            let day = last_day - back;
            let date = date_text(day);
            for i in 0..rows_per_day {
                let n = (i + back) % 12;
                let start = 6 * 3600 + i * 10;
                app.execute(rusqlite::params![
                    format!("App {n}"),
                    format!(r"C:\Program Files\App{n}\app{n}.exe"),
                    ticks(day, start),
                    ticks(day, start + 8)
                ])
                .expect("add an app row");
                rows += 1;
            }
            let total = rows_per_day * 8;
            seg.execute(rusqlite::params![date, ticks(day, 6 * 3600), total]).expect("add a segment");
            per.execute(rusqlite::params![date, total]).expect("add a day row");
        }
    }
    tx.commit().expect("commit");
    conn.close().map_err(|(_, e)| e).expect("close the old file");
    rows
}
