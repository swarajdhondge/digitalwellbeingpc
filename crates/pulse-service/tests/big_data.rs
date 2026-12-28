//! (two measures that earlier gates gave to R4): one import of 1,000,000 rows and `usage.range` over 366 days.
//! The fixture (a 2.x file of 366 days with 2,732 rows each) is made at test time; it takes a few seconds. The import takes
//! about 1 minute on the Mac and Linux test machines and several minutes on Windows, so the test is `ignore`d and the test machines run it on purpose
//! (numbers on the line `BIGDATA`), on all three systems:
//!   a test machine (Windows):  `PULSE_TEST_ARGS="--ignored --nocapture one_million" PULSE_TEST_CRATES=pulse-service sh the project notes`
//!   Linux test machine:     `PULSE_ROOM_JOBS=2 PULSE_TEST_ARGS="--ignored --nocapture one_million" PULSE_TEST_CRATES=pulse-service sh the project notes`
//!   macOS test machine:       `PULSE_TEST_ARGS="--ignored --nocapture one_million" PULSE_TEST_CRATES=pulse-service sh the project notes`
//!
//! Bars: while the import runs, the door answers `status.get` with `importing` at least once a second (the longest gap between two
//! answers is at most 1000 ms); the working set of the process stays under 256 MB (it holds the service, the importer and this
//! test, not the 2.x file); a `usage.range` over 366 days answers in 100 ms or less (every one of 10 calls).

mod common;

use common::*;
use pulse_service::importer::StoreImporter;
use pulse_store::import::{ImportSource, LABEL_PULSE};
use serde_json::json;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const START: i64 = T0_UTC - 86_400_000;
const DAYS: i64 = 366;
const ROWS_PER_DAY: i64 = 2_732;

