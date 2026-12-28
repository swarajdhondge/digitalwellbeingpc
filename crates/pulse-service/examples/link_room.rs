//! The two-machine check of linking (the test script): one PC of two. It runs only inside a test setup (the variable
//! `PULSE_ROOM` is set); on a host it stops.
//!
//!     link_room <a|b> <data folder> <share folder> <folder of the way> <seconds of a phase> <seconds of the cut>
//!
//! Two test machines run it with the same `<share folder>` and `<folder of the way>` (both are host folders that the test machines mount). Each
//! room is one PC of one person with its own rows. The steps, with a barrier between them (a file in the share folder):
//!
//!   1. Write the rows of this PC, start the service (real clock, own data folder), switch the folder way on, and link the two
//!      PCs with a code (`link.start` in room a, `link.accept` in room b; spec/linking.md 4.2).
//!   2. Run one phase. Both PCs then read the joint day totals (`usage.range`, `pcs` = `all`): they must be equal and must be
//!      the union of the screen intervals (the overlap counts once).
//!   3. The way is cut: both switch it off. PC `a` gets 20 more minutes of screen time (written while the service is stopped, as
//!      the tracker would write it). The cut lasts `<seconds of the cut>`. PC `a` shows the new time and PC `b` does not.
//!   4. The way is on again. After a phase the totals are equal again and hold the new 20 minutes.
//!
//! The result is the exit code (0: every check passed) and the lines `CHECK ok:` or `CHECK FAILED:` on the output.

use pulse_service::config::{Config, ZoneSource};
use pulse_service::Running;
use pulse_store::{Key, NewDetail, NewRow, OpenParams, Store};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The key of the tests (the same as `tests/common`): this program is for a test setup only.
const KEY: Key = [
    0x21, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09,
    0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, 0x10, 0x20,
];
const MIN: i64 = 60_000;
const HOUR: i64 = 3_600_000;
const DAY: i64 = 86_400_000;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

struct Room {
    tag: String,
    dir: PathBuf,
    share: PathBuf,
    way: PathBuf,
    phase: u64,
    cut: u64,
    failed: u32,
}

