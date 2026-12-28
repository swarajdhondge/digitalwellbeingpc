//! Unix: macOS and Linux. The C calls are declared by hand (no `libc` crate decision).
#![allow(non_camel_case_types)]

use super::Identity;
use std::ffi::{c_char, c_int, c_long, CStr};
use std::io;
use std::os::fd::AsRawFd;
use std::sync::Mutex;

#[cfg(not(target_os = "macos"))]
#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

/// `struct tm` has the same layout on macOS and on Linux (glibc and musl).
#[repr(C)]
struct Tm {
    tm_sec: c_int,
    tm_min: c_int,
    tm_hour: c_int,
    tm_mday: c_int,
    tm_mon: c_int,
    tm_year: c_int,
    tm_wday: c_int,
    tm_yday: c_int,
    tm_isdst: c_int,
    tm_gmtoff: c_long,
    tm_zone: *const c_char,
}

/// The first four fields of `struct passwd` are the same on macOS, glibc and musl: the name, the password (not read), the uid and the
/// primary gid. Only these are read.
#[repr(C)]
struct PasswdHead {
    pw_name: *const c_char,
    pw_passwd: *const c_char,
    pw_uid: u32,
    pw_gid: u32,
}

#[cfg(target_os = "macos")]
#[repr(C)]
struct MachTimebase {
    numer: u32,
    denom: u32,
}

unsafe extern "C" {
    fn geteuid() -> u32;
    fn getpwuid(uid: u32) -> *const PasswdHead;
    fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    fn tzset();
}

unsafe extern "C" {
    fn kill(pid: c_int, sig: c_int) -> c_int;
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    /// libproc: the process ids (the buffer holds `size` bytes; the answer is the number of bytes used).
    fn proc_listallpids(buffer: *mut std::ffi::c_void, size: c_int) -> c_int;
    /// libproc: information about a process (`PROC_PIDT_SHORTBSDINFO` is 13).
    fn proc_pidinfo(pid: c_int, flavor: c_int, arg: u64, buffer: *mut std::ffi::c_void, size: c_int) -> c_int;
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn getpeereid(fd: c_int, euid: *mut u32, egid: *mut u32) -> c_int;
    fn mach_continuous_time() -> u64;
    fn mach_timebase_info(info: *mut MachTimebase) -> c_int;
    /// libproc: the path of the program of a process.
    fn proc_pidpath(pid: c_int, buffer: *mut std::ffi::c_void, size: u32) -> c_int;
}

#[cfg(not(target_os = "macos"))]
unsafe extern "C" {
    fn clock_gettime(clock: c_int, ts: *mut Timespec) -> c_int;
}

unsafe extern "C" {
    fn getsockopt(fd: c_int, level: c_int, name: c_int, val: *mut std::ffi::c_void, len: *mut u32) -> c_int;
}

/// The monotonic clock of the system in milliseconds. It counts the time asleep and never jumps: macOS
/// `mach_continuous_time`, Linux `CLOCK_BOOTTIME` (door E.6).
pub fn mono_ms() -> u64 {
    #[cfg(target_os = "macos")]
    {
        let mut tb = MachTimebase { numer: 0, denom: 0 };
        // SAFETY: `tb` is a valid out pointer for the call.
        unsafe { mach_timebase_info(&mut tb) };
        let (numer, denom) = if tb.denom == 0 { (1, 1) } else { (u128::from(tb.numer), u128::from(tb.denom)) };
        // SAFETY: a call with no arguments.
        let ticks = u128::from(unsafe { mach_continuous_time() });
        (ticks * numer / denom / 1_000_000) as u64
    }
    #[cfg(not(target_os = "macos"))]
    {
        const CLOCK_BOOTTIME: c_int = 7;
        let mut ts = Timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: `ts` is a valid out pointer for the call.
        let rc = unsafe { clock_gettime(CLOCK_BOOTTIME, &mut ts) };
        if rc != 0 {
            // CLOCK_BOOTTIME exists on every Linux that Pulse supports; a failure is a broken system.
            panic!("clock_gettime(CLOCK_BOOTTIME) failed: {}", io::Error::last_os_error());
        }
        (ts.tv_sec as u64) * 1000 + (ts.tv_nsec as u64) / 1_000_000
    }
}

