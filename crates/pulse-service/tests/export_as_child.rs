//! The short child process that writes an export as the caller (macOS and Linux, door E.3 `data.export` step 2), run as the real
//! program: `pulse-service --export-as-caller`. A test does not run as root, so the caller here is the user of the test itself; the
//! drop to another user is proved in the full install test machines (the test script).
#![cfg(unix)]

use pulse_service::export_as::{run_as_caller, Done, FaultKind, Job};
use std::path::{Path, PathBuf};

fn temp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("pulse-export-child-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).expect("make the test folder");
    std::fs::canonicalize(&p).expect("resolve the test folder")
}

fn files(folder: &Path, pulse: &[PathBuf], names: &[&str]) -> Job {
    Job::Files {
        folder: folder.to_string_lossy().into_owned(),
        pulse_folders: pulse.to_vec(),
        files: names.iter().map(|n| (n.to_string(), format!("data of {n}").into_bytes())).collect(),
    }
}

fn program() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_pulse-service"))
}

fn euid() -> u32 {
    pulse_service::os::running_ids().1
}

/// The request goes in, the files are made by the child, the answer comes back, and every rule of the folder holds in the child.
#[test]
fn the_child_writes_the_files_and_answers() {
    let who = pulse_service::os::own_identity().unwrap();
    let dir = temp("write");
    let done = run_as_caller(&who, &program(), &files(&dir, &[], &["a.csv", "b.csv"])).expect("the child writes");
    assert_eq!(done, Done::Files);
    assert_eq!(std::fs::read(dir.join("a.csv")).unwrap(), b"data of a.csv");
    assert_eq!(std::fs::read(dir.join("b.csv")).unwrap(), b"data of b.csv");
    // The files are the caller's own and closed to others (mode 0600).
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(dir.join("a.csv")).unwrap();
    assert_eq!((meta.uid(), meta.mode() & 0o777), (euid(), 0o600));

    let f = run_as_caller(&who, &program(), &files(&dir, &[], &["c.csv", "a.csv"])).unwrap_err();
    assert_eq!((f.kind, f.reason.as_str()), (FaultKind::BadParams, "file_exists"));
    assert!(!dir.join("c.csv").exists(), "a half export is taken back");
    let f = run_as_caller(&who, &program(), &files(&dir.join("missing"), &[], &["a.csv"])).unwrap_err();
    assert_eq!((f.kind, f.reason.as_str()), (FaultKind::BadParams, "folder_missing"));
    let f = run_as_caller(&who, &program(), &files(Path::new("relative"), &[], &["a.csv"])).unwrap_err();
    assert_eq!(f.reason, "folder_not_absolute");
    let f = run_as_caller(&who, &program(), &files(&dir, &[dir.clone()], &["d.csv"])).unwrap_err();
    assert_eq!((f.kind, f.reason.as_str()), (FaultKind::NotAllowed, "pulse_folder"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A link at the name of a file is never written through, also by the child.
#[test]
fn the_child_never_follows_a_link() {
    let who = pulse_service::os::own_identity().unwrap();
    let dir = temp("link");
    let elsewhere = temp("link-target");
    let victim = elsewhere.join("victim.txt");
    std::os::unix::fs::symlink(&victim, dir.join("dangling.csv")).unwrap();
    let f = run_as_caller(&who, &program(), &files(&dir, &[], &["dangling.csv"])).unwrap_err();
    assert_eq!((f.kind, f.reason.as_str()), (FaultKind::BadParams, "file_exists"));
    assert!(!victim.exists(), "nothing was made through the link");
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&elsewhere);
}

/// A service that does not run as root cannot write as another user: it refuses, it does not write as itself.
#[test]
fn a_service_that_is_not_root_does_not_write_for_another_user() {
    if euid() == 0 {
        return;
    }
    let mut other = pulse_service::os::own_identity().unwrap();
    other.sys_id = format!("{}:other", euid() + 1);
    let dir = temp("other");
    let f = run_as_caller(&other, &program(), &files(&dir, &[], &["a.csv"])).unwrap_err();
    assert_eq!(f.kind, FaultKind::Internal);
    assert!(!dir.join("a.csv").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The child refuses a request whose user id is not the one it runs as: a request that was meant for another user does nothing.
#[test]
fn the_child_refuses_a_request_for_another_user_id() {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    let dir = temp("uidcheck");
    let mut child = Command::new(program())
        .arg(pulse_service::export_as::CHILD_WORD)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the child");
    let wrong = euid() + 1;
    let header = format!("{{\"op\":\"files\",\"uid\":{wrong},\"folder\":{:?},\"pulse_folders\":[],\"names\":[\"a.csv\"],\"sizes\":[1]}}\nx", dir.to_string_lossy());
    child.stdin.take().unwrap().write_all(header.as_bytes()).unwrap();
    let mut out = String::new();
    child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    child.wait().unwrap();
    assert!(out.contains("\"ok\":false"), "{out}");
    assert!(!dir.join("a.csv").exists());
    let _ = std::fs::remove_dir_all(&dir);
}