impl Room {
    fn other(&self) -> &'static str {
        if self.tag == "a" { "b" } else { "a" }
    }

    fn check(&mut self, what: &str, ok: bool, detail: &str) {
        if ok {
            println!("CHECK ok: {what}");
        } else {
            println!("CHECK FAILED: {what} ({detail})");
            self.failed += 1;
        }
    }

    /// A barrier: this PC writes its mark and waits for the mark of the other PC (at most 40 minutes).
    fn barrier(&self, name: &str) {
        let mine = self.share.join(format!("{name}.{}", self.tag));
        std::fs::write(&mine, b"here").expect("write a barrier mark");
        let other = self.share.join(format!("{name}.{}", self.other()));
        let end = Instant::now() + Duration::from_secs(40 * 60);
        while !other.exists() {
            if Instant::now() > end {
                eprintln!("the other room did not come to the barrier {name}");
                std::process::exit(3);
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    fn write_rows(&self, rows: &[(i64, i64)]) {
        let mut store = Store::open(&self.dir, &OpenParams::new(now_ms(), pulse_service::os::os_code(), "link-room").with_fixed_key(KEY)).expect("open the data file");
        let own = pulse_service::os::own_identity().expect("own identity");
        let user = store.user_for_system(own.sys_kind, &own.sys_id, now_ms()).expect("the person").id;
        for (start, secs) in rows {
            store
                .transaction(|t| t.save_closed_row(&NewRow { user, start_ms: *start, off_min: 0, detail: NewDetail::Screen }, start + secs * 1000, 0, None, None))
                .expect("write a screen row");
        }
        store.close().expect("close the data file");
    }

    fn start(&self) -> Running {
        let mut cfg = Config::user_mode(self.dir.clone());
        cfg.zone = ZoneSource::Fixed(0);
        cfg.fixed_key = Some(KEY);
        pulse_service::start(cfg).expect("the service starts")
    }
}

struct Door {
    conn: pulse_service::LocalConn,
    next: i64,
}

impl Door {
    fn new(svc: &Running) -> Door {
        let mut d = Door { conn: svc.attach_local(pulse_service::os::own_identity().expect("own identity")), next: 1 };
        d.call("hello", json!({ "door_version": 1, "client": "screen", "client_version": "3.0.0" }));
        d
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.conn.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string());
        let end = Instant::now() + Duration::from_secs(45);
        while Instant::now() < end {
            if let Some(v) = self.conn.recv(Duration::from_millis(200)) {
                if v.get("id") == Some(&json!(id)) {
                    return v;
                }
            }
        }
        panic!("no answer to {method}");
    }

    fn close(self) {
        self.conn.close();
    }
}

fn way(door: &mut Door, folder: &Path, on: bool) {
    let p = if on { json!({ "way": "folder", "on": true, "folder": folder.to_string_lossy() }) } else { json!({ "way": "folder", "on": false }) };
    let r = door.call("link.way_set", p);
    assert!(r.get("result").is_some(), "link.way_set failed: {r}");
}

/// The joint and the own totals of the last two days and today, in seconds, and the list of days.
fn totals(door: &mut Door) -> (i64, i64, Value) {
    let today = pulse_store::local_day(now_ms(), 0);
    let (from, to) = (pulse_store::day_text(today - 2), pulse_store::day_text(today));
    let joint = door.call("usage.range", json!({ "from": from, "to": to, "pcs": ["all"] }));
    let own = door.call("usage.range", json!({ "from": from, "to": to }));
    let get = |r: &Value| r["result"]["total_seconds"].as_i64().unwrap_or(-1);
    (get(&joint), get(&own), joint["result"]["days"].clone())
}

fn report(room: &Room, name: &str, joint: i64, own: i64, days: &Value) {
    let v = json!({ "joint": joint, "own": own, "days": days });
    std::fs::write(room.share.join(format!("{name}.{}.json", room.tag)), v.to_string()).expect("write a report");
}

fn read_report(room: &Room, name: &str) -> Value {
    let p = room.share.join(format!("{name}.{}.json", room.other()));
    serde_json::from_slice(&std::fs::read(&p).expect("read the report of the other room")).expect("the report is JSON")
}

fn main() {
    if std::env::var("PULSE_ROOM").ok().filter(|r| !r.is_empty()).is_none() {
        eprintln!("refused: this is not a test room (decision D4: no tool runs on a host)");
        std::process::exit(2);
    }
    let a: Vec<String> = std::env::args().collect();
    if a.len() != 7 || !matches!(a[1].as_str(), "a" | "b") {
        eprintln!("usage: link_room <a|b> <data folder> <share folder> <folder of the way> <seconds of a phase> <seconds of the cut>");
        std::process::exit(2);
    }
    let mut room = Room {
        tag: a[1].clone(),
        dir: PathBuf::from(&a[2]),
        share: PathBuf::from(&a[3]),
        way: PathBuf::from(&a[4]),
        phase: a[5].parse().expect("seconds of a phase"),
        cut: a[6].parse().expect("seconds of the cut"),
        failed: 0,
    };
    std::fs::create_dir_all(&room.dir).expect("make the data folder");
    // The rows of this PC. Today's screen time of a: 04:00 to 05:00 before now plus 20 minutes later; of b: half an hour
    // after a started, for an hour (30 minutes overlap). Yesterday has one row on each PC at another time.
    let now = now_ms();
    let base = now - (now % HOUR) - 6 * HOUR;
    let rows: Vec<(i64, i64)> = if room.tag == "a" {
        vec![(base, 3600), (base - DAY, 1800)]
    } else {
        vec![(base + 30 * MIN, 3600), (base - DAY + 2 * HOUR, 900)]
    };
    room.write_rows(&rows);
    // The union of the screen time of the two PCs: 90 minutes today and 45 minutes yesterday.
    let want_joint = (90 + 45) * 60;
    let own_a = (60 + 30) * 60;
    let own_b = (60 + 15) * 60;
    let want_own = if room.tag == "a" { own_a } else { own_b };

    // 1. Start, switch the way on, swap the cards.
    let svc = room.start();
    let mut door = Door::new(&svc);
    way(&mut door, &room.way, true);
    // The pairing with a code (spec/linking.md 4.2): room a shows the code, room b types it.
    if room.tag == "a" {
        let r = door.call("link.start", json!({ "kind": "self" }));
        let code = r["result"]["code"].as_str().unwrap_or_default().to_string();
        room.check("room a shows a code", code.len() == 9, &r.to_string());
        std::fs::write(room.share.join("code.txt"), code).expect("write the code");
    }
    room.barrier("code");
    if room.tag == "b" {
        let code = std::fs::read_to_string(room.share.join("code.txt")).expect("read the code");
        let began = Instant::now();
        let r = door.call("link.accept", json!({ "code": code.trim(), "kind": "self" }));
        room.check("the typed code links the two rooms", r.get("result").is_some(), &r.to_string());
        println!("RESULT b: link.accept answered after {} s", began.elapsed().as_secs());
    }
    room.barrier("linked");

    // 2. One phase of syncing, then the joint totals.
    let (_, own, _) = totals(&mut door);
    room.check("a PC read with no `pcs` shows only its own time", own == want_own, &format!("own {own}, want {want_own}"));
    std::thread::sleep(Duration::from_secs(room.phase));
    let (joint, own, days) = totals(&mut door);
    room.check("the joint total is the union of both PCs", joint == want_joint, &format!("joint {joint}, want {want_joint}"));
    room.check("this PC alone is not changed by the sync", own == want_own, &format!("own {own}, want {want_own}"));
    println!("RESULT {}: before the cut: joint {joint} s, own {own} s, days {days}", room.tag);
    report(&room, "r1", joint, own, &days);
    room.barrier("r1");
    let theirs = read_report(&room, "r1");
    room.check("both PCs have equal day totals", theirs["joint"] == json!(joint) && theirs["days"] == days, &format!("mine {days}, theirs {}", theirs["days"]));
    let list = door.call("link.list", json!({}));
    room.check("the list shows the other room as active", list["result"]["members"][0]["state"] == "active", &list.to_string());

    // 3. The way is cut for `cut` seconds. PC a gets 20 minutes of screen time while the service is stopped.
    way(&mut door, &room.way, false);
    door.close();
    svc.stop();
    room.barrier("cut");
    if room.tag == "a" {
        room.write_rows(&[(base + 3 * HOUR, 20 * 60)]);
    }
    let svc = room.start();
    let mut door = Door::new(&svc);
    println!("the way is cut for {} seconds", room.cut);
    std::thread::sleep(Duration::from_secs(room.cut));
    let (joint, own, days) = totals(&mut door);
    let (want_a, want_b) = (want_joint + 20 * 60, want_joint);
    let want = if room.tag == "a" { want_a } else { want_b };
    room.check("while the way is cut a PC shows what it has", joint == want, &format!("joint {joint}, want {want}"));
    println!("RESULT {}: after the cut ({} s): joint {joint} s, own {own} s, days {days}", room.tag, room.cut);
    report(&room, "r2", joint, own, &days);
    room.barrier("r2");
    let theirs = read_report(&room, "r2");
    room.check("while the way is cut the two PCs differ", theirs["joint"] != json!(joint), &format!("both show {joint}"));

    // 4. The way is on again. After a phase the totals are equal again and hold the new 20 minutes.
    way(&mut door, &room.way, true);
    room.barrier("back");
    // Poll until this PC holds the new time (at most one phase) and say how long it took.
    let began = Instant::now();
    let limit = Duration::from_secs(room.phase);
    while totals(&mut door).0 != want_a && began.elapsed() < limit {
        std::thread::sleep(Duration::from_secs(2));
    }
    println!("RESULT {}: catch-up after the way was on again: {} s", room.tag, began.elapsed().as_secs());
    let (joint, _, days) = totals(&mut door);
    room.check("after the cut both PCs hold the new time", joint == want_a, &format!("joint {joint}, want {want_a}"));
    println!("RESULT {}: after the catch-up: joint {joint} s, days {days}", room.tag);
    report(&room, "r3", joint, own, &days);
    room.barrier("r3");
    let theirs = read_report(&room, "r3");
    room.check("after the cut the day totals are equal again", theirs["joint"] == json!(joint) && theirs["days"] == days, &format!("mine {days}, theirs {}", theirs["days"]));
    door.close();
    svc.stop();
    room.barrier("end");
    println!("{}", if room.failed == 0 { "LINK ROOM: every check passed" } else { "LINK ROOM: a check failed" });
    std::process::exit(if room.failed == 0 { 0 } else { 1 });
}