/// The offset of the PC's time zone for a UTC moment, in minutes that local time is ahead of UTC. It uses the
/// zone database of the system (`localtime_r`). A moment that the system cannot convert gives 0.
pub fn local_offset_min(utc_ms: i64) -> i32 {
    let t = utc_ms.div_euclid(1000);
    let mut tm = Tm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: std::ptr::null(),
    };
    // SAFETY: `t` and `tm` are valid for the call; `localtime_r` is thread safe.
    let r = unsafe { localtime_r(&t, &mut tm) };
    if r.is_null() { 0 } else { (tm.tm_gmtoff / 60) as i32 }
}

/// Read the time zone of the PC again. `localtime_r` keeps the zone that it read first; after a `zone_change` or a
/// `clock_change` event of the helper the service calls this, so that the offset of the new zone is used.
pub fn refresh_zone() {
    // SAFETY: a call with no arguments; it only re-reads the zone of the process.
    unsafe { tzset() };
}

static PASSWD_LOCK: Mutex<()> = Mutex::new(());

/// How long a name found for a uid is kept. On macOS `getpwuid` asks the directory service (an XPC round trip, about a millisecond)
/// and one lock serialises the calls: 128 new connections of one user, each asking for the same name, held the first
/// call of another client for 260 ms (Mac full install check F2). A short keep makes it one lookup for the burst.
const NAME_KEEP: std::time::Duration = std::time::Duration::from_secs(30);

static NAME_CACHE: Mutex<Option<std::collections::HashMap<u32, (std::time::Instant, String)>>> = Mutex::new(None);

fn name_of_uid(uid: u32) -> String {
    let _guard = PASSWD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // The lock is held for the look-up too, so the connections of a burst wait for the first answer and then take it from here.
    if let Some((at, name)) = NAME_CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|m| m.get(&uid)) {
        if at.elapsed() < NAME_KEEP {
            return name.clone();
        }
    }
    let name = name_of_uid_uncached(uid);
    // A name that the system does not know is not kept: the account may be made a moment later.
    if name != "unknown" {
        NAME_CACHE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(uid, (std::time::Instant::now(), name.clone()));
    }
    name
}

fn name_of_uid_uncached(uid: u32) -> String {
    // SAFETY: `getpwuid` is not thread safe; the lock above serialises our calls. The result is read at once.
    let p = unsafe { getpwuid(uid) };
    if p.is_null() {
        return "unknown".to_string();
    }
    // SAFETY: `p` points to a `struct passwd` whose first field is the name (a NUL ended string).
    let name = unsafe { (*p).pw_name };
    if name.is_null() {
        return "unknown".to_string();
    }
    // SAFETY: the name is a NUL ended string owned by the C library; it is copied before the lock is released.
    unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned()
}

fn identity_of_uid(uid: u32) -> Identity {
    Identity { sys_kind: super::os_code(), sys_id: format!("{uid}:{}", name_of_uid(uid)), admin: uid == 0, account_admin: uid == 0, pid: None, audit_token: None, impersonation: None }
}

/// The account name and the primary group of a uid, as the system tells them now (not from the cache), or None for a uid that has no account.
/// `export_as` drops to these ids to write an export as the caller (door E.3, `data.export`, step 2).
pub fn account_ids_of_uid(uid: u32) -> Option<(String, u32)> {
    let _guard = PASSWD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: `getpwuid` is not thread safe; the lock above serialises our calls. The result is read at once.
    let p = unsafe { getpwuid(uid) };
    if p.is_null() {
        return None;
    }
    // SAFETY: `p` points to a `struct passwd` that starts with these four fields on every system that Pulse runs on.
    let (name, pw_uid, gid) = unsafe { ((*p).pw_name, (*p).pw_uid, (*p).pw_gid) };
    if name.is_null() || pw_uid != uid {
        return None;
    }
    // SAFETY: the name is a NUL ended string owned by the C library; it is copied before the lock is released.
    Some((unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned(), gid))
}

unsafe extern "C" {
    fn getgrouplist(user: *const c_char, group: u32, groups: *mut u32, ngroups: *mut c_int) -> c_int;
    fn setuid(uid: u32) -> c_int;
    fn setgid(gid: u32) -> c_int;
    fn getuid() -> u32;
    fn getgid() -> u32;
    fn getegid() -> u32;
    fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
}
#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn setgroups(n: c_int, list: *const u32) -> c_int;
}
#[cfg(not(target_os = "macos"))]
unsafe extern "C" {
    fn setgroups(n: usize, list: *const u32) -> c_int;
}

