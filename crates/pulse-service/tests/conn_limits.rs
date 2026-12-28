//! Security review H3: in system mode one user cannot use up the places of the door. The connections have no real socket owner,
//! so a fake listener gives each connection the user that the test names (the accept loop and the reader threads are the real ones).
#![cfg(unix)]

mod common;

use pulse_service::conn::{accept_loop, MAX_OPEN, MAX_OPEN_PER_USER};
use pulse_service::log::Logger;
use pulse_service::os::Identity;
use pulse_service::transport::{Accepted, Closer, Listener};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Fake(Receiver<Accepted>);

impl Listener for Fake {
    fn accept(&mut self) -> std::io::Result<Option<Accepted>> {
        Ok(self.0.recv().ok())
    }
}

struct Shut(UnixStream);

impl Closer for Shut {
    fn close(&self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}

fn identity(user: &str) -> Identity {
    Identity { sys_kind: 3, sys_id: format!("{user}:{user}"), admin: false, account_admin: false, pid: None, audit_token: None, impersonation: None }
}

struct Door {
    feed: Sender<Accepted>,
    brain: Receiver<pulse_service::msg::Msg>,
}

impl Door {
    fn start(name: &str) -> Door {
        let (feed, rx) = channel();
        let (to_brain, brain) = channel();
        let dir = common::test_dir(name);
        let log = Arc::new(Logger::open(&dir, Box::new(|| (1_797_150_600_000, 60))));
        std::thread::spawn(move || {
            accept_loop(Box::new(Fake(rx)), to_brain, Arc::new(AtomicBool::new(false)), Arc::new(AtomicU64::new(1)), log, identity("svc"), true)
        });
        Door { feed, brain }
    }

