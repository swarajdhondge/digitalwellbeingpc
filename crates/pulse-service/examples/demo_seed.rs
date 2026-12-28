//! Fills a LIGHT data folder with believable, made-up use for the public screenshots and the demo GIF (card "3.0 screenshots"):
//! 14 days that end today, common apps, a daily goal, three app limits, focus sessions, sound sessions with a pair of headphones.
//! It never reads real data. The light service must be stopped and must have run once (the folder has its user).
//!
//!     demo_seed --data <light data folder> [--theme Light|Dark]
//!
//! Today's rows stop 5 minutes before now, so they never run into the rows that the live service writes.

use pulse_store::{civil_from_days, Close, FocusStats, LimitRow, NewDetail, NewRow, OpenParams, SettingValue, SoundStats, Store, DAY_MS};
use std::time::{SystemTime, UNIX_EPOCH};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.next() % ((hi - lo).max(1) as u64)) as i64
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn fail(why: &str) -> ! {
    eprintln!("demo_seed: {why}");
    std::process::exit(1);
}

/// (key, name, path, category 0 none 1 work 2 entertainment)
const APPS: &[(&str, &str, &str, i64)] = &[
    ("code", "Visual Studio Code", r"C:\Program Files\Microsoft VS Code\Code.exe", 1),
    ("chrome", "Google Chrome", r"C:\Program Files\Google\Chrome\Application\chrome.exe", 0),
    ("zoom", "Zoom", r"C:\Program Files\Zoom\bin\Zoom.exe", 1),
    ("winword", "Microsoft Word", r"C:\Program Files\Microsoft Office\root\Office16\WINWORD.EXE", 1),
    ("excel", "Microsoft Excel", r"C:\Program Files\Microsoft Office\root\Office16\EXCEL.EXE", 1),
    ("explorer", "File Explorer", r"C:\Windows\explorer.exe", 0),
    ("firefox", "Firefox", r"C:\Program Files\Mozilla Firefox\firefox.exe", 0),
    ("steam", "Steam", r"C:\Program Files (x86)\Steam\steam.exe", 2),
    ("vlc", "VLC media player", r"C:\Program Files\VideoLAN\VLC\vlc.exe", 2),
];

fn weights(weekend: bool, evening: bool, _photoshop_day: bool, steam_day: bool) -> Vec<(&'static str, u32)> {
    if weekend || evening {
        vec![
            ("chrome", 28),
            ("firefox", 10),
            ("vlc", 14),
            ("steam", if steam_day { 22 } else { 8 }),
            ("explorer", 3),
            ("winword", if weekend { 0 } else { 3 }),
            ("code", 5),
        ]
    } else {
        vec![("code", 38), ("chrome", 34), ("zoom", 12), ("winword", 7), ("excel", 6), ("explorer", 4), ("firefox", 3), ("vlc", 3), ("steam", 2)]
    }
}