/// The groups of an account as the login would give them: the primary group and the others (`getgrouplist`). At most 16 on macOS (the
/// limit of `setgroups` there); a group that does not fit is left out, which gives the child less rights, never more.
pub fn groups_of_account(name: &str, gid: u32) -> Option<Vec<u32>> {
    let c = std::ffi::CString::new(name).ok()?;
    let mut n: c_int = 64;
    for _ in 0..4 {
        let mut buf = vec![0u32; n as usize];
        let mut got = n;
        // SAFETY: `c` is NUL ended; `buf` holds `got` entries and `got` is the number of entries in it.
        let rc = unsafe { getgrouplist(c.as_ptr(), gid, buf.as_mut_ptr(), &mut got) };
        if rc >= 0 {
            buf.truncate(got.max(0) as usize);
            if cfg!(target_os = "macos") {
                buf.truncate(16);
            }
            if !buf.contains(&gid) {
                buf.insert(0, gid);
            }
            return Some(buf);
        }
        // Too small: `got` holds the number that is needed.
        n = got.max(n * 2);
    }
    None
}

/// The ids that this process runs with now: (uid, euid, gid, egid).
pub fn running_ids() -> (u32, u32, u32, u32) {
    // SAFETY: calls with no arguments.
    unsafe { (getuid(), geteuid(), getgid(), getegid()) }
}

