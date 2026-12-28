//!: a flood at the door. Many clients that say nothing, or send junk, must not keep another client out.
//! The numbers print with `--nocapture`.
#![cfg(unix)]

mod common;

use common::*;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The two tests run the service inside this process, and a Linux process may hold 1024 handles. The idle test alone holds about a
/// thousand (200 clients, 4 to 5 handles each, both ends), so run together the tests used up the handles: the log could not open
/// its file for a line and the burst test counted 99 lines for 100 connections (test run 2026-12-17, no other room running).
/// One test at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

const HELLO: &str = r#"{"jsonrpc":"2.0","id":1,"method":"hello","params":{"door_version":1,"client":"cli","client_version":"3.0.0"}}"#;
const STATUS: &str = r#"{"jsonrpc":"2.0","id":2,"method":"status.get","params":{}}"#;

/// One new client: connect, hello, status.get. The time in ms, or the reason it failed.
fn new_client(addr: &str) -> Result<u128, String> {
    let t = Instant::now();
    let mut s = UnixStream::connect(addr).map_err(|e| format!("connect: {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok();
    writeln!(s, "{HELLO}").map_err(|e| format!("write: {e}"))?;
    writeln!(s, "{STATUS}").map_err(|e| format!("write: {e}"))?;
    let mut r = BufReader::new(s);
    for _ in 0..2 {
        let mut l = String::new();
        r.read_line(&mut l).map_err(|e| format!("read: {e}"))?;
        if l.is_empty() {
            return Err("closed".into());
        }
    }
    Ok(t.elapsed().as_millis())
}

/// Many clients send 50 junk lines each in one write, and a new client comes at once (no sleep): the service must answer it
/// quickly, and must log the close of a junk connection once, not once for each of its lines (an earlier step: 5000 lines made the
/// brain log 4200 times and hold the door for 100 ms in a Linux test machine).
#[test]
fn a_burst_of_junk_lines_is_cheap_and_logged_once_for_each_connection() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let rig = Rig::start("flood-burst");
    let addr = rig.svc().door_address().to_string();
    const CLIENTS: usize = 100;
    let mut held: Vec<UnixStream> = Vec::new();
    for i in 0..CLIENTS {
        held.push(UnixStream::connect(&addr).unwrap_or_else(|e| panic!("junk client {i} could not connect: {e}")));
    }
    for s in held.iter_mut() {
        let _ = s.write_all("{not json\n".repeat(50).as_bytes());
    }
    let ms = new_client(&addr).unwrap_or_else(|e| panic!("right after a junk burst a new client failed: {e}"));
    println!("FLOOD burst: new client answered in {ms} ms");
    assert!(ms <= 250, "right after a junk burst a new client waited {ms} ms");
    // Each junk connection is closed after its 8th junk line. The reader threads send their lines when they are scheduled, so
    // wait (at most 5 s) until every connection was closed, then look at the log: one line each, not one for each junk line.
    let count = |log: &str| log.matches("sent too many lines that are not calls").count();
    let read_log = || -> String {
        std::fs::read_dir(rig.dir.join("logs"))
            .expect("logs")
            .flatten()
            .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
            .collect()
    };
    let start = Instant::now();
    while count(&read_log()) < CLIENTS && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(50));
    }
    // Let the rest of the lines (if the service logged them) arrive before the count is final.
    std::thread::sleep(Duration::from_millis(300));
    let closed = count(&read_log());
    assert_eq!(closed, CLIENTS, "each junk connection is logged once ({closed} lines for {CLIENTS} connections)");
    drop(held);
    rig.stop();
}

/// Idle clients up to the limit and beyond, then clients that send junk. Another client must always get in and be answered.
/// On Linux the test machine allows 1024 handles per process (the test process holds both ends), so it opens 200 idle clients,
/// more than `MAX_OPEN`; elsewhere fewer, so that the handle limit of the test process is not the thing under test.
#[test]
fn idle_and_junk_clients_do_not_keep_another_client_out() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let rig = Rig::start("flood");
    let addr = rig.svc().door_address().to_string();
    let idle = if cfg!(target_os = "linux") { 200 } else { 40 };
    let mut held: Vec<UnixStream> = Vec::new();
    for i in 0..idle {
        held.push(UnixStream::connect(&addr).unwrap_or_else(|e| panic!("idle client {i} could not connect: {e}")));
    }
    std::thread::sleep(Duration::from_millis(300));
    let ms = new_client(&addr).unwrap_or_else(|e| panic!("with {idle} idle clients a new client failed: {e}"));
    println!("FLOOD idle={idle}: new client answered in {ms} ms");
    assert!(ms <= 250, "with {idle} idle clients a new client waited {ms} ms");
    for s in held.iter_mut().take(100) {
        let _ = s.write_all("{not json\n".repeat(50).as_bytes());
    }
    std::thread::sleep(Duration::from_millis(300));
    let ms = new_client(&addr).unwrap_or_else(|e| panic!("after junk a new client failed: {e}"));
    println!("FLOOD after junk: new client answered in {ms} ms");
    assert!(ms <= 250, "after junk a new client waited {ms} ms");
    // A client that sends junk is closed after MAX_BAD_LINES lines: it reads end of file.
    let mut j = UnixStream::connect(&addr).expect("junk client");
    j.set_read_timeout(Some(Duration::from_secs(5))).ok();
    j.write_all("{not json\n".repeat(20).as_bytes()).expect("write junk");
    let mut r = BufReader::new(j);
    let mut n = 0;
    loop {
        let mut l = String::new();
        match r.read_line(&mut l) {
            Ok(0) => break,
            Ok(_) => n += 1,
            Err(e) => panic!("the junk client was not closed: {e}"),
        }
    }
    assert!(n <= 9, "the junk client got {n} answers before it was closed");
    drop(held);
    rig.stop();
}
