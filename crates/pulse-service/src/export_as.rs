//! An export that is written AS THE CALLER (door E.3, `data.export` steps 1 and 2, `data.export_for_pulse_2` point 3).
//!
//! In system mode the service runs as SYSTEM or root. A folder that a user names is the user's to write, not the service's: if the
//! service wrote there with its own rights, a standard user could make it create a file where the user may not (a link, a junction, a
//! folder of another user). So every file call of an export is made with the rights of the caller:
//!
//! - Windows: the thread that writes acts with the token of the pipe client (`os::as_caller`), then goes back.
//! - macOS and Linux: a short child process (the program of the service, the word `--export-as-caller`) starts with the user id, the group
//!   id and the groups of the caller, and writes there. The service never changes its own identity.
//!
//! The rules (steps 3 to 6) are one piece of code, [`run_as_self`], that runs under those rights in both cases: the folder must exist,
//! be a folder and not be inside the folders of Pulse; the files are made new, relative to the folder that was opened first, and no link
//! is followed; a refused write is `folder_not_writable`. Nothing in [`run_as_self`] knows about the service: it reads no data file.
//!
//! The data of the person is read by the service before, with its own rights, and handed over as plain bytes (`Job`).

use crate::errors::DoorError;
use pulse_store::{Export2xInput, Export2xReport, StoreError};
use std::path::{Path, PathBuf};

/// What an export asks the code that has the rights of the caller to do.
pub enum Job {
    /// `data.export` and `logs.export`: make these files, new, in the folder.
    Files { folder: String, pulse_folders: Vec<PathBuf>, files: Vec<(String, Vec<u8>)> },
    /// `data.export_for_pulse_2`: write the rows into the old data file of Pulse 2.x in `to`.
    Pulse2 {
        to: PathBuf,
        /// The data folder of Pulse 3, as the service sees it (links resolved): never a target.
        data_dir: Option<PathBuf>,
        dry_run: bool,
        /// Pulse 2.x runs for this person (the service asked the system, with its own rights).
        pulse2_running: bool,
        fail_after: Option<u64>,
        input: Export2xInput,
    },
}

/// What a finished job tells.
#[derive(Debug, PartialEq)]
pub enum Done {
    Files,
    Pulse2(Export2xReport),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultKind {
    BadParams,
    NotAllowed,
    Internal,
}

/// Why a job failed: the answer of the door, and a note for the log (never sent to the caller).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    pub kind: FaultKind,
    pub reason: String,
    pub note: String,
}

impl Fault {
    pub fn bad(reason: &str) -> Fault {
        Fault { kind: FaultKind::BadParams, reason: reason.to_string(), note: String::new() }
    }
    pub fn denied(reason: &str) -> Fault {
        Fault { kind: FaultKind::NotAllowed, reason: reason.to_string(), note: String::new() }
    }
    pub fn internal(note: impl Into<String>) -> Fault {
        Fault { kind: FaultKind::Internal, reason: String::new(), note: note.into() }
    }

    /// The error of the door. The sentences of the way back are those of the importer.
    pub fn door(&self) -> DoorError {
        match self.kind {
            FaultKind::BadParams => crate::importer::why(&self.reason),
            FaultKind::NotAllowed => DoorError::not_allowed(&self.reason),
            FaultKind::Internal => DoorError::internal(),
        }
    }

    fn from_store(e: &StoreError) -> Fault {
        match e {
            StoreError::Pulse2Running { .. } => Fault::bad("pulse2_running"),
            StoreError::Pulse2FileMissing { .. } => Fault::bad("file_missing"),
            StoreError::BadArgument(_) => Fault::bad("target_not_allowed"),
            e if e.is_not_writable() => Fault::denied("folder_not_writable"),
            e => Fault::internal(format!("the way back failed: {e}")),
        }
    }
}