    /// One client of `user` that has sent one whole line. The test end of the socket.
    fn client(&self, user: &str) -> UnixStream {
        let (mine, theirs) = UnixStream::pair().expect("a socket pair");
        let who = identity(user);
        let acc = Accepted {
            reader: Box::new(theirs.try_clone().expect("clone")),
            writer: Box::new(theirs.try_clone().expect("clone")),
            closer: Arc::new(Shut(theirs)),
            resolve: Box::new(move || Ok(who)),
        };
        self.feed.send(acc).expect("the accept loop runs");
        (&mine).write_all(b"{}\n").expect("write a line");
        mine
    }
}

/// True when the service closed the connection (the test end reads end of file), waiting at most 5 s.
fn closed(c: &UnixStream, wait: Duration) -> bool {
    c.set_read_timeout(Some(Duration::from_millis(50))).ok();
    let end = Instant::now() + wait;
    let mut b = [0u8; 256];
    while Instant::now() < end {
        match (&*c).read(&mut b) {
            Ok(0) => return true,
            Ok(_) => {}
            Err(_) => {}
        }
    }
    false
}

fn settle(door: &Door, lines: usize) {
    // Each client line gives one message to the brain; wait until the reader threads have handled them all.
    let end = Instant::now() + Duration::from_secs(10);
    let mut n = 0;
    while n < lines && Instant::now() < end {
        if door.brain.recv_timeout(Duration::from_millis(100)).is_ok_and(|m| matches!(m, pulse_service::msg::Msg::Line { .. })) {
            n += 1;
        }
    }
    assert_eq!(n, lines, "the lines reached the brain");
}

#[test]
fn one_user_cannot_hold_more_than_the_per_user_limit_and_another_user_still_gets_in() {
    let door = Door::start("conn-per-user");
    let flood: Vec<UnixStream> = (0..MAX_OPEN_PER_USER * 3).map(|_| door.client("mallory")).collect();
    let helper = door.client("anna");
    settle(&door, flood.len() + 1);
    let open = flood.iter().filter(|c| !closed(c, Duration::from_millis(200))).count();
    assert_eq!(open, MAX_OPEN_PER_USER, "the flooding user keeps at most the per-user limit");
    // The oldest were closed, the newest are open.
    assert!(closed(&flood[0], Duration::from_secs(1)), "the oldest connection of the user is closed");
    assert!(!closed(flood.last().expect("last"), Duration::from_millis(200)));
    assert!(!closed(&helper, Duration::from_millis(200)), "the other user is not touched");
}

/// Review 2026-12-20, door item 1: a flood of the same user never closes the connection of that user's helper.
#[test]
fn a_flood_never_closes_the_helper_connection() {
    let door = Door::start("conn-helper-kept");
    let helper = door.client("mallory");
    // The brain says the connection is a helper (as it does after a good `helper.hello`).
    let end = Instant::now() + Duration::from_secs(10);
    let mut marked = false;
    while !marked && Instant::now() < end {
        if let Ok(pulse_service::msg::Msg::Open(n)) = door.brain.recv_timeout(Duration::from_millis(100)) {
            n.is_helper.store(true, std::sync::atomic::Ordering::SeqCst);
            marked = true;
        }
    }
    assert!(marked, "the helper connection reached the brain");
    let flood: Vec<UnixStream> = (0..MAX_OPEN_PER_USER * 3).map(|_| door.client("mallory")).collect();
    settle(&door, flood.len() + 1);
    assert!(!closed(&helper, Duration::from_millis(300)), "the helper connection is the oldest, and it is not closed");
    let open = flood.iter().filter(|c| !closed(c, Duration::from_millis(100))).count();
    assert_eq!(open, MAX_OPEN_PER_USER - 1, "the flood gives up its own oldest connections, one place stays with the helper");
}

#[test]
fn when_every_place_is_used_a_new_client_takes_the_place_of_the_user_with_the_most() {
    let door = Door::start("conn-full");
    let per = MAX_OPEN_PER_USER;
    let users = MAX_OPEN / per;
    let mut held = Vec::new();
    for u in 0..users {
        for _ in 0..per {
            held.push(door.client(&format!("user{u}")));
        }
    }
    settle(&door, held.len());
    assert!(held.iter().all(|c| !closed(c, Duration::from_millis(5))), "every place is used and every connection is open");
    let newcomer = door.client("helper-user");
    settle(&door, 1);
    assert!(!closed(&newcomer, Duration::from_millis(300)), "a new client is not refused");
    let gone = held.iter().filter(|c| closed(c, Duration::from_millis(50))).count();
    assert_eq!(gone, 1, "exactly one old connection gave its place");
}

/// Security: the queue of the brain is bounded. Here nobody reads the queue, so the lines stay in it. A line over the
/// limit of the connection gets `busy` with its own `id`, and the connection stays open.
#[test]
fn lines_over_the_queue_limit_get_busy_and_the_connection_stays_open() {
    use pulse_service::msg::MAX_QUEUED_LINES_PER_CONN;
    let door = Door::start("conn-queue");
    let c = door.client("anna"); // one line of `{}` is in the queue already
    let extra = 20;
    for i in 0..(MAX_QUEUED_LINES_PER_CONN + extra) {
        (&c).write_all(format!("{{\"jsonrpc\":\"2.0\",\"id\":{},\"method\":\"status.get\",\"params\":{{}}}}\n", i + 100).as_bytes()).expect("write");
    }
    c.set_read_timeout(Some(Duration::from_secs(5))).ok();
    let mut reader = std::io::BufReader::new(&c);
    let mut busy = Vec::new();
    while busy.len() < extra + 1 {
        let mut l = String::new();
        std::io::BufRead::read_line(&mut reader, &mut l).expect("an answer");
        assert!(!l.is_empty(), "the connection was closed");
        let v: serde_json::Value = serde_json::from_str(&l).expect("json");
        assert_eq!(v["error"]["name"], "busy", "{l}");
        busy.push(v["id"].as_i64().expect("the id of the request"));
    }
    // 1 line was queued first, so MAX - 1 of the numbered lines fit and the rest are refused: ids from 100 + (MAX - 1) on.
    assert_eq!(busy[0], 100 + MAX_QUEUED_LINES_PER_CONN as i64 - 1, "{busy:?}");
    assert_eq!(busy.len(), extra + 1);
    drop(door);
}