/// Give up the rights of root and take those of an account: the groups, then the group, then the user, and a check that root cannot be
/// taken back. It uses only `setgroups`, `setgid`, `setuid` and `fcntl`, which are safe to call between `fork` and `exec` (it runs in
/// `pre_exec`): no allocation. Every file number from 3 up is marked close-on-exec, so a file that a C library opened without the mark
/// (the data file of the PC) does not reach the child.
pub fn drop_to_account(uid: u32, gid: u32, groups: &[u32]) -> io::Result<()> {
    const F_SETFD: c_int = 2;
    const FD_CLOEXEC: c_int = 1;
    for fd in 3..4096 {
        // SAFETY: a plain call; a number that is not open gives an error that is ignored.
        unsafe { fcntl(fd, F_SETFD, FD_CLOEXEC) };
    }
    // SAFETY: `groups` is a valid list of `groups.len` group ids.
    if unsafe { setgroups(groups.len() as _, groups.as_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: plain calls with a number.
    if unsafe { setgid(gid) } != 0 || unsafe { setuid(uid) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: calls with no arguments.
    let ids = unsafe { (getuid(), geteuid(), getgid(), getegid()) };
    if ids != (uid, uid, gid, gid) {
        return Err(io::Error::other("the ids of the child are not those of the caller"));
    }
    // A caller that is not root must not be able to become root again.
    // SAFETY: a plain call with a number.
    if uid != 0 && unsafe { setuid(0) } == 0 {
        return Err(io::Error::other("the child could take root back"));
    }
    Ok(())
}

/// The account name of a system id (`501:anna` gives `anna`), or None when the id has no name part (`family.users`).
pub fn account_name_of(sys_id: &str) -> Option<String> {
    sys_id.split_once(':').map(|(_, n)| n.to_string()).filter(|n| !n.is_empty())
}

/// Is the account an administrator? uid 0, or a member of the group that gives the right to administer the PC:
/// `admin` on macOS, `sudo`, `wheel` or `admin` on Linux. The groups come from `id -Gn`, which asks the system as the login does
/// (on macOS the groups are not all in `/etc/group`). A name that the system does not know is no administrator.
pub fn account_is_admin(who: &Identity) -> bool {
    if who.account_admin {
        return true;
    }
    let Some((_, name)) = who.sys_id.split_once(':') else { return false };
    if name.is_empty() || name.starts_with('-') || name.contains('\0') {
        return false;
    }
    let out = match std::process::Command::new("/usr/bin/id").arg("-Gn").arg(name).stdin(std::process::Stdio::null()).output() {
        Ok(o) if o.status.success() => o,
        _ => return false,
    };
    String::from_utf8_lossy(&out.stdout).split_whitespace().any(|g| matches!(g, "admin" | "sudo" | "wheel"))
}

/// The user that runs this program.
pub fn own_identity() -> io::Result<Identity> {
    // SAFETY: a call with no arguments.
    Ok(identity_of_uid(unsafe { geteuid() }))
}

/// The user on the other end of a Unix socket, read from the socket itself (never from a message).
pub fn peer_identity(stream: &impl AsRawFd) -> io::Result<Identity> {
    let fd = stream.as_raw_fd();
    #[cfg(target_os = "macos")]
    {
        let (mut uid, mut gid) = (0u32, 0u32);
        // SAFETY: `fd` is a valid socket and the out pointers are valid.
        if unsafe { getpeereid(fd, &mut uid, &mut gid) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // LOCAL_PEERPID (level SOL_LOCAL): the process that made the connection.
        const SOL_LOCAL: c_int = 0;
        const LOCAL_PEERPID: c_int = 2;
        let mut pid: c_int = 0;
        let mut len = size_of::<c_int>() as u32;
        // SAFETY: `fd` is a valid socket; `pid` and `len` are valid and `len` is the size of `pid`.
        let rc = unsafe { getsockopt(fd, SOL_LOCAL, LOCAL_PEERPID, &mut pid as *mut c_int as *mut std::ffi::c_void, &mut len) };
        let mut id = identity_of_uid(uid);
        id.pid = (rc == 0 && pid > 0).then_some(pid as u32);
        id.audit_token = super::mac_sig::peer_token(fd);
        Ok(id)
    }
    #[cfg(not(target_os = "macos"))]
    {
        #[repr(C)]
        struct Ucred {
            pid: i32,
            uid: u32,
            gid: u32,
        }
        const SOL_SOCKET: c_int = 1;
        const SO_PEERCRED: c_int = 17;
        let mut cred = Ucred { pid: 0, uid: 0, gid: 0 };
        let mut len = size_of::<Ucred>() as u32;
        // SAFETY: `fd` is a valid socket; `cred` and `len` are valid and `len` is the size of `cred`.
        let rc = unsafe { getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &mut cred as *mut Ucred as *mut std::ffi::c_void, &mut len) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut id = identity_of_uid(cred.uid);
        id.pid = u32::try_from(cred.pid).ok().filter(|p| *p > 0);
        Ok(id)
    }
}

/// The program file of a process, as the system tells it (never from a message). Linux: `/proc/<pid>/exe`. macOS:
/// `proc_pidpath`. None when the process is gone or the system does not say.
pub fn exe_of_pid(pid: u32) -> Option<std::path::PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut buf = vec![0u8; 4096];
        // SAFETY: the buffer is valid for its length; the call writes at most that many bytes.
        let n = unsafe { proc_pidpath(pid as c_int, buf.as_mut_ptr() as *mut std::ffi::c_void, buf.len() as u32) };
        if n <= 0 {
            return None;
        }
        buf.truncate(n as usize);
        Some(std::path::PathBuf::from(String::from_utf8_lossy(&buf).into_owned()))
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::fs::read_link(format!("/proc/{pid}/exe")).ok()
    }
}

/// The number that the system gives the session of this program (the uid on Unix; the helper reports its own).
pub fn own_session_id() -> String {
    // SAFETY: a call with no arguments.
    unsafe { geteuid() }.to_string()
}

/// Pulse 2.x exists on Windows only (data-format 8.2 step 1); here the old file is checked for a lock instead.
pub fn pulse2_running(_sid: &str) -> bool {
    false
}

// ---------------------------------------------------------------------------------------------------------------------
// The end of a system service: launchd and systemd stop it with SIGTERM. The handler only sets a flag; a thread of its own sees
// the flag and asks the service to stop, so the data file is closed cleanly (data-format 4.3).

static TERMINATE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn on_terminate(_signal: c_int) {
    TERMINATE.store(true, std::sync::atomic::Ordering::SeqCst);
}

unsafe extern "C" {
    fn signal(signum: c_int, handler: usize) -> usize;
}

/// Stop the service when the system sends SIGTERM or SIGINT. The thread ends after it has asked once.
pub fn stop_on_terminate(stop: crate::StopHandle) {
    const SIGINT: c_int = 2;
    const SIGTERM: c_int = 15;
    // SAFETY: `on_terminate` only stores to an atomic, which is safe in a signal handler.
    unsafe {
        signal(SIGINT, on_terminate as extern "C" fn(c_int) as usize);
        signal(SIGTERM, on_terminate as extern "C" fn(c_int) as usize);
    }
    let spawned = std::thread::Builder::new().name("pulse-terminate".to_string()).spawn(move || {
        while !TERMINATE.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        stop.stop();
    });
    if let Err(e) = spawned {
        eprintln!("Pulse could not watch for the end signal of the system: {e}");
    }
}

/// Every running program with its file and its user. A process that vanishes while the list is made is left out.
/// Linux: `/proc`. macOS: libproc.
pub fn processes() -> Vec<super::ProcInfo> {
    let mut out = Vec::new();
    #[cfg(target_os = "macos")]
    {
        // SAFETY: a null buffer asks for the size; the second call gets a buffer of that size (plus room for new processes).
        let bytes = unsafe { proc_listallpids(std::ptr::null_mut(), 0) };
        if bytes <= 0 {
            return out;
        }
        let mut pids = vec![0i32; bytes as usize / 4 + 64];
        // SAFETY: the buffer is valid for the size given.
        let used = unsafe { proc_listallpids(pids.as_mut_ptr() as *mut std::ffi::c_void, (pids.len() * 4) as c_int) };
        if used <= 0 {
            return out;
        }
        pids.truncate(used as usize / 4);
        for pid in pids.into_iter().filter(|p| *p > 0) {
            let mut info = [0u8; 64];
            // SAFETY: `proc_bsdshortinfo` is 64 bytes; the buffer has that size.
            let n = unsafe { proc_pidinfo(pid, 13, 0, info.as_mut_ptr() as *mut std::ffi::c_void, 64) };
            if n < 40 {
                continue;
            }
            // The user id is at byte 36 (four ids, the 16 byte command, the flags).
            let uid = u32::from_ne_bytes([info[36], info[37], info[38], info[39]]);
            if let Some(exe) = exe_of_pid(pid as u32) {
                let exe = exe.to_string_lossy().into_owned();
                let ids = mac_ids(&exe);
                out.push(super::ProcInfo { pid: pid as u32, exe, owner: uid.to_string(), ids });
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(dir) = std::fs::read_dir("/proc") else { return out };
        for e in dir.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
            let (Some(exe), Ok(meta)) = (exe_of_pid(pid), std::fs::metadata(e.path())) else { continue };
            // The inode of the program file (read through the process, so a moved or deleted file still answers).
            let ids = std::fs::metadata(format!("/proc/{pid}/exe")).map(|m| vec![format!("inode:{}:{}", m.dev(), m.ino())]).unwrap_or_default();
            out.push(super::ProcInfo { pid, exe: exe.to_string_lossy().into_owned(), owner: meta.uid().to_string(), ids });
        }
    }
    out
}

/// The identity tokens of a program file on macOS: the signing id and the inode. The signing id is read once for each
/// file (the cache is keyed by device, inode and change time) because the list is made every 5 s while an app is held.
#[cfg(target_os = "macos")]
fn mac_ids(exe: &str) -> Vec<String> {
    use std::collections::HashMap;
    use std::os::unix::fs::MetadataExt;
    use std::sync::OnceLock;
    static CACHE: OnceLock<Mutex<HashMap<(u64, u64, i64), Option<String>>>> = OnceLock::new();
    let Ok(m) = std::fs::metadata(exe) else { return Vec::new() };
    let mut ids = vec![format!("inode:{}:{}", m.dev(), m.ino())];
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (m.dev(), m.ino(), m.ctime());
    let cached = cache.lock().ok().and_then(|c| c.get(&key).cloned());
    let sign = cached.unwrap_or_else(|| {
        let s = super::mac_sig::signing_id(exe);
        if let Ok(mut c) = cache.lock() {
            c.insert(key, s.clone());
        }
        s
    });
    if let Some(s) = sign {
        ids.push(format!("sign:{}", s.to_lowercase()));
    }
    ids
}

/// End a process: a polite close (`SIGTERM`), or a forced one (`SIGKILL`). The service runs as root, so it may end the
/// process of any user.
pub fn end_process(pid: u32, force: bool) -> io::Result<()> {
    // SAFETY: a plain system call with a process id and a signal number.
    let r = unsafe { kill(pid as c_int, if force { 9 } else { 15 }) };
    if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pulse_core::rules::keeper::{Held, HoldReason, Recognizer};
    use pulse_types::model::AppKey;

    ///: a program that runs under another file name is still the held app. A copy of `sleep` runs as `pulsekeepa`, then
    /// the file is renamed while it runs (same inode: Linux and macOS); on macOS a second copy under another name has the
    /// signing id of the first.
    #[test]
    fn a_renamed_program_is_still_the_held_app() {
        // Skipped on GitHub's Ubuntu 26.04 machines, whose `sleep` is a multi-call program that does not keep a renamed
        // copy running; it runs on our own Linux and macOS test machines. To be fixed with a test program of our own.
        if std::env::var_os("GITHUB_ACTIONS").is_some() {
            eprintln!("skipped on GitHub Actions");
            return;
        }
        let dir = std::env::temp_dir().join(format!("pulse-keeper-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = dir.join("pulsekeepa");
        std::fs::copy("/bin/sleep", &first).unwrap();
        let mut child = std::process::Command::new(&first).arg("30").spawn().unwrap();
        // Wait until the child runs the copied program (right after the spawn it can still be the test program).
        for _ in 0..60 {
            if processes().into_iter().any(|p| p.pid == child.id() && p.exe.ends_with("pulsekeepa")) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // Some systems ship `sleep` as one multi-call program that refuses another name and ends at once, and some build
        // machines hide the program path of a process: nothing to test there.
        let seen = processes().into_iter().any(|p| p.pid == child.id() && p.exe.ends_with("pulsekeepa"));
        if !seen || matches!(child.try_wait(), Ok(Some(_))) {
            let _ = child.kill();
            eprintln!("skipped: a copy of /bin/sleep does not keep running under another name on this system");
            return;
        }
        let mut second: Option<std::process::Child> = None;
        let held = [Held { app: AppKey::new("pulsekeepa").unwrap(), name: "pulsekeepa".into(), reason: HoldReason::Limit }];
        let listing = |pid: u32| -> (String, Vec<String>) {
            // A fresh child can be missing from the list for a moment (exec not done yet): wait up to 3 s.
            let mut found = None;
            for _ in 0..60 {
                found = processes().into_iter().find(|p| p.pid == pid && !p.exe.is_empty());
                if found.is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            let p = found.expect("the process is listed");
            (pulse_core::identity::normalize_key(Some(&p.exe)), p.ids)
        };
        let mut r = Recognizer::new();
        let (name, ids) = listing(child.id());
        assert_eq!(name, "pulsekeepa");
        assert!(!ids.is_empty(), "the system gave no identity token");
        r.learn(&held, &[(name, ids)]);
        // Renamed while it runs.
        std::fs::rename(&first, dir.join("somethingelse")).unwrap();
        let (name, ids) = listing(child.id());
        assert_eq!(name, "somethingelse");
        let renamed_found = r.is_app(&held[0].app, &name, &ids);
        // macOS: a second copy under another name (other inode) is found by the signing id.
        let mut copy_found = true;
        if cfg!(target_os = "macos") {
            let other = dir.join("anotherone");
            std::fs::copy("/bin/sleep", &other).unwrap();
            let c2 = std::process::Command::new(&other).arg("30").spawn().unwrap();
            let (name2, ids2) = listing(c2.id());
            copy_found = r.is_app(&held[0].app, &name2, &ids2);
            second = Some(c2);
        }
        let _ = child.kill();
        let _ = child.wait();
        if let Some(mut c) = second {
            let _ = c.kill();
            let _ = c.wait();
        }
        assert!(renamed_found, "a renamed program was not found");
        assert!(copy_found, "a renamed copy was not found by the signing id");
        // A program with no relation is not the app.
        assert!(!r.is_app(&held[0].app, "unrelated", &["inode:0:0".into()]));
    }
}

#[cfg(test)]
mod account_name_tests {
    use super::account_name_of;

    #[test]
    fn the_name_is_the_part_after_the_uid() {
        assert_eq!(account_name_of("501:anna"), Some("anna".to_string()));
        assert_eq!(account_name_of("501"), None);
        assert_eq!(account_name_of("501:"), None);
    }
}
