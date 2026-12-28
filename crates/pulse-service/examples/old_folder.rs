//! Makes a small synthetic 2.x data folder (`digital_wellbeing.db`) that ends on today's local date. It is the data of box 2.7
//! (the test script): Pulse 2.6.0 and Pulse 3 get the same days, and `pulse today` is compared in two languages.
//! It never reads real data.
//!
//!     old_folder --out <existing folder> [--days 14] [--end-days-ago 0]
//!
//! `--end-days-ago N` ends the days N days before today (makes a second, older history folder this way).

#[path = "../tests/common/old2x.rs"]
#[allow(dead_code)]
mod old2x;

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

fn arg(name: &str) -> Option<String> {
    let a: Vec<String> = std::env::args().collect();
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1)).cloned()
}

fn main() {
    let Some(out) = arg("--out") else {
        eprintln!("usage: old_folder --out <existing folder> [--days 14] [--end-days-ago 0]");
        std::process::exit(2);
    };
    let days: i64 = arg("--days").and_then(|d| d.parse().ok()).unwrap_or(14);
    let end_ago: i64 = arg("--end-days-ago").and_then(|d| d.parse().ok()).unwrap_or(0);
    let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let offset_min = i64::from(pulse_service::os::local_offset_min(now_ms));
    let today = (now_ms / 1000 + offset_min * 60).div_euclid(86_400) - end_ago;
    let facts = old2x::make_folder(&PathBuf::from(out), today, days);
    println!("made {} days, the last is {}", facts.len(), facts.last().map_or("-", |f| f.day.as_str()));
}