fn pick(rng: &mut Rng, w: &[(&'static str, u32)]) -> &'static str {
    let total: u32 = w.iter().map(|x| x.1).sum();
    let mut n = (rng.next() % total.max(1) as u64) as u32;
    for (k, v) in w {
        if n < *v {
            return k;
        }
        n -= *v;
    }
    w[0].0
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let arg = |name: &str| a.iter().position(|x| x == name).and_then(|i| a.get(i + 1));
    let Some(data) = arg("--data") else {
        eprintln!("usage: demo_seed --data <light data folder> [--theme Light|Dark]");
        std::process::exit(2);
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let off = pulse_service::os::local_offset_min(now);
    let mut store = Store::open(std::path::Path::new(data), &OpenParams::new(now, 1, "demo-seed")).unwrap_or_else(|e| fail(&format!("the file cannot be opened: {e}")));
    let users = store.users().unwrap_or_else(|e| fail(&format!("the users cannot be read: {e}")));
    let Some((uid, _)) = users.first().cloned() else { fail("the file has no user: start the light service once first") };
    let today = (now / 60_000 + i64::from(off)).div_euclid(1440);
    let cutoff = now - 5 * 60_000;
    let mut rng = Rng(0xD3A0_5EED_2026);
    let mut ids = std::collections::HashMap::new();
    let mut rows = 0u64;
    let mut sounds = 0u64;
    let mut focuses = 0u64;
    store
        .transaction(|t| {
            for (key, name, path, cat) in APPS {
                let id = t.app_id(key, name, path)?;
                ids.insert(*key, id);
                if *cat != 0 {
                    t.set_category(uid, id, *cat, 0, now)?;
                }
            }
            Ok(())
        })
        .unwrap_or_else(|e| fail(&format!("apps: {e}")));
    let headphones = store.transaction(|t| t.audio_id("Bluetooth Headphones", 1)).unwrap_or_else(|e| fail(&format!("audio: {e}")));
    let speakers = store.transaction(|t| t.audio_id("Laptop Speakers", 4)).unwrap_or_else(|e| fail(&format!("audio: {e}")));
    for d in (today - 13)..=today {
        let day_start = d * DAY_MS - i64::from(off) * 60_000;
        let dow = (d + 4).rem_euclid(7); // 0 Sunday (1970-01-01 was a Thursday)
        let weekend = dow == 0 || dow == 6;
        let photoshop_day = rng.range(0, 5) < 2;
        let steam_day = rng.range(0, 3) == 0;
        // windows of use, in minutes after local midnight
        let mut windows: Vec<(i64, i64, bool)> = Vec::new();
        if weekend {
            let s1 = 10 * 60 + 30 + rng.range(0, 60);
            windows.push((s1, s1 + rng.range(90, 130), false));
            let s2 = 15 * 60 + rng.range(0, 60);
            windows.push((s2, s2 + rng.range(80, 120), false));
            let s3 = 20 * 60 + rng.range(0, 30);
            windows.push((s3, s3 + rng.range(60, 100), true));
        } else {
            let s1 = 9 * 60 + rng.range(0, 40);
            windows.push((s1, s1 + rng.range(150, 200), false));
            let s2 = 13 * 60 + 30 + rng.range(0, 30);
            windows.push((s2, s2 + rng.range(130, 200), false));
            if rng.range(0, 10) < 3 {
                let s3 = 20 * 60 + 30 + rng.range(0, 40);
                windows.push((s3, s3 + rng.range(40, 80), true));
            }
        }
        let is_today = d == today;
        let res = store.transaction(|t| {
            let mut work_windows: Vec<(i64, i64)> = Vec::new();
            for (ws, we, evening) in &windows {
                let (mut at, end) = (day_start + ws * 60_000, (day_start + we * 60_000).min(if is_today { cutoff } else { i64::MAX }));
                if at >= end - 5 * 60_000 {
                    continue;
                }
                if !evening {
                    work_windows.push((at, end));
                }
                let w = weights(weekend, *evening, photoshop_day, steam_day);
                // a few sub-segments, with short breaks between them
                while at < end - 4 * 60_000 {
                    let seg_end = (at + rng.range(40, 95) * 60_000).min(end);
                    let seg = t.open_row(&NewRow { user: uid, start_ms: at, off_min: off, detail: NewDetail::Screen })?;
                    let mut cur = at;
                    while cur < seg_end {
                        let len = (rng.range(3, 24) * 60_000 + rng.range(0, 60_000)).min(seg_end - cur);
                        let key = pick(&mut rng, &w);
                        let r = t.open_row(&NewRow { user: uid, start_ms: cur, off_min: off, detail: NewDetail::App { app_id: ids[key] } })?;
                        t.close_row(&r, &Close::at(cur + len))?;
                        rows += 1;
                        cur += len;
                    }
                    t.close_row(&seg, &Close::at(cur))?;
                    at = cur + rng.range(3, 11) * 60_000;
                }
            }
            // sound: 1 to 3 sessions in the windows of use
            let n_sound = if is_today { 2 } else if weekend { rng.range(1, 3) } else { rng.range(1, 4) };
            let mut s = day_start + (9 * 60 + rng.range(0, 90)) * 60_000;
            for si in 0..n_sound {
                let len = if is_today { rng.range(20, 35) * 60_000 } else { rng.range(18, 80) * 60_000 };
                if is_today && s + len > cutoff {
                    break;
                }
                let loud = if is_today { if si == 0 { 0.95 } else { 0.1 } } else { rng.unit() };
                let max_spl = if loud > 0.8 { 80.0 + rng.unit() * 9.0 } else { 58.0 + rng.unit() * 17.0 };
                let harm = if max_spl > 76.0 { len * rng.range(4, 22) / 100 } else { 0 };
                let stats = SoundStats { avg_vol: 0.25 + rng.unit() * 0.4, max_spl, listen_ms: len * 92 / 100, harm_ms: harm, was_harmful: harm > 0 };
                let dev = if rng.range(0, 4) == 0 { speakers } else { headphones };
                let r = t.open_row(&NewRow { user: uid, start_ms: s, off_min: off, detail: NewDetail::Sound { audio_id: dev } })?;
                t.close_row(&r, &Close { sound: Some(stats), ..Close::at(s + len) })?;
                sounds += 1;
                s += len + if is_today { rng.range(25, 45) } else { rng.range(40, 150) } * 60_000;
            }
            // focus: on weekdays one or two sessions inside the morning and afternoon windows
            if !weekend {
                for (i, (ws, we)) in work_windows.iter().enumerate() {
                    if rng.range(0, 10) < 3 && i > 0 {
                        continue;
                    }
                    let planned = [25, 25, 45, 60][rng.range(0, 4) as usize];
                    let start = ws + 20 * 60_000 + rng.range(0, 25) * 60_000;
                    let end = start + planned * 60_000;
                    if end + 5 * 60_000 > *we {
                        continue;
                    }
                    let completed = rng.range(0, 8) != 0;
                    let real_end = if completed { end } else { start + planned * 60_000 * 6 / 10 };
                    let level = if rng.range(0, 3) == 0 { 1 } else { 0 };
                    let r = t.open_row(&NewRow { user: uid, start_ms: start, off_min: off, detail: NewDetail::Focus { planned_min: planned, level } })?;
                    let fs = FocusStats { planned_min: planned, level, completed, warnings: rng.range(0, 3), overrides: if completed { 0 } else { 1 } };
                    t.close_row(&r, &Close { focus: Some(fs), ..Close::at(real_end) })?;
                    focuses += 1;
                }
            }
            Ok(())
        });
        if let Err(e) = res {
            let (y, m, dd) = civil_from_days(d);
            fail(&format!("day {y}-{m:02}-{dd:02}: {e}"));
        }
    }
    // goal, limits, a few settings
    store
        .transaction(|t| {
            t.set_setting(uid, "goal.minutes", Some(SettingValue::Int(360)), now)?;
            t.set_setting(uid, "ui.first_run_done", Some(SettingValue::Int(1)), now)?;
            t.set_setting(uid, "device.ui.import_notice_closed", Some(SettingValue::Int(1)), now)?;
            t.set_setting(uid, "ui.close_to_tray_hint_shown", Some(SettingValue::Int(1)), now)?;
            if let Some(th) = arg("--theme") {
                t.set_setting(uid, "ui.theme", Some(SettingValue::Text(th.clone())), now)?;
            }
            for (key, minutes, level) in [("zoom", 60, 1), ("steam", 90, 0), ("chrome", 240, 0)] {
                t.set_limit(
                    &LimitRow {
                        user: uid,
                        app_id: ids[key],
                        enabled: true,
                        daily_min: minutes,
                        sched_on: false,
                        sched_sh: 0,
                        sched_sm: 0,
                        sched_eh: 0,
                        sched_em: 0,
                        level,
                        remind_min: None,
                        changed_ms: now,
                        changed_dev: 0,
                    },
                    now,
                )?;
            }
            Ok(())
        })
        .unwrap_or_else(|e| fail(&format!("settings: {e}")));
    println!("demo_seed: 14 days, {rows} app rows, {sounds} sound sessions, {focuses} focus sessions for user {uid}");
}
