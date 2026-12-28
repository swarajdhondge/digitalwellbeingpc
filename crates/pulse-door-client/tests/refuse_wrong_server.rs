//! a client checks the server before it sends anything (door A). A server of the wrong kind must be
//! refused, and a server of the right kind must be served.

use pulse_door_client::{ServerMustBe, connect};
use std::io::ErrorKind;
use std::time::Duration;

#[cfg(unix)]
mod unix {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

    fn socket_path(tag: &str) -> PathBuf {
        // A short path: a Unix socket path may have at most 100 bytes.
        let p = std::env::temp_dir().join(format!("pdc-{}-{tag}.sock", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    /// A server that answers one line with "pong\n" and keeps what the client sent.
    fn serve_once(path: &PathBuf) -> std::thread::JoinHandle<Vec<u8>> {
        let listener = UnixListener::bind(path).expect("bind the test socket");
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().expect("accept");
            let mut got = Vec::new();
            let mut byte = [0u8; 1];
            while s.read(&mut byte).map(|n| n == 1).unwrap_or(false) {
                got.push(byte[0]);
                if byte[0] == b'\n' {
                    break;
                }
            }
            let _ = s.write_all(b"pong\n");
            got
        })
    }

    #[test]
    fn a_server_of_the_same_user_is_served() {
        let path = socket_path("same");
        let server = serve_once(&path);
        let door = connect(path.to_str().expect("utf8"), ServerMustBe::SameUser, Duration::from_secs(2)).expect("connect");
        let (mut reader, mut writer) = (door.reader().expect("reader"), door.writer().expect("writer"));
        writer.send("ping\n").expect("send");
        assert_eq!(reader.read_line().expect("read"), Some("pong".to_string()));
        assert_eq!(server.join().expect("server"), b"ping\n");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_server_of_the_wrong_kind_is_refused_and_gets_nothing() {
        if pulse_door_client::own_uid() == 0 {
            eprintln!("skipped: this test runs as root, so a root server is the right kind");
            return;
        }
        // The server of this test runs as the test's user. The client asks for a system service (root): wrong kind.
        let path = socket_path("wrong");
        let server = serve_once(&path);
        let err = match connect(path.to_str().expect("utf8"), ServerMustBe::SystemService, Duration::from_secs(2)) {
            Ok(_) => panic!("the client must refuse a server that does not run as root"),
            Err(e) => e,
        };
        assert_eq!(err.kind(), ErrorKind::PermissionDenied, "{err}");
        assert!(err.to_string().contains("not the Pulse service"), "{err}");
        // The refused client dropped the connection without a byte: the server's read ends at once.
        assert!(server.join().expect("server").is_empty(), "the refused client sent nothing");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn no_service_is_told_apart_from_a_wrong_service() {
        let missing = socket_path("missing");
        let err = connect(missing.to_str().expect("utf8"), ServerMustBe::SameUser, Duration::ZERO).err().expect("an error");
        assert_eq!(err.kind(), ErrorKind::NotFound, "{err}");
        // A stale socket file: nobody answers.
        let stale = socket_path("stale");
        drop(UnixListener::bind(&stale).expect("bind"));
        let err = connect(stale.to_str().expect("utf8"), ServerMustBe::SameUser, Duration::ZERO).err().expect("an error");
        assert_eq!(err.kind(), ErrorKind::ConnectionRefused, "{err}");
        let _ = std::fs::remove_file(&stale);
    }

    #[test]
    fn a_line_over_the_limit_is_an_error() {
        let path = socket_path("long");
        let listener = UnixListener::bind(&path).expect("bind");
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().expect("accept");
            let chunk = vec![b'a'; 65536];
            for _ in 0..20 {
                if s.write_all(&chunk).is_err() {
                    break;
                }
            }
        });
        let door = connect(path.to_str().expect("utf8"), ServerMustBe::SameUser, Duration::from_secs(2)).expect("connect");
        let err = door.reader().expect("reader").read_line().expect_err("too long");
        assert_eq!(err.kind(), ErrorKind::InvalidData, "{err}");
        drop(door);
        let _ = server.join();
        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use pulse_door_client::{own_session_id, own_sid_text, serve_one};

    /// A pipe held by a program of a normal user (session not 0) is not a system service.
    #[test]
    fn a_server_of_the_wrong_kind_is_refused() {
        if own_session_id().expect("session") == 0 {
            eprintln!("skipped: this test runs in session 0");
            return;
        }
        let name = format!(r"\\.\pipe\pulse3-test-wrongkind-{}-{}", own_sid_text().expect("sid"), std::process::id());
        let server = {
            let name = name.clone();
            std::thread::spawn(move || serve_one(&name, Duration::from_secs(10)))
        };
        let err = match connect(&name, ServerMustBe::SystemService, Duration::from_secs(5)) {
            Ok(_) => panic!("the client must refuse a pipe that is not held by a system service"),
            Err(e) => e,
        };
        assert_eq!(err.kind(), ErrorKind::PermissionDenied, "{err}");
        let _ = server.join();
    }

    #[test]
    fn a_server_of_the_same_user_is_served() {
        let name = format!(r"\\.\pipe\pulse3-test-sameuser-{}-{}", own_sid_text().expect("sid"), std::process::id());
        let server = {
            let name = name.clone();
            std::thread::spawn(move || serve_one(&name, Duration::from_secs(10)))
        };
        let door = connect(&name, ServerMustBe::SameUser, Duration::from_secs(5)).expect("connect");
        drop(door);
        let _ = server.join();
    }
}
