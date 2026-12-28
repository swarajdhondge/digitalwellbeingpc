//! Makes ONE day total of a light data folder wrong, to force the failed compare of the move to the full version (the test script). The light service must be stopped. It adds 1000 ms to `screen_ms` of every `day_total` row; a file with
//! no row gets one row for day 1. The move (`import.light`) makes every day total again from the rows and must refuse the file.
//!
//!     light_tamper --data <light data folder>

use pulse_store::{OpenParams, Store};
use std::time::{SystemTime, UNIX_EPOCH};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let Some(data) = a.iter().position(|x| x == "--data").and_then(|i| a.get(i + 1)) else {
        eprintln!("usage: light_tamper --data <light data folder>");
        std::process::exit(2);
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let store = match Store::open(std::path::Path::new(data), &OpenParams::new(now, 1, "light-tamper")) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("light_tamper: the file cannot be opened: {e}");
            std::process::exit(1);
        }
    };
    let conn = store.conn();
    let changed = match conn.execute("UPDATE day_total SET screen_ms = screen_ms + 1000", []) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("light_tamper: the update failed: {e}");
            std::process::exit(1);
        }
    };
    if changed == 0 {
        if let Err(e) = conn.execute("INSERT INTO day_total (user_id, day, dev, screen_ms) SELECT u.id, 1, d.dev, 1000 FROM user u, device d LIMIT 1", []) {
            eprintln!("light_tamper: the insert failed: {e}");
            std::process::exit(1);
        }
        println!("light_tamper: no day total existed; added one row for day 1");
    } else {
        println!("light_tamper: {changed} day total rows changed");
    }
}