/// A file name of an export: one plain name, so that a name never leaves the folder (no separator, no `:` that names a stream on Windows,
/// no `..`). The names of the service are `ScreenTimePeriods.csv` and `pulse-2026-12-12.log`.
pub fn valid_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// The folder of an export, checked with the rights of whoever runs this: an absolute path, it exists, it is a folder, and it is not
/// inside one of the folders of Pulse (steps 3 and 5). Returns the folder with its links resolved.
pub fn check_folder(folder: &str, pulse_folders: &[PathBuf]) -> Result<PathBuf, Fault> {
    let path = Path::new(folder);
    if !path.is_absolute() {
        return Err(Fault::bad("folder_not_absolute"));
    }
    let canon = match std::fs::canonicalize(path) {
        Ok(c) if c.is_dir() => c,
        Ok(_) | Err(_) => return Err(Fault::bad("folder_missing")),
    };
    if pulse_folders.iter().any(|f| canon.starts_with(f)) {
        return Err(Fault::denied("pulse_folder"));
    }
    Ok(canon)
}

/// The folders of Pulse that an export never goes into: the data folder and the folder of the program (links resolved).
pub fn pulse_folders(data_dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if let Ok(d) = std::fs::canonicalize(data_dir) {
        v.push(d);
    }
    if let Some(p) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).and_then(|p| std::fs::canonicalize(p).ok()) {
        v.push(p);
    }
    v
}

/// Run the job with the rights that this thread or process has now. Steps 3 to 6 of `data.export`.
pub fn run_as_self(job: &Job) -> Result<Done, Fault> {
    match job {
        Job::Files { folder, pulse_folders, files } => {
            let canon = check_folder(folder, pulse_folders)?;
            if let Some((bad, _)) = files.iter().find(|(n, _)| !valid_file_name(n)) {
                return Err(Fault::internal(format!("an export file has a name that is not plain: {bad:?}")));
            }
            let dir = folder_open::Opened::open(&canon).map_err(|e| match e.kind() {
                std::io::ErrorKind::PermissionDenied => Fault::denied("folder_not_writable"),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => Fault::bad("folder_missing"),
                _ => Fault::internal(format!("could not open the export folder: {e}")),
            })?;
            write_new_files(&dir, files).map(|()| Done::Files)
        }
        Job::Pulse2 { to, data_dir, dry_run, pulse2_running, fail_after, input } => {
            // The data folder of Pulse 3 is never a target, and neither is a folder that holds its data file.
            let canon = std::fs::canonicalize(to).ok();
            let same = canon.as_ref().zip(data_dir.as_ref()).is_some_and(|(a, b)| a == b);
            if same || to.join(pulse_store::DB_NAME).exists() {
                return Err(Fault::bad("target_not_allowed"));
            }
            if !to.join(pulse_store::import::OLD_DB_NAME).is_file() {
                return Err(Fault::bad("file_missing"));
            }
            if !*dry_run && *pulse2_running {
                return Err(Fault::bad("pulse2_running"));
            }
            pulse_store::apply_export_2x(input, to, *dry_run, *fail_after).map(Done::Pulse2).map_err(|e| Fault::from_store(&e))
        }
    }
}

