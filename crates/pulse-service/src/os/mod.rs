//! The calls into the operating system that the service needs, and nothing else: the identity of a user, the
//! monotonic clock (the same clock that the helper reads for `mono_ms`, door E.6), the offset of the PC's time zone
//! for a moment, and the random source. No library outside: the Unix calls are declared by hand
//! , the Windows calls come from `windows-sys`.

#[cfg(unix)]
mod unix;
/// The start-at-login entry of macOS: a LaunchAgent file.
#[cfg(unix)]
pub mod launch_agent;
/// The code signature of a socket peer.
#[cfg(target_os = "macos")]
pub mod mac_sig;
#[cfg(windows)]
mod windows;
/// The registry of the current user, for the hooks of the installer.
#[cfg(windows)]
pub mod install_win;
#[cfg(windows)]
pub mod path_env;
/// The XDG autostart file of the user.
#[cfg(target_os = "linux")]
pub mod xdg;
#[cfg(target_os = "linux")]
pub use xdg::XdgEntry;
/// The steps of the move from the light version to the full version.
#[cfg(windows)]
pub mod tofull_win;
/// The windows of the uninstaller and of the WebView2 notice.
#[cfg(windows)]
pub mod uninstall_dialog_win;

#[cfg(unix)]
pub use unix::*;
#[cfg(windows)]
pub use windows::*;

/// Who a user is, as the system names them (door section C).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    /// 1 Windows SID text, 2 macOS, 3 Linux (`user.sys_kind` of data-format 3.4).
    pub sys_kind: i64,
    /// Windows: the SID text. macOS and Linux: the uid and the user name, `501:anna` (never the bare uid: a uid can
    /// be used again for a new user).
    pub sys_id: String,
    /// An elevated token on Windows, uid 0 on macOS and Linux (door section C).
    pub admin: bool,
    /// The account is an administrator account, also when this connection does not run elevated (Windows: the token is a filtered
    /// token of an administrator; Unix: uid 0). Family mode cannot hold on such an account. On Unix a user of an
    /// admin group is found later, by [`account_is_admin`], because the lookup costs a process.
    pub account_admin: bool,
    /// The process on the other end of a Unix socket, as the system said it when the connection was made. The `peer`
    /// proof of `helper.hello` looks at the program of this process (door C). None: not known (Windows, a test connection).
    pub pid: Option<u32>,
    /// macOS: the audit token of that process (`LOCAL_PEERTOKEN`), for the code signature check. None elsewhere.
    pub audit_token: Option<[u8; 32]>,
    /// Windows, system mode: the right to act as this caller, taken from the pipe when the connection was made. The service writes an
    /// export with it, never with its own rights (door E.3, `data.export`, step 1). None elsewhere and for an identity that is only a name.
    pub impersonation: Option<Impersonation>,
}

/// The right to act as the caller of a connection for a short time (Windows: a copy of the token of the pipe client, at the level
/// "impersonation"). It says nothing about who the caller is, so two identities of the same user are equal with or without it.
#[derive(Clone)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Impersonation(#[cfg(windows)] pub(crate) std::sync::Arc<windows::Handle>);

impl std::fmt::Debug for Impersonation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Impersonation")
    }
}

impl PartialEq for Impersonation {
    fn eq(&self, _other: &Impersonation) -> bool {
        true
    }
}

impl Eq for Impersonation {}

/// A running program, as the system lists it (the keeper of closed apps).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcInfo {
    pub pid: u32,
    /// The program file, as the system tells it (a full path, or only the file name where the system gives no more).
    pub exe: String,
    /// The user of the process: the uid in decimal on Unix, the SID text on Windows. Compare with [`same_user`].
    pub owner: String,
    /// Identity tokens that stay the same when the program file is renamed (see `pulse_core::rules::keeper::Recognizer`).
    /// Empty where the system gave none.
    pub ids: Vec<String>,
}

/// The owner of a process is this user (`Identity::sys_id`: `501:anna` on Unix, the SID on Windows).
pub fn same_user(who: &Identity, owner: &str) -> bool {
    if who.sys_kind == 1 {
        who.sys_id.eq_ignore_ascii_case(owner)
    } else {
        who.sys_id.split(':').next() == Some(owner)
    }
}

/// macOS and Linux: the system could not name the uid of a caller (`501:unknown`, see `unix.rs`: the directory service failed). In
/// system mode such a caller is refused: it would otherwise become a new person with no rules and no family lock (review
/// 2026-12-20, door item 7).
pub fn caller_name_unknown(who: &Identity) -> bool {
    who.sys_kind != 1 && who.sys_id.split_once(':').is_some_and(|(_, name)| name == "unknown")
}

/// The code of this system for `device.os` of the data file: 1 Windows, 2 macOS, 3 Linux.
pub fn os_code() -> i64 {
    if cfg!(windows) {
        1
    } else if cfg!(target_os = "macos") {
        2
    } else {
        3
    }
}

/// Give the memory that the allocator holds free back to the system. Where the allocator is the one of glibc (Linux `deb` and
/// `rpm`) or of macOS (found in a macOS test machine, 21 MB after a flood, bar 15 MB): it keeps the freed pages of every thread arena, and a flood of connections (2 threads each) leaves about 6 MB of them in
/// a service that has 1 MB in use (found in a Linux test machine). Elsewhere (Windows) it does nothing.
pub fn release_free_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> std::ffi::c_int;
        }
        // SAFETY: `malloc_trim` takes only a number and may be called at any time from any thread.
        unsafe {
            malloc_trim(0);
        }
    }
    // macOS: the malloc of libSystem keeps the freed pages of the same threads. `malloc_zone_pressure_relief` (zone null = every zone,
    // goal 0 = as much as it can) gives them back. It is part of libSystem: no new library.
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: a null zone means every zone; the call takes two numbers and may be made from any thread.
        unsafe {
            malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
}

/// The random source of the system, through the store (`/dev/urandom` or `BCryptGenRandom`).
pub fn random_hex(bytes: usize) -> std::io::Result<String> {
    let mut buf = vec![0u8; bytes];
    pulse_store::os_random(&mut buf)?;
    let mut s = String::with_capacity(bytes * 2);
    for b in buf {
        s.push(char::from(b"0123456789abcdef"[usize::from(b >> 4)]));
        s.push(char::from(b"0123456789abcdef"[usize::from(b & 15)]));
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(kind: i64, sys_id: &str) -> Identity {
        Identity { sys_kind: kind, sys_id: sys_id.to_string(), admin: false, account_admin: false, pid: None, audit_token: None, impersonation: None }
    }

    #[test]
    fn a_caller_with_no_readable_name_is_told_apart() {
        assert!(caller_name_unknown(&id(3, "1001:unknown")));
        assert!(caller_name_unknown(&id(2, "501:unknown")));
        assert!(!caller_name_unknown(&id(3, "1001:anna")));
        assert!(!caller_name_unknown(&id(1, "S-1-5-21-1-2-3-1001")));
    }
}