/// The working set (bytes) of this process now; None where the test cannot read it.
fn working_set() -> Option<u64> {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct Counters {
            cb: u32,
            page_fault_count: u32,
            peak_working_set_size: usize,
            working_set_size: usize,
            rest: [usize; 6],
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> isize;
            fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
        }
        let mut c = Counters { cb: std::mem::size_of::<Counters>() as u32, page_fault_count: 0, peak_working_set_size: 0, working_set_size: 0, rest: [0; 6] };
        // SAFETY: `c` is a valid PROCESS_MEMORY_COUNTERS (cb and the field order of the Windows header), the handle is the pseudo handle of this process.
        let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
        (ok != 0).then_some(c.working_set_size as u64)
    }
    #[cfg(target_os = "linux")]
    {
        let s = std::fs::read_to_string("/proc/self/statm").ok()?;
        let pages: u64 = s.split_whitespace().nth(1)?.parse().ok()?;
        Some(pages * 4096)
    }
    #[cfg(target_os = "macos")]
    {
        // `ps` gives the resident size in KB; no extra library is needed for the test.
        let out = std::process::Command::new("ps").args(["-o", "rss=", "-p", &std::process::id().to_string()]).output().ok()?;
        let kb: u64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
        Some(kb * 1024)
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

#[test]
#[ignore = "R4 finding 8: slow; run with --ignored (see the top of this file)"]
fn one_million_rows_import_and_a_366_day_range() {
    let old = test_dir("big-old");
    let t = Instant::now();
    let rows = old2x::make_big(&old, old2x::LAST_DAY, DAYS, ROWS_PER_DAY);
    let make_s = t.elapsed().as_secs_f64();
    assert!(rows >= 999_000, "rows {rows}");
    let data = test_dir("big-new");
    let clock = Arc::new(pulse_service::clock::TestClock::new(mono_of(START), START));
    let mut cfg = config(&data, &clock);
    cfg.import_sources = vec![ImportSource { label: LABEL_PULSE, dir: old.clone() }];
    cfg.importer = Box::new(StoreImporter::new());
    let own = pulse_service::os::own_identity().expect("own identity");
    let address = pulse_service::config::door_address_for_user(&data, &own);

    // The memory sampler: the working set every 20 ms from here to the end of the import.
    let base_ws = working_set().unwrap_or(0);
    let peak = Arc::new(AtomicU64::new(base_ws));
    let stop = Arc::new(AtomicBool::new(false));
    let sampler = {
        let (peak, stop) = (peak.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                if let Some(w) = working_set() {
                    peak.fetch_max(w, Ordering::SeqCst);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        })
    };

    let import_start = Instant::now();
    let starter = std::thread::spawn(move || pulse_service::start(cfg));
    let end = Instant::now() + Duration::from_secs(60);
    while !data.join("pulse3.db").exists() {
        assert!(Instant::now() < end, "the data file was not made");
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut door = Sock::connect(&address);
    // The first answer may wait for a long import step: `hello_wait_ms` is how long the door took to answer the first call.
    let asked_hello = Instant::now();
    let hello = door.req_within("hello", json!({ "door_version": 1, "client": "cli", "client_version": "3.0.0" }), 300).expect("an answer to hello in 300 s");
    let hello_wait = asked_hello.elapsed();
    assert!(hello.get("result").is_some(), "{hello}");
    // Ask `status.get` again and again while the import runs. Each answer is stamped; `importing` answers give the gaps.
    let mut importing = 0usize;
    let mut last: Option<Instant> = None;
    let mut worst_gap = Duration::ZERO;
    let mut worst_answer = Duration::ZERO;
    let first = Instant::now();
    while !starter.is_finished() {
        let asked = Instant::now();
        let Some(r) = door.req_within("status.get", json!({}), 300) else { panic!("no answer of the door in 300 s while the import runs") };
        let now = Instant::now();
        worst_answer = worst_answer.max(now - asked);
        if result_of(&r)["state"] == json!("importing") {
            importing += 1;
            worst_gap = worst_gap.max(now - last.unwrap_or(first));
            last = Some(now);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let rig_svc = starter.join().expect("the start thread").unwrap_or_else(|e| panic!("the service did not start: {e}"));
    let import_s = import_start.elapsed().as_secs_f64();
    stop.store(true, Ordering::SeqCst);
    sampler.join().expect("sampler");
    let peak_mb = peak.load(Ordering::SeqCst) as f64 / 1_048_576.0;

    // usage.range over 366 days, ten times; every answer is timed.
    let mut door = Sock::connect(&address);
    door.req("hello", json!({ "door_version": 1, "client": "cli", "client_version": "3.0.0" }));
    let from = "2025-12-12"; // 366 days that end on 2026-12-12 (LAST_DAY)
    let mut ms: Vec<f64> = Vec::new();
    let mut total = 0i64;
    for _ in 0..10 {
        let t = Instant::now();
        let r = door.req("usage.range", json!({ "from": from, "to": "2026-12-12" }));
        ms.push(t.elapsed().as_secs_f64() * 1000.0);
        total = result_of(&r)["total_seconds"].as_i64().unwrap_or_else(|| panic!("usage.range: {r}"));
    }
    let worst_ms = ms.iter().cloned().fold(0.0, f64::max);
    let median_ms = {
        let mut v = ms.clone();
        v.sort_by(|a, b| a.total_cmp(b));
        v[v.len() / 2]
    };
    println!(
        "BIGDATA rows={rows} make_s={make_s:.1} import_s={import_s:.1} hello_wait_ms={} importing_answers={importing} worst_gap_ms={} worst_answer_ms={} peak_ws_mb={peak_mb:.1} base_ws_mb={:.1} range_days={DAYS} range_total_seconds={total} range_median_ms={median_ms:.1} range_worst_ms={worst_ms:.1}",
        hello_wait.as_millis(),
        worst_gap.as_millis(),
        worst_answer.as_millis(),
        base_ws as f64 / 1_048_576.0
    );
    drop(door);
    rig_svc.stop();
    assert!(importing >= 1, "the door never answered `importing`");
    assert!(worst_gap <= Duration::from_millis(1000), "the longest gap between `importing` answers was {worst_gap:?}");
    if base_ws > 0 {
        assert!(peak_mb < 256.0, "the working set peaked at {peak_mb:.1} MB");
    }
    assert!(total >= DAYS * ROWS_PER_DAY * 8 * 99 / 100, "the 366 days are in the file: total {total}");
    assert!(worst_ms <= 100.0, "usage.range over 366 days took {worst_ms:.1} ms (bar 100 ms)");
}