/// Make the files, new, in the opened folder. Nothing is left of a half export: the files that this call made are taken back.
fn write_new_files(dir: &folder_open::Opened, files: &[(String, Vec<u8>)]) -> Result<(), Fault> {
    use std::io::Write;
    let mut made: Vec<&str> = Vec::new();
    for (name, bytes) in files {
        let result = dir.create_new(name).and_then(|mut f| f.write_all(bytes).and_then(|()| f.flush()));
        match result {
            Ok(()) => made.push(name),
            Err(e) => {
                let mut fault = match e.kind() {
                    std::io::ErrorKind::AlreadyExists => Fault::bad("file_exists"),
                    std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem => Fault::denied("folder_not_writable"),
                    _ => Fault::internal(format!("could not write an export file: {e}")),
                };
                // The file that failed may be half made (a full disk): it is ours, so it goes too.
                if e.kind() != std::io::ErrorKind::AlreadyExists {
                    made.push(name);
                }
                for n in made {
                    if let Err(re) = dir.remove(n) {
                        fault.note.push_str(&format!(" (could not take back {n}: {:?})", re.kind()));
                    }
                }
                return Err(fault);
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------------------------
// The folder that was opened first, and the files relative to it.

#[cfg(unix)]
mod folder_open {
    use std::ffi::{c_char, c_int, CString};
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::MetadataExt;
    use std::path::Path;

    #[cfg(target_os = "macos")]
    pub(super) mod flags {
        pub const O_CREAT: i32 = 0x200;
        pub const O_EXCL: i32 = 0x800;
        pub const O_NOFOLLOW: i32 = 0x100;
        pub const O_CLOEXEC: i32 = 0x0100_0000;
    }
    #[cfg(not(target_os = "macos"))]
    pub(super) mod flags {
        pub const O_CREAT: i32 = 0o100;
        pub const O_EXCL: i32 = 0o200;
        #[cfg(any(target_arch = "aarch64", target_arch = "arm"))]
        pub const O_NOFOLLOW: i32 = 0o100_000;
        #[cfg(not(any(target_arch = "aarch64", target_arch = "arm")))]
        pub const O_NOFOLLOW: i32 = 0o400_000;
        pub const O_CLOEXEC: i32 = 0o2_000_000;
    }
    pub(super) const O_WRONLY: i32 = 1;

    unsafe extern "C" {
        pub(super) fn openat(dirfd: c_int, path: *const c_char, flags: c_int, ...) -> c_int;
        fn unlinkat(dirfd: c_int, path: *const c_char, flags: c_int) -> c_int;
    }

    /// The folder, opened once. Every file call is relative to it (`openat`, `unlinkat`), so a link that is put in the path later is never
    /// followed.
    pub struct Opened {
        dir: File,
    }

    impl Opened {
        /// `canon` is the folder with its links resolved. It is opened, and it must be the same folder (device and number) that its
        /// path names without a link: a link put in its place between the check and now is refused.
        pub fn open(canon: &Path) -> io::Result<Opened> {
            let dir = File::open(canon)?;
            let meta = dir.metadata()?;
            let at_path = std::fs::symlink_metadata(canon)?;
            if !meta.is_dir() || !at_path.is_dir() || (meta.dev(), meta.ino()) != (at_path.dev(), at_path.ino()) {
                return Err(io::Error::new(io::ErrorKind::NotADirectory, "the export folder changed while it was opened"));
            }
            Ok(Opened { dir })
        }

        /// A new file for writing, mode 0600. It never opens a file that exists (`O_EXCL`) and never follows a link (`O_NOFOLLOW`).
        pub fn create_new(&self, name: &str) -> io::Result<File> {
            let c = CString::new(name).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a file name has a NUL"))?;
            let mode: u32 = 0o600;
            // SAFETY: the folder is a valid open descriptor; `c` is NUL ended; the mode is the one argument that O_CREAT reads.
            let fd = unsafe { openat(self.dir.as_raw_fd(), c.as_ptr(), O_WRONLY | flags::O_CREAT | flags::O_EXCL | flags::O_NOFOLLOW | flags::O_CLOEXEC, mode) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // SAFETY: `fd` is a descriptor that this call just made and nobody else owns.
            Ok(unsafe { File::from_raw_fd(fd) })
        }

        #[cfg(test)]
        pub fn raw_fd(&self) -> c_int {
            self.dir.as_raw_fd()
        }

        pub fn remove(&self, name: &str) -> io::Result<()> {
            let c = CString::new(name).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a file name has a NUL"))?;
            // SAFETY: the folder is a valid open descriptor; `c` is NUL ended; flags 0 remove a file, never a folder.
            if unsafe { unlinkat(self.dir.as_raw_fd(), c.as_ptr(), 0) } == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
        }
    }
}

#[cfg(windows)]
mod folder_open {
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::path::{Path, PathBuf};

    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_READ_ATTRIBUTES: u32 = 0x80;

    /// The folder, held open without the share right to delete or rename it, so that it cannot be moved or replaced by a link while the
    /// files are made. A file is made by the full path of that folder, with `CREATE_NEW` (which fails on a name that exists, a link
    /// included) and `FILE_FLAG_OPEN_REPARSE_POINT` (which never follows a link). Windows has no `openat` in the Win32 calls; a held
    /// folder handle gives the same guarantee for the path.
    pub struct Opened {
        _dir: File,
        path: PathBuf,
    }

    impl Opened {
        pub fn open(canon: &Path) -> io::Result<Opened> {
            let dir = OpenOptions::new()
                .access_mode(FILE_READ_ATTRIBUTES)
                .share_mode(FILE_SHARE_READ)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
                .open(canon)?;
            let meta = dir.metadata()?;
            if !meta.is_dir() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(io::Error::new(io::ErrorKind::NotADirectory, "the export folder is a link"));
            }
            Ok(Opened { _dir: dir, path: canon.to_path_buf() })
        }

        pub fn create_new(&self, name: &str) -> io::Result<File> {
            let path = self.path.join(name);
            match OpenOptions::new().write(true).create_new(true).custom_flags(FILE_FLAG_OPEN_REPARSE_POINT).open(&path) {
                // A name that is taken by a folder or a junction is "access denied" on Windows, not "exists": it is the same answer (nothing is
                // overwritten). `symlink_metadata` does not follow a link.
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied && std::fs::symlink_metadata(&path).is_ok() => {
                    Err(io::Error::new(io::ErrorKind::AlreadyExists, "a file or folder of that name exists"))
                }
                r => r,
            }
        }

        pub fn remove(&self, name: &str) -> io::Result<()> {
            std::fs::remove_file(self.path.join(name))
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------------------
// Windows: act as the caller on this thread.

/// Run the job as the caller. `who` is the identity of the connection, as the pipe gave it.
#[cfg(windows)]
pub fn run_as_caller(who: &crate::os::Identity, job: &Job) -> Result<Done, Fault> {
    let Some(imp) = who.impersonation.as_ref() else {
        return Err(Fault::denied("cannot_act_as_caller"));
    };
    match crate::os::as_caller(imp, || run_as_self(job)) {
        Ok(r) => r,
        Err(e) => Err(Fault::internal(format!("could not act as the caller: {e}"))),
    }
}

// ---------------------------------------------------------------------------------------------------------------------------------
// macOS and Linux: the child process.

/// The word that starts the child. `main` handles it before anything else starts.
pub const CHILD_WORD: &str = "--export-as-caller";

/// How long the child may work. A folder on a hanging network drive must not keep a job for ever.
#[cfg(unix)]
pub const CHILD_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);

/// Run the job as the caller in a child process that has the ids of the caller. `program` is the program of the service.
#[cfg(unix)]
pub fn run_as_caller(who: &crate::os::Identity, program: &Path, job: &Job) -> Result<Done, Fault> {
    let uid: u32 = who.sys_id.split(':').next().and_then(|u| u.parse().ok()).ok_or_else(|| Fault::internal("the caller has no user id"))?;
    child::run(program, uid, who.pid, job, CHILD_LIMIT)
}

/// The start of the child: `--export-as-caller`. Reads one job from the standard input, runs it with the rights it has, and writes the
/// answer to the standard output. It has been started with the ids of the caller; it checks that it does not run as root unless the
/// caller is root. Returns the exit code.
#[cfg(unix)]
pub fn child_main() -> i32 {
    child::main()
}

#[cfg(unix)]
mod child {
    use super::*;
    use serde_json::{json, Value};
    use std::io::{BufRead, BufReader, Read, Write};
    #[cfg(target_os = "linux")]
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// The largest header line and the largest payload that the child reads.
    const MAX_HEADER: u64 = 1 << 20;
    const MAX_PAYLOAD: u64 = 4 << 30;

    #[cfg(target_os = "linux")]
    unsafe extern "C" {
        fn setns(fd: i32, nstype: i32) -> i32;
    }
    #[cfg(target_os = "linux")]
    const CLONE_NEWNS: i32 = 0x0002_0000;

    fn request(uid: u32, job: &Job) -> Vec<u8> {
        let (header, payload) = match job {
            Job::Files { folder, pulse_folders, files } => {
                let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
                let sizes: Vec<usize> = files.iter().map(|(_, b)| b.len()).collect();
                let mut payload = Vec::new();
                for (_, b) in files {
                    payload.extend_from_slice(b);
                }
                let folders: Vec<String> = pulse_folders.iter().map(|p| p.to_string_lossy().into_owned()).collect();
                (json!({"op": "files", "uid": uid, "folder": folder, "pulse_folders": folders, "names": names, "sizes": sizes}), payload)
            }
            Job::Pulse2 { to, data_dir, dry_run, pulse2_running, fail_after, input } => {
                let payload = input.to_bytes();
                (
                    json!({
                        "op": "pulse2", "uid": uid, "to": to.to_string_lossy(), "data_dir": data_dir.as_ref().map(|d| d.to_string_lossy().into_owned()),
                        "dry_run": dry_run, "pulse2_running": pulse2_running, "fail_after": fail_after, "size": payload.len(),
                    }),
                    payload,
                )
            }
        };
        let mut out = serde_json::to_vec(&header).unwrap_or_default();
        out.push(b'\n');
        out.extend_from_slice(&payload);
        out
    }

    fn answer_of(r: &Result<Done, Fault>) -> Value {
        match r {
            Ok(Done::Files) => json!({"ok": true}),
            Ok(Done::Pulse2(rep)) => json!({"ok": true, "report": {
                "written": rep.written, "skipped_overlap": rep.skipped_overlap, "not_written": rep.not_written, "undo_copy": rep.undo_copy}}),
            Err(f) => json!({"ok": false, "kind": match f.kind {
                FaultKind::BadParams => "bad_params", FaultKind::NotAllowed => "not_allowed", FaultKind::Internal => "internal"},
                "reason": f.reason, "note": f.note}),
        }
    }

    fn done_of(v: &Value) -> Result<Done, Fault> {
        let bad = |what: &str| Fault::internal(format!("the child gave an answer that is not understood ({what})"));
        match v.get("ok").and_then(Value::as_bool) {
            Some(true) => match v.get("report") {
                None => Ok(Done::Files),
                Some(r) => {
                    let n = |k: &str| r.get(k).and_then(Value::as_u64).ok_or_else(|| bad(k));
                    Ok(Done::Pulse2(Export2xReport {
                        written: n("written")?,
                        skipped_overlap: n("skipped_overlap")?,
                        not_written: n("not_written")?,
                        undo_copy: r.get("undo_copy").and_then(Value::as_str).map(str::to_string),
                    }))
                }
            },
            Some(false) => {
                let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                let kind = match text("kind").as_str() {
                    "bad_params" => FaultKind::BadParams,
                    "not_allowed" => FaultKind::NotAllowed,
                    _ => FaultKind::Internal,
                };
                Err(Fault { kind, reason: text("reason"), note: text("note") })
            }
            None => Err(bad("ok")),
        }
    }

    /// Start the child with the rights of `uid` and run the job in it.
    pub(super) fn run(program: &Path, uid: u32, peer_pid: Option<u32>, job: &Job, limit: Duration) -> Result<Done, Fault> {
        use crate::os::{account_ids_of_uid, groups_of_account, running_ids};
        let (_, euid, _, _) = running_ids();
        let mut cmd = Command::new(program);
        cmd.arg(CHILD_WORD).env_clear().current_dir("/").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        // A service that does not run as root (a test) cannot become another user; it can only be the caller itself.
        #[allow(unused_mut)]
        let mut ns_fd: Option<std::fs::File> = None;
        if euid == 0 {
            let (name, gid) = account_ids_of_uid(uid).ok_or_else(|| Fault::internal(format!("the caller {uid} has no account")))?;
            let groups = groups_of_account(&name, gid).ok_or_else(|| Fault::internal(format!("the groups of the caller {uid} are not known")))?;
            // The service may see less of the PC than the caller does (Linux: `ProtectHome=yes` hides /home from the service). The child
            // joins the mount namespace of the process of the caller, so it sees the folders as the caller does, and drops the rights of
            // root right after. Only when that process is the caller's (the owner of /proc/<pid> is the caller) and is not in the
            // namespace of the service already.
            #[cfg(target_os = "linux")]
            {
                ns_fd = peer_pid.and_then(|pid| caller_namespace(pid, uid));
            }
            #[cfg(not(target_os = "linux"))]
            let _ = peer_pid;
            let ns_raw = ns_fd.as_ref().map(std::os::fd::AsRawFd::as_raw_fd);
            // SAFETY: the closure runs between fork and exec: it calls only `setns`, `setgroups`, `setgid`, `setuid` and `fcntl`
            // (`drop_to_account`), and it holds its own copy of the group list. The descriptor of the namespace is kept open until the
            // child has started.
            unsafe {
                cmd.pre_exec(move || {
                    #[cfg(target_os = "linux")]
                    if let Some(fd) = ns_raw {
                        // A failed join is not fatal: the child then sees the folders as the service does, still as the caller.
                        let _ = setns(fd, CLONE_NEWNS);
                    }
                    #[cfg(not(target_os = "linux"))]
                    let _ = ns_raw;
                    crate::os::drop_to_account(uid, gid, &groups)
                });
            }
        } else if uid != euid {
            return Err(Fault::internal("the service does not run as root, so it cannot write as another user"));
        }
        let bytes = request(uid, job);
        let mut child = cmd.spawn().map_err(|e| Fault::internal(format!("could not start the export child: {e}")))?;
        drop(ns_fd);
        let mut stdin = child.stdin.take().ok_or_else(|| Fault::internal("the export child has no input"))?;
        let mut stdout = child.stdout.take().ok_or_else(|| Fault::internal("the export child has no output"))?;
        let feeder = std::thread::spawn(move || {
            // A child that ends before it has read everything closes the pipe: that is its answer, not a fault of the writer.
            let _ = stdin.write_all(&bytes).and_then(|()| stdin.flush());
        });
        let reader = std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = stdout.by_ref().take(1 << 20).read_to_end(&mut text);
            text
        });
        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Ok(s),
                Ok(None) if start.elapsed() > limit => {
                    // The child is the caller's own process: ending it is the service's right (its parent).
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(Fault::internal("the export child took too long and was ended"));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(e) => break Err(Fault::internal(format!("could not wait for the export child: {e}"))),
            }
        };
        let _ = feeder.join();
        let text = reader.join().unwrap_or_default();
        let status = status?;
        let line = String::from_utf8_lossy(&text);
        match serde_json::from_str::<Value>(line.lines().next().unwrap_or("")) {
            Ok(v) => done_of(&v),
            Err(_) => Err(Fault::internal(format!("the export child gave no answer (it ended with {status})"))),
        }
    }

    /// The mount namespace of the process of the caller, opened for `setns`, when it is not the namespace of the service.
    #[cfg(target_os = "linux")]
    fn caller_namespace(pid: u32, uid: u32) -> Option<std::fs::File> {
        let dir = format!("/proc/{pid}");
        if std::fs::metadata(&dir).ok()?.uid() != uid {
            return None;
        }
        let theirs = std::fs::File::open(format!("{dir}/ns/mnt")).ok()?;
        // The same namespace as the service: nothing to join.
        let (a, b) = (theirs.metadata().ok()?, std::fs::metadata("/proc/self/ns/mnt").ok()?);
        if (a.dev(), a.ino()) == (b.dev(), b.ino()) {
            return None;
        }
        // The process may have ended while the file was opened: it must still be that process.
        (std::fs::metadata(&dir).ok()?.uid() == uid).then_some(theirs)
    }

    pub(super) fn main() -> i32 {
        use crate::os::running_ids;
        let fail = |note: &str| -> i32 {
            let f = Fault::internal(note);
            let _ = writeln!(std::io::stdout(), "{}", answer_of(&Err::<Done, Fault>(f)));
            0
        };
        let mut input = BufReader::new(std::io::stdin().lock());
        let mut line = String::new();
        if input.by_ref().take(MAX_HEADER).read_line(&mut line).is_err() || !line.ends_with('\n') {
            return fail("the request of the export child is not read");
        }
        let Ok(h) = serde_json::from_str::<Value>(&line) else { return fail("the request of the export child is not JSON") };
        // The child must have the rights that the service meant: the uid of the request, and root only for a request of root.
        let want = h.get("uid").and_then(Value::as_u64).and_then(|u| u32::try_from(u).ok());
        let (uid, euid, _, _) = running_ids();
        if want != Some(uid) || want != Some(euid) {
            return fail("the export child does not run with the user id of the caller");
        }
        let text = |k: &str| h.get(k).and_then(Value::as_str).map(str::to_string);
        let list = |k: &str| -> Vec<String> { h.get(k).and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default() };
        let read_exact = |input: &mut BufReader<std::io::StdinLock<'_>>, n: u64| -> Option<Vec<u8>> {
            if n > MAX_PAYLOAD {
                return None;
            }
            let mut v = Vec::new();
            input.by_ref().take(n).read_to_end(&mut v).ok().filter(|_| v.len() as u64 == n)?;
            Some(v)
        };
        let job = match h.get("op").and_then(Value::as_str) {
            Some("files") => {
                let (names, sizes) = (list("names"), h.get("sizes").and_then(Value::as_array).cloned().unwrap_or_default());
                if names.len() != sizes.len() {
                    return fail("the files of the request do not match their sizes");
                }
                let mut files = Vec::new();
                for (n, s) in names.into_iter().zip(sizes) {
                    let Some(bytes) = s.as_u64().and_then(|s| read_exact(&mut input, s)) else { return fail("a file of the request is cut") };
                    files.push((n, bytes));
                }
                Job::Files { folder: text("folder").unwrap_or_default(), pulse_folders: list("pulse_folders").into_iter().map(PathBuf::from).collect(), files }
            }
            Some("pulse2") => {
                let Some(bytes) = h.get("size").and_then(Value::as_u64).and_then(|s| read_exact(&mut input, s)) else { return fail("the rows of the request are cut") };
                let input = match Export2xInput::from_bytes(&bytes) {
                    Ok(i) => i,
                    Err(e) => return fail(&format!("the rows of the request are wrong: {e}")),
                };
                Job::Pulse2 {
                    to: PathBuf::from(text("to").unwrap_or_default()),
                    data_dir: text("data_dir").map(PathBuf::from),
                    dry_run: h.get("dry_run").and_then(Value::as_bool).unwrap_or(false),
                    pulse2_running: h.get("pulse2_running").and_then(Value::as_bool).unwrap_or(false),
                    fail_after: h.get("fail_after").and_then(Value::as_u64),
                    input,
                }
            }
            _ => return fail("the request of the export child names no job"),
        };
        let r = run_as_self(&job);
        let _ = writeln!(std::io::stdout(), "{}", answer_of(&r));
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("pulse-export-as-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("make the test folder");
        std::fs::canonicalize(&p).expect("resolve the test folder")
    }

    fn job(folder: &Path, pulse: &[PathBuf], names: &[&str]) -> Job {
        Job::Files {
            folder: folder.to_string_lossy().into_owned(),
            pulse_folders: pulse.to_vec(),
            files: names.iter().map(|n| (n.to_string(), format!("data of {n}").into_bytes())).collect(),
        }
    }

    #[test]
    fn file_names_are_one_plain_name() {
        for ok in ["ScreenTimePeriods.csv", "pulse-2026-12-12.log", "a_b-c.1"] {
            assert!(valid_file_name(ok), "{ok}");
        }
        for bad in ["", ".", "..", ".hidden", "a/b", "a\\b", "a:b", "a:stream", "..\\x", "x\0", "a b", &"x".repeat(201)] {
            assert!(!valid_file_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn the_folder_must_be_absolute_exist_be_a_folder_and_not_a_pulse_folder() {
        let dir = temp("rules");
        let file = dir.join("plain.txt");
        std::fs::write(&file, b"x").unwrap();
        let pulse = vec![dir.join("pulse")];
        std::fs::create_dir_all(dir.join("pulse").join("inner")).unwrap();
        let reason = |r: Result<PathBuf, Fault>| r.map(|_| "ok".to_string()).unwrap_or_else(|f| f.reason);
        assert_eq!(reason(check_folder("relative/path", &pulse)), "folder_not_absolute");
        assert_eq!(reason(check_folder(&dir.join("nope").to_string_lossy(), &pulse)), "folder_missing");
        assert_eq!(reason(check_folder(&file.to_string_lossy(), &pulse)), "folder_missing");
        assert_eq!(reason(check_folder(&dir.join("pulse").to_string_lossy(), &pulse)), "pulse_folder");
        assert_eq!(reason(check_folder(&dir.join("pulse").join("inner").to_string_lossy(), &pulse)), "pulse_folder");
        assert_eq!(reason(check_folder(&dir.to_string_lossy(), &pulse)), "ok");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_are_made_new_and_a_name_that_exists_stops_the_call_with_nothing_left() {
        let dir = temp("new");
        let done = run_as_self(&job(&dir, &[], &["a.csv", "b.csv"])).expect("the files are written");
        assert_eq!(done, Done::Files);
        assert_eq!(std::fs::read(dir.join("a.csv")).unwrap(), b"data of a.csv");
        // A second call finds the first file and stops; the file of the other call stays as it was, and no new file is made.
        let again = run_as_self(&job(&dir, &[], &["c.csv", "a.csv"])).unwrap_err();
        assert_eq!((again.kind, again.reason.as_str()), (FaultKind::BadParams, "file_exists"));
        assert!(!dir.join("c.csv").exists(), "the file that this call made is taken back");
        assert_eq!(std::fs::read(dir.join("a.csv")).unwrap(), b"data of a.csv");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_that_is_not_plain_is_refused_before_anything_is_made() {
        let dir = temp("names");
        let f = run_as_self(&job(&dir, &[], &["ok.csv", "../escape.csv"])).unwrap_err();
        assert_eq!(f.kind, FaultKind::Internal);
        assert!(!dir.join("ok.csv").exists());
        assert!(!dir.parent().unwrap().join("escape.csv").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_at_the_name_of_a_file_is_never_followed() {
        let dir = temp("link");
        let elsewhere = temp("link-target");
        let victim = elsewhere.join("victim.txt");
        // A dangling link and a link to a file that exists: neither is written through.
        std::os::unix::fs::symlink(&victim, dir.join("dangling.csv")).unwrap();
        std::fs::write(elsewhere.join("existing.txt"), b"keep").unwrap();
        std::os::unix::fs::symlink(elsewhere.join("existing.txt"), dir.join("existing.csv")).unwrap();
        for name in ["dangling.csv", "existing.csv"] {
            let f = run_as_self(&job(&dir, &[], &[name])).unwrap_err();
            assert_eq!((f.kind, f.reason.as_str()), (FaultKind::BadParams, "file_exists"), "{name}");
        }
        assert!(!victim.exists(), "nothing was made through the dangling link");
        assert_eq!(std::fs::read(elsewhere.join("existing.txt")).unwrap(), b"keep");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&elsewhere);
    }

    #[cfg(unix)]
    #[test]
    fn the_flag_that_refuses_a_link_is_the_right_number_on_this_system() {
        use std::ffi::CString;
        let dir = temp("flag");
        std::fs::write(dir.join("real.txt"), b"x").unwrap();
        std::os::unix::fs::symlink(dir.join("real.txt"), dir.join("link.txt")).unwrap();
        let opened = folder_open::Opened::open(&dir).unwrap();
        let name = CString::new("link.txt").unwrap();
        // Without O_CREAT: O_NOFOLLOW alone must refuse the link (ELOOP on Linux, ELOOP or EMLINK on macOS).
        // SAFETY: a valid directory descriptor and a NUL ended name; no mode is read without O_CREAT.
        let fd = unsafe { folder_open::openat(opened_fd(&opened), name.as_ptr(), folder_open::O_WRONLY | folder_open::flags::O_NOFOLLOW) };
        assert!(fd < 0, "O_NOFOLLOW must refuse a link");
        let plain = CString::new("real.txt").unwrap();
        // SAFETY: as above.
        let fd = unsafe { folder_open::openat(opened_fd(&opened), plain.as_ptr(), folder_open::O_WRONLY | folder_open::flags::O_NOFOLLOW) };
        assert!(fd >= 0, "O_NOFOLLOW must open a plain file");
        // SAFETY: the descriptor was just made here.
        drop(unsafe { <std::fs::File as std::os::fd::FromRawFd>::from_raw_fd(fd) });
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    fn opened_fd(o: &folder_open::Opened) -> i32 {
        o.raw_fd()
    }

    #[cfg(unix)]
    #[test]
    fn a_link_put_in_place_of_the_folder_is_refused() {
        let real = temp("swap-real");
        let holder = temp("swap-holder");
        let link = holder.join("folder");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        // `open` takes the path that `canonicalize` gave. If a link stands there instead, device and number differ, or it is not a folder.
        assert!(folder_open::Opened::open(&link).is_err(), "a link is not the folder that was checked");
        let _ = std::fs::remove_dir_all(&real);
        let _ = std::fs::remove_dir_all(&holder);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_the_caller_may_not_write_is_not_writable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("readonly");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let r = run_as_self(&job(&dir, &[], &["a.csv"]));
        // Root writes anywhere: the test only holds for a normal user (the test machines run it as one).
        if crate::os::running_ids().1 != 0 {
            let f = r.unwrap_err();
            assert_eq!((f.kind, f.reason.as_str()), (FaultKind::NotAllowed, "folder_not_writable"));
        }
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
