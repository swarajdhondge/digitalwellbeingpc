//! One shell for each user, on the Unix socket. (Windows has its own code: the mutex and the pipe; the
//! sandbox run the test script starts the real shell twice.)
#![cfg(unix)]

use pulse_shell::single::{Claim, claim};
use std::sync::mpsc::channel;
use std::time::Duration;

fn address(tag: &str) -> String {
    std::env::temp_dir().join(format!("ps-{}-{tag}.sock", std::process::id())).to_string_lossy().into_owned()
}

#[test]
fn a_second_start_hands_its_argument_to_the_first_shell() {
    let address = address("single");
    let (tx, rx) = channel();
    let first = claim(&address, "show", move |m| drop(tx.send(m))).unwrap();
    assert!(matches!(first, Claim::First(_)));
    let (tx2, _rx2) = channel::<String>();
    let second = claim(&address, "open limits", move |m| drop(tx2.send(m))).unwrap();
    assert!(matches!(second, Claim::Second));
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), "open limits");
    // And a third one, with no argument.
    let third = claim(&address, "show", |_| {}).unwrap();
    assert!(matches!(third, Claim::Second));
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), "show");
}

#[test]
fn a_socket_file_that_is_left_over_is_taken_over() {
    let address = address("stale");
    // A file from a shell that was killed: nobody answers on it.
    drop(std::os::unix::net::UnixListener::bind(&address).unwrap());
    assert!(std::path::Path::new(&address).exists());
    let first = claim(&address, "show", |_| {}).unwrap();
    assert!(matches!(first, Claim::First(_)));
}

#[test]
fn a_long_message_is_cut_and_a_control_character_is_dropped() {
    let address = address("long");
    let (tx, rx) = channel();
    let _first = claim(&address, "show", move |m| drop(tx.send(m))).unwrap();
    let long = format!("open {}\u{7}{}", "x".repeat(1000), "y");
    let second = claim(&address, &long, |_| {}).unwrap();
    assert!(matches!(second, Claim::Second));
    let got = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(got.len(), pulse_shell::single::MAX_MESSAGE);
    assert!(got.starts_with("open xxx") && !got.contains('\u{7}'));
}
