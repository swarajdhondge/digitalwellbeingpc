//! Windows: the identity of a user from a token, the interrupt time (counts the time asleep), the zone offset, and
//! the named pipe with overlapped I/O (a read and a write may wait at the same time on one handle). Raw C bindings
//! from `windows-sys`. Each `unsafe` block has a comment that says why it is sound. The calls follow the probe of
//! an earlier step (the project notes), which ran in the Windows test setup.

use super::Identity;
use std::ffi::c_void;
use std::io;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_OPERATION_ABORTED,
    ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED, FILETIME, HANDLE, INVALID_HANDLE_VALUE, SYSTEMTIME,
};
use windows_sys::Win32::Security::Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW};
use windows_sys::Win32::Security::{DuplicateToken, GetTokenInformation, RevertToSelf, SecurityImpersonation, SECURITY_ATTRIBUTES, TOKEN_USER};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::Security::Cryptography::{
    CertCloseStore, CertFindCertificateInStore, CertFreeCertificateContext, CertGetNameStringW, CryptMsgClose, CryptMsgGetParam,
    CryptQueryObject, CERT_INFO, CMSG_SIGNER_INFO,
};
use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId, ImpersonateNamedPipeClient, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows_sys::Win32::System::RemoteDesktop::{
    ProcessIdToSessionId, WTSEnumerateSessionsW, WTSFreeMemory, WTSQueryUserToken, WTS_CURRENT_SERVER_HANDLE, WTS_SESSION_INFOW,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    CreateEventW, CreateProcessAsUserW, GetCurrentProcess, GetCurrentProcessId, GetCurrentThread, OpenProcessToken, OpenThreadToken,
    SetThreadToken, WaitForSingleObject, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime};
use windows_sys::Win32::System::WindowsProgramming::QueryInterruptTime;

const TOKEN_QUERY: u32 = 0x0008;
const TOKEN_DUPLICATE: u32 = 0x0002;
const TOKEN_CLASS_USER: i32 = 1;
const TOKEN_CLASS_ELEVATION: i32 = 20;
const TOKEN_CLASS_ELEVATION_TYPE: i32 = 18;
const SDDL_REVISION_1: u32 = 1;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn last_error() -> u32 {
    // SAFETY: a call with no arguments.
    unsafe { GetLastError() }
}

fn win_err(what: &str, code: u32) -> io::Error {
    io::Error::other(format!("{what} failed: Windows error {code}"))
}

/// The interrupt time in milliseconds: the biased interrupt time counts the time asleep and never jumps (door E.6).
pub fn mono_ms() -> u64 {
    let mut t = 0u64;
    // SAFETY: `t` is a valid out pointer.
    unsafe { QueryInterruptTime(&mut t) };
    t / 10_000
}

const FILETIME_UNIX_EPOCH_MS: i64 = 11_644_473_600_000;

fn filetime_of_utc_ms(utc_ms: i64) -> FILETIME {
    let ticks = ((utc_ms + FILETIME_UNIX_EPOCH_MS).max(0) as u64) * 10_000;
    FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 }
}

fn ticks_of(ft: &FILETIME) -> i64 {
    ((u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)) as i64
}

/// The offset of the PC's zone for a UTC moment, in minutes. It uses the zone rules of Windows. A moment that
/// Windows cannot convert gives 0.
pub fn local_offset_min(utc_ms: i64) -> i32 {
    let ft = filetime_of_utc_ms(utc_ms);
    // SAFETY: zeroed SYSTEMTIME is valid; the calls below fill it.
    let mut utc: SYSTEMTIME = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    let mut local: SYSTEMTIME = unsafe { std::mem::zeroed() };
    let mut back = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    // SAFETY: all pointers are valid for the calls; a null zone means the zone of the PC.
    let ok = unsafe {
        FileTimeToSystemTime(&ft, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(null(), &utc, &mut local) != 0
            && SystemTimeToFileTime(&local, &mut back) != 0
    };
    if !ok {
        return 0;
    }
    ((ticks_of(&back) - ticks_of(&ft)) / 10_000 / 60_000) as i32
}

/// Nothing to read again: `SystemTimeToTzSpecificLocalTime` asks Windows for the zone at each call.
pub fn refresh_zone() {}

/// A kernel handle that is closed on drop.
pub struct Handle(pub HANDLE);
// SAFETY: a kernel handle is a number that any thread of the process may use or close.
unsafe impl Send for Handle {}
// SAFETY: as above.
unsafe impl Sync for Handle {}
impl Handle {
    fn is_valid(&self) -> bool {
        !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        if self.is_valid() {
            // SAFETY: the handle is owned by this value and closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
}

fn token_buf(token: HANDLE, class: i32) -> Option<Vec<u64>> {
    let mut len = 0u32;
    // SAFETY: a null buffer with length 0 asks for the size that is needed.
    unsafe { GetTokenInformation(token, class, null_mut(), 0, &mut len) };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u64; (len as usize).div_ceil(8)]; // u64 units keep the buffer 8-byte aligned
    // SAFETY: the buffer holds at least `len` bytes.
    let ok = unsafe { GetTokenInformation(token, class, buf.as_mut_ptr() as *mut c_void, len, &mut len) };
    if ok == 0 { None } else { Some(buf) }
}

/// The text of a SID (`S-1-5-21-...`). `sid` must point to a valid SID.
fn sid_to_text(sid: *mut c_void) -> io::Result<String> {
    let mut text: *mut u16 = null_mut();
    // SAFETY: `sid` is a valid SID (the caller says so); `text` receives a LocalAlloc string.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(win_err("ConvertSidToStringSidW", last_error()));
    }
    let mut n = 0;
    // SAFETY: Windows returned a NUL ended UTF-16 string at `text`.
    while unsafe { *text.add(n) } != 0 {
        n += 1;
    }
    // SAFETY: `n` units were just read above.
    let out = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, n) });
    // SAFETY: `text` came from LocalAlloc.
    unsafe { LocalFree(text as _) };
    Ok(out)
}

/// The SID text of an account name (`anna`, `PC\anna`), or None when the system does not know the name (`--family-reset`).
pub fn sid_of_account(name: &str) -> Option<String> {
    use windows_sys::Win32::Security::LookupAccountNameW;
    let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    let (mut sid_len, mut dom_len, mut kind) = (0u32, 0u32, 0i32);
    // SAFETY: null buffers with length 0 ask for the sizes that are needed; the name is NUL ended.
    unsafe { LookupAccountNameW(null(), wide.as_ptr(), null_mut(), &mut sid_len, null_mut(), &mut dom_len, &mut kind) };
    if sid_len == 0 || dom_len == 0 {
        return None;
    }
    let mut sid = vec![0u64; (sid_len as usize).div_ceil(8)];
    let mut dom = vec![0u16; dom_len as usize];
    // SAFETY: the buffers hold `sid_len` bytes and `dom_len` units, as the first call said.
    let ok = unsafe { LookupAccountNameW(null(), wide.as_ptr(), sid.as_mut_ptr() as *mut c_void, &mut sid_len, dom.as_mut_ptr(), &mut dom_len, &mut kind) };
    if ok == 0 {
        return None;
    }
    sid_to_text(sid.as_mut_ptr() as *mut c_void).ok()
}

/// The account name of a SID text (`PC\\anna` as `anna`), or None when the system cannot tell (`family.users`: a parent never sees a SID).
pub fn account_name_of(sys_id: &str) -> Option<String> {
    use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
    use windows_sys::Win32::Security::LookupAccountSidW;
    let wide: Vec<u16> = sys_id.encode_utf16().chain(std::iter::once(0)).collect();
    let mut sid: *mut c_void = null_mut();
    // SAFETY: `wide` is NUL ended; `sid` receives a LocalAlloc buffer that is freed below.
    if unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) } == 0 {
        return None;
    }
    let (mut name_len, mut dom_len, mut kind) = (0u32, 0u32, 0i32);
    // SAFETY: null buffers with length 0 ask for the sizes that are needed.
    unsafe { LookupAccountSidW(null(), sid, null_mut(), &mut name_len, null_mut(), &mut dom_len, &mut kind) };
    let mut out = None;
    if name_len > 0 {
        let mut name = vec![0u16; name_len as usize];
        let mut dom = vec![0u16; dom_len.max(1) as usize];
        // SAFETY: the buffers hold `name_len` and `dom_len` units, as the first call said.
        let ok = unsafe { LookupAccountSidW(null(), sid, name.as_mut_ptr(), &mut name_len, dom.as_mut_ptr(), &mut dom_len, &mut kind) };
        if ok != 0 {
            out = Some(String::from_utf16_lossy(&name[..name_len as usize]));
        }
    }
    // SAFETY: `sid` came from ConvertStringSidToSidW (LocalAlloc).
    unsafe { LocalFree(sid as _) };
    out
}

/// A copy of the token of a pipe client that may be used to act as the client (door E.3, `data.export`, step 1). The client must have
/// opened the pipe at the level "impersonation" (the door client does so for the system door); a client at the level "identification"
/// gives None, and an export for it is refused.
fn duplicate_for_impersonation(token: HANDLE) -> Option<super::Impersonation> {
    let mut dup: HANDLE = null_mut();
    // SAFETY: `token` is a valid token opened with TOKEN_DUPLICATE; `dup` receives a new handle, closed by `Handle`.
    if unsafe { DuplicateToken(token, SecurityImpersonation, &mut dup) } == 0 {
        return None;
    }
    Some(super::Impersonation(std::sync::Arc::new(Handle(dup))))
}

/// Run `f` as the caller: this thread acts with the token of the caller, and goes back to the service afterwards (also when `f` panics).
/// It is for the file work of an export on a thread of its own; the brain never runs as a caller.
pub fn as_caller<T>(who: &super::Impersonation, f: impl FnOnce() -> T) -> io::Result<T> {
    struct Revert;
    impl Drop for Revert {
        fn drop(&mut self) {
            // SAFETY: always go back to the identity of the service. A thread that stays as the caller is dangerous: stop the whole service.
            if unsafe { RevertToSelf() } == 0 {
                eprintln!("RevertToSelf failed: Windows error {}", last_error());
                std::process::abort();
            }
        }
    }
    // SAFETY: a null thread means this thread; the token is a valid impersonation token that `who` keeps alive.
    if unsafe { SetThreadToken(null(), who.0 .0) } == 0 {
        return Err(win_err("SetThreadToken", last_error()));
    }
    let _revert = Revert;
    Ok(f())
}

/// The user and the elevation of a token, as an `Identity`.
fn identity_of_token(token: HANDLE) -> io::Result<Identity> {
    let buf = token_buf(token, TOKEN_CLASS_USER).ok_or_else(|| win_err("GetTokenInformation(user)", last_error()))?;
    // SAFETY: the buffer was filled with a TOKEN_USER by GetTokenInformation and is 8-byte aligned.
    let sid = unsafe { (*(buf.as_ptr() as *const TOKEN_USER)).User.Sid };
    let sid_text = sid_to_text(sid)?;
    let admin = token_buf(token, TOKEN_CLASS_ELEVATION).is_some_and(|b| b[0] as u32 != 0);
    // TokenElevationType: 1 default (no split token), 2 full (elevated), 3 limited (the filtered token of an administrator). Full and
    // limited both mean that the account is an administrator.
    let account_admin = admin || token_buf(token, TOKEN_CLASS_ELEVATION_TYPE).is_some_and(|b| matches!(b[0] as u32, 2 | 3));
    Ok(Identity { sys_kind: 1, sys_id: sid_text, admin, account_admin, pid: None, audit_token: None, impersonation: None })
}

/// Is the account an administrator? The token said so when the connection was made (`Identity::account_admin`).
pub fn account_is_admin(who: &Identity) -> bool {
    who.account_admin
}

/// The user that runs this program.
pub fn own_identity() -> io::Result<Identity> {
    let mut t: HANDLE = null_mut();
    // SAFETY: the pseudo handle of this process is always valid; `t` receives the token handle.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut t) } == 0 {
        return Err(win_err("OpenProcessToken", last_error()));
    }
    let t = Handle(t);
    identity_of_token(t.0)
}

/// The number of the session of this program (the helper reports its own number).
pub fn own_session_id() -> String {
    let mut s = 0u32;
    // SAFETY: plain call with an out pointer.
    let ok = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut s) };
    if ok == 0 { "0".to_string() } else { s.to_string() }
}

/// One end of a named pipe, opened for overlapped I/O. A read and a write may wait at the same time.
pub struct Pipe {
    handle: Handle,
    read_event: Handle,
    write_event: Handle,
    closed: AtomicBool,
}

fn is_closed_pipe_error(code: u32) -> bool {
    code == ERROR_BROKEN_PIPE || code == ERROR_PIPE_NOT_CONNECTED || code == ERROR_OPERATION_ABORTED || code == ERROR_NO_DATA
}

impl Pipe {
    fn new(handle: Handle) -> io::Result<Pipe> {
        let ev = || -> io::Result<Handle> {
            // SAFETY: a manual reset event with no name and no security attributes.
            let h = Handle(unsafe { CreateEventW(null(), 1, 0, null()) });
            if h.is_valid() { Ok(h) } else { Err(win_err("CreateEventW", last_error())) }
        };
        Ok(Pipe { handle, read_event: ev()?, write_event: ev()?, closed: AtomicBool::new(false) })
    }

    /// Stop every read and write on this pipe, now and later. A thread that waits in a read or a write wakes up.
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        // SAFETY: the handle is valid while `self` lives; a null overlapped pointer cancels all requests.
        unsafe { CancelIoEx(self.handle.0, null()) };
    }

    /// Wait for the end of a request. `started` is true when the call finished at once.
    fn wait_result(&self, ov: &OVERLAPPED, started: bool, done: u32) -> Result<u32, u32> {
        if started {
            return Ok(done);
        }
        let code = last_error();
        if code != ERROR_IO_PENDING {
            return Err(code);
        }
        let mut n = 0u32;
        // SAFETY: the handle and the overlapped structure are valid; TRUE waits until the request is done.
        let ok = unsafe { GetOverlappedResult(self.handle.0, ov, &mut n, 1) };
        if ok == 0 { Err(last_error()) } else { Ok(n) }
    }

    pub fn read_some(&self, buf: &mut [u8]) -> io::Result<usize> {
        if self.closed.load(Ordering::SeqCst) {
            return Ok(0);
        }
        // SAFETY: zeroed OVERLAPPED is valid; the event is set below.
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = self.read_event.0;
        let mut n = 0u32;
        let len = buf.len().min(u32::MAX as usize) as u32;
        // SAFETY: the buffer is valid for `len` bytes and stays alive until the request is done (we wait below).
        let started = unsafe { ReadFile(self.handle.0, buf.as_mut_ptr(), len, &mut n, &mut ov) } != 0;
        match self.wait_result(&ov, started, n) {
            Ok(n) => Ok(n as usize),
            Err(c) if is_closed_pipe_error(c) => Ok(0),
            Err(c) => Err(win_err("ReadFile", c)),
        }
    }

    pub fn write_some(&self, buf: &[u8]) -> io::Result<usize> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "the pipe is closed"));
        }
        // SAFETY: zeroed OVERLAPPED is valid; the event is set below.
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = self.write_event.0;
        let mut n = 0u32;
        let len = buf.len().min(u32::MAX as usize) as u32;
        // SAFETY: the buffer is valid for `len` bytes and stays alive until the request is done (we wait below).
        let started = unsafe { WriteFile(self.handle.0, buf.as_ptr(), len, &mut n, &mut ov) } != 0;
        match self.wait_result(&ov, started, n) {
            Ok(n) => Ok(n as usize),
            Err(c) if is_closed_pipe_error(c) => Err(io::Error::new(io::ErrorKind::BrokenPipe, "the pipe is closed")),
            Err(c) => Err(win_err("WriteFile", c)),
        }
    }

    /// Who is on the other end. Call it after the first read: Windows lets the server impersonate only then. The
    /// thread goes back to the identity of the service before this returns.
    pub fn client_identity(&self) -> io::Result<Identity> {
        // SAFETY: the handle is a valid pipe handle.
        if unsafe { ImpersonateNamedPipeClient(self.handle.0) } == 0 {
            return Err(win_err("ImpersonateNamedPipeClient", last_error()));
        }
        let mut tok: HANDLE = null_mut();
        // Open as the service itself (TRUE): the token of a low-rights client may not be openable with its own rights.
        // SAFETY: the pseudo handle of this thread is valid; `tok` receives the token handle.
        let ok = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY | TOKEN_DUPLICATE, 1, &mut tok) };
        let result = if ok == 0 {
            Err(win_err("OpenThreadToken", last_error()))
        } else {
            let t = Handle(tok);
            identity_of_token(t.0).map(|mut who| {
                who.impersonation = duplicate_for_impersonation(t.0);
                who
            })
        };
        // SAFETY: always go back to the identity of the service.
        if unsafe { RevertToSelf() } == 0 {
            // A thread that stays as the client is dangerous: stop the whole service.
            panic!("RevertToSelf failed: Windows error {}", last_error());
        }
        // The process on the other end: a start token that is bound to a process works for it only (door item 4).
        let mut result = result;
        if let Ok(who) = result.as_mut() {
            let mut pid = 0u32;
            // SAFETY: a valid pipe handle and an out pointer.
            if unsafe { GetNamedPipeClientProcessId(self.handle.0, &mut pid) } != 0 {
                who.pid = Some(pid);
            }
        }
        result
    }
}

/// The server side of the pipe: it makes one instance after the other.
pub struct PipeServer {
    name: Vec<u16>,
    sddl: Vec<u16>,
    /// The instance that waits for a client now, so that `wake` can cancel the wait.
    pending: std::sync::Mutex<isize>,
    /// `wake` was called: no wait starts after this.
    stopped: AtomicBool,
}

impl PipeServer {
    /// `name` is `\\.\pipe\pulse3-user-<SID>`. The first instance is made now, with "first instance" set, so no
    /// other program can take the name (door A). It fails when the name is taken: another service runs.
    pub fn create(name: &str, sddl: &str) -> io::Result<(PipeServer, Pipe)> {
        let server = PipeServer { name: wide(name), sddl: wide(sddl), pending: std::sync::Mutex::new(0), stopped: AtomicBool::new(false) };
        let first = server.instance(true)?;
        Ok((server, first))
    }

    /// One instance of the pipe, for overlapped I/O, that refuses remote clients.
    pub fn instance(&self, first: bool) -> io::Result<Pipe> {
        let mut psd: *mut c_void = null_mut();
        // SAFETY: a valid SDDL text; `psd` receives a LocalAlloc security descriptor.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(self.sddl.as_ptr(), SDDL_REVISION_1, &mut psd, null_mut())
        };
        if ok == 0 {
            return Err(win_err("the pipe access list", last_error()));
        }
        let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: psd, bInheritHandle: 0 };
        let open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
        let mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        // SAFETY: a valid name and valid attributes; the descriptor is copied by the call.
        let h = unsafe { CreateNamedPipeW(self.name.as_ptr(), open_mode, mode, PIPE_UNLIMITED_INSTANCES, 65_536, 65_536, 0, &sa) };
        let err = last_error();
        // SAFETY: `psd` came from LocalAlloc.
        unsafe { LocalFree(psd) };
        let h = Handle(h);
        if !h.is_valid() {
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        Pipe::new(h)
    }

    /// Wait for a client on `pipe`. `Ok(false)` when `wake` cancelled the wait.
    pub fn connect(&self, pipe: &Pipe) -> io::Result<bool> {
        // SAFETY: zeroed OVERLAPPED is valid; the event is set below.
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        ov.hEvent = pipe.read_event.0;
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = pipe.handle.0 as isize;
        if self.stopped.load(Ordering::SeqCst) {
            *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = 0;
            return Ok(false);
        }
        // SAFETY: the handle and the overlapped structure are valid until the wait below is done.
        let started = unsafe { ConnectNamedPipe(pipe.handle.0, &mut ov) } != 0;
        let outcome = if started {
            Ok(true)
        } else {
            let code = last_error();
            // ERROR_NO_DATA (232): a client came and left before this call. The connection then reads as closed.
            if code == ERROR_PIPE_CONNECTED || code == ERROR_NO_DATA {
                Ok(true)
            } else if code == ERROR_IO_PENDING {
                let mut n = 0u32;
                // SAFETY: as above; TRUE waits until a client has come, or the wait was cancelled.
                if unsafe { GetOverlappedResult(pipe.handle.0, &ov, &mut n, 1) } != 0 {
                    Ok(true)
                } else {
                    let c = last_error();
                    if c == ERROR_OPERATION_ABORTED { Ok(false) } else { Err(win_err("ConnectNamedPipe", c)) }
                }
            } else {
                Err(win_err("ConnectNamedPipe", code))
            }
        };
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = 0;
        outcome
    }

    /// Cancel the wait of `connect` (the service stops). A wait that starts between the check and the call is
    /// cancelled by one of the next tries.
    pub fn wake(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        for _ in 0..5 {
            let h = *self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if h == 0 {
                return;
            }
            // SAFETY: the handle belongs to the instance that waits; it is closed only after `connect` returned.
            unsafe { CancelIoEx(h as HANDLE, null()) };
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}

/// Pulse 2.x runs for this user: its single-instance mutex `DigitalWellbeingPC_SingleInstance_<SID>` exists
/// (data-format 8.2 step 1). The mutex is only opened to see it, and the handle is closed at once.
pub fn pulse2_running(sid: &str) -> bool {
    let name = wide(&format!("DigitalWellbeingPC_SingleInstance_{sid}"));
    // SAFETY: `name` is a zero-ended wide string that lives through the call; the handle is closed below.
    let h = unsafe { windows_sys::Win32::System::Threading::OpenMutexW(windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE, 0, name.as_ptr()) };
    if h.is_null() {
        return false;
    }
    // SAFETY: `h` is a handle that this call opened.
    unsafe { CloseHandle(h) };
    true
}

/// The Run key of the user: what Windows starts at sign-in. No admin right is needed.
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The start-at-login entry of Windows: the value `Pulse` in `HKCU\...\Run`. `command` is the text of the value
/// (`crate::startup::run_command`).
pub struct RunEntry {
    command: String,
}

impl RunEntry {
    pub fn new(command: String) -> RunEntry {
        RunEntry { command }
    }
}

impl crate::startup::LoginEntry for RunEntry {
    fn set(&mut self, enabled: bool) -> io::Result<()> {
        set_run_value(enabled.then_some(self.command.as_str()))
    }
}

/// The start-at-login entry of the Store package: the startup task of the manifest. A package has no usable Run key
/// (its writes go to the package's own hive), so the setting turns the task on or off. A person who turned it off in Task
/// Manager keeps it off: the state is logged and no error is made of it.
pub struct StartupTaskEntry;

impl crate::startup::LoginEntry for StartupTaskEntry {
    fn set(&mut self, enabled: bool) -> io::Result<()> {
        match pulse_sys_windows::win::package::set_startup_task(enabled) {
            Ok(state) => {
                eprintln!("pulse-service: startup task {} (state {state})", if enabled { "enabled" } else { "disabled" });
                Ok(())
            }
            Err(why) => Err(io::Error::other(format!("the startup task of the package: {why}"))),
        }
    }
}

/// Write the value (`Some`) or delete it (`None`; a value that is not there is fine).
fn set_run_value(command: Option<&str>) -> io::Result<()> {
    use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ,
    };
    let key_name = wide(RUN_KEY);
    let mut key: HKEY = null_mut();
    // SAFETY: NUL-terminated key name; `key` is a valid out pointer; null class, security attributes and disposition.
    let rc = unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, key_name.as_ptr(), 0, null(), 0, KEY_SET_VALUE, null(), &mut key, null_mut()) };
    if rc != 0 {
        return Err(win_err("RegCreateKeyExW", rc));
    }
    let name = wide(crate::startup::RUN_VALUE_NAME);
    let rc = match command {
        Some(text) => {
            let data = wide(text);
            // SAFETY: `key` is open for writing; `data` holds `len` UTF-16 units with the end mark (REG_SZ).
            unsafe { RegSetValueExW(key, name.as_ptr(), 0, REG_SZ, data.as_ptr().cast::<u8>(), (data.len() * 2) as u32) }
        }
        None => {
            // SAFETY: `key` is open for writing and the name is NUL-terminated.
            let rc = unsafe { RegDeleteValueW(key, name.as_ptr()) };
            if rc == ERROR_FILE_NOT_FOUND { 0 } else { rc }
        }
    };
    // SAFETY: `key` came from RegCreateKeyExW and is closed once.
    unsafe { RegCloseKey(key) };
    if rc != 0 {
        return Err(win_err("writing the Run value", rc));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------------
// System mode: the data folder, the desktop sessions, and a helper in the session of a user. The calls follow the
// the earlier check (the project notes: W1 to W4, W9), which ran in the Windows test setup.

/// Close the data folder to everyone except SYSTEM and the administrators (door A), for the folder and everything new
/// in it. Inherited entries are removed (a folder under `C:\ProgramData` lets "Users" read and make files by default). The
/// SIDs are used, never the names: the names change with the language of Windows. The run is idempotent. The owner is set to
/// SYSTEM too (an owner can always give themself full control again). At the end the folder and everything in it is checked
/// (`untrusted_reason`): a folder that a normal user made, or a child that a normal user owns, is an error.
pub fn lock_data_dir(dir: &std::path::Path) -> io::Result<()> {
    // A normal service may not set the owner (a test run as a normal user): the check at the end tells if the owner is good.
    let owner = std::process::Command::new("icacls")
        .arg(dir)
        .args(["/setowner", "*S-1-5-18"])
        .output()
        .map_err(|e| io::Error::new(e.kind(), format!("cannot run icacls: {e}")))?;
    if !owner.status.success() {
        eprintln!("pulse-service: icacls /setowner on {} failed with {}", dir.display(), owner.status);
    }
    let out = std::process::Command::new("icacls")
        .arg(dir)
        .args(["/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F", "/grant:r", "*S-1-5-32-544:(OI)(CI)F"])
        .output()
        .map_err(|e| io::Error::new(e.kind(), format!("cannot run icacls: {e}")))?;
    if !out.status.success() {
        return Err(io::Error::other(format!("icacls failed with {}", out.status)));
    }
    match untrusted_reason(dir, &trusted_owners()?)? {
        None => Ok(()),
        Some(why) => Err(io::Error::other(format!("the data folder is not safe after the lock: {why}"))),
    }
}

/// Make the data folder in one call with its locked security descriptor (review finding H2): the owner is SYSTEM, the list is
/// protected (no inherited entry) and has only SYSTEM and the Administrators, so there is no moment when a normal user may open
/// the new folder. The parent folders are made first by the caller. Returns `true` when this call made the folder and `false`
/// when it was there already (the caller decides if that is allowed). Windows build in end batch.
pub fn create_locked_dir(dir: &std::path::Path) -> io::Result<bool> {
    use windows_sys::Win32::Foundation::ERROR_ALREADY_EXISTS;
    use windows_sys::Win32::Storage::FileSystem::CreateDirectoryW;
    let sddl = wide("O:SYD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
    let mut psd: *mut c_void = null_mut();
    // SAFETY: a valid SDDL text; `psd` receives a LocalAlloc security descriptor that is freed below.
    let ok = unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl.as_ptr(), SDDL_REVISION_1, &mut psd, null_mut()) };
    if ok == 0 {
        return Err(win_err("the data folder access list", last_error()));
    }
    let sa = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: psd, bInheritHandle: 0 };
    let name = wide(&dir.to_string_lossy());
    // SAFETY: a NUL ended path and valid attributes; the descriptor is copied by the call.
    let made = unsafe { CreateDirectoryW(name.as_ptr(), &sa) };
    let err = last_error();
    // SAFETY: `psd` came from LocalAlloc.
    unsafe { LocalFree(psd) };
    if made != 0 {
        return Ok(true);
    }
    if err == ERROR_ALREADY_EXISTS {
        return Ok(false);
    }
    Err(win_err("CreateDirectoryW", err))
}

/// The owners that the data folder may have: SYSTEM, the Administrators group, and the user that runs this program (SYSTEM for the
/// service; an administrator for the update step; a development build may run as a normal user).
fn trusted_owners() -> io::Result<Vec<String>> {
    Ok(vec!["S-1-5-18".to_string(), "S-1-5-32-544".to_string(), own_identity()?.sys_id])
}

/// The SID text of the owner of a file or folder (not a link: the caller has checked that).
fn owner_of(path: &std::path::Path) -> io::Result<String> {
    use windows_sys::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::OWNER_SECURITY_INFORMATION;
    let name = wide(&path.to_string_lossy());
    let mut owner: *mut c_void = null_mut();
    let mut psd: *mut c_void = null_mut();
    // SAFETY: a NUL ended path; `owner` points into `psd` and `psd` is a LocalAlloc block that is freed below.
    let rc = unsafe { GetNamedSecurityInfoW(name.as_ptr(), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION, &mut owner, null_mut(), null_mut(), null_mut(), &mut psd) };
    if rc != 0 {
        return Err(win_err("GetNamedSecurityInfoW", rc));
    }
    let text = sid_to_text(owner);
    // SAFETY: `psd` came from GetNamedSecurityInfoW.
    unsafe { LocalFree(psd) };
    text
}

/// Why a folder may not be trusted, or `None` when it is fine: a reparse point (link, junction) anywhere in it, or an owner
/// (the folder or any child) that is not in `allowed`. A folder that is not there is fine (nobody made it). Nothing is followed.
pub fn untrusted_reason(dir: &std::path::Path, allowed: &[String]) -> io::Result<Option<String>> {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let meta = match std::fs::symlink_metadata(dir) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io::Error::new(e.kind(), format!("cannot read {}: {e}", dir.display()))),
    };
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Ok(Some(format!("{} is a link or junction", dir.display())));
    }
    let owner = owner_of(dir)?;
    if !allowed.iter().any(|a| *a == owner) {
        return Ok(Some(format!("{} belongs to {owner}", dir.display())));
    }
    if meta.is_dir() {
        let entries = std::fs::read_dir(dir).map_err(|e| io::Error::new(e.kind(), format!("cannot list {}: {e}", dir.display())))?;
        for entry in entries {
            let entry = entry.map_err(|e| io::Error::new(e.kind(), format!("cannot list {}: {e}", dir.display())))?;
            if let Some(why) = untrusted_reason(&entry.path(), allowed)? {
                return Ok(Some(why));
            }
        }
    }
    Ok(None)
}

/// If the data folder exists and a normal user could have made or changed it (`untrusted_reason`), move it aside to a new name
/// next to it and return that name. The folder may hold data of a user, so it is never deleted. The caller makes a new folder.
pub fn move_aside_if_untrusted(dir: &std::path::Path) -> io::Result<Option<std::path::PathBuf>> {
    let Some(why) = untrusted_reason(dir, &trusted_owners()?)? else { return Ok(None) };
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let mut name = dir.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".untrusted-{stamp}"));
    let aside = dir.with_file_name(name);
    std::fs::rename(dir, &aside).map_err(|e| io::Error::new(e.kind(), format!("cannot move {} aside to {}: {e}", dir.display(), aside.display())))?;
    eprintln!("pulse-service: the data folder was not safe ({why}); it was moved to {}", aside.display());
    Ok(Some(aside))
}

/// Remove the old `step-*` folders that the update step made in `staging` (`update-staging`), so they do not pile up. Only a folder
/// directly in `staging` whose name starts with `step-` is looked at. It is removed only when it is a real folder (no link), it is not
/// `keep` (the one that runs now), it is at least `min_age` old (a running update may have made it a short time ago), and the
/// folder and everything in it is owned by a trusted owner with no link (`untrusted_reason`). Nothing outside `staging` is touched.
/// Returns how many were removed. An error on one folder is logged and the others go on.
pub fn remove_old_update_steps(staging: &std::path::Path, keep: Option<&std::path::Path>, min_age: std::time::Duration) -> usize {
    let Ok(allowed) = trusted_owners() else { return 0 };
    let Ok(entries) = std::fs::read_dir(staging) else { return 0 };
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if !entry.file_name().to_string_lossy().starts_with("step-") || keep.is_some_and(|k| k == path) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        let old_enough = meta.created().or_else(|_| meta.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age >= min_age);
        if !meta.is_dir() || !old_enough {
            continue;
        }
        match untrusted_reason(&path, &allowed) {
            Ok(None) => match std::fs::remove_dir_all(&path) {
                Ok(()) => removed += 1,
                Err(e) => eprintln!("pulse-service: cannot remove the old update folder {}: {e}", path.display()),
            },
            Ok(Some(why)) => eprintln!("pulse-service: the old update folder {} is kept: {why}", path.display()),
            Err(e) => eprintln!("pulse-service: cannot check the old update folder {}: {e}", path.display()),
        }
    }
    removed
}

/// The numbers of the desktop sessions that are active now (a person is signed in and in front), without session 0.
pub fn active_sessions() -> io::Result<Vec<u32>> {
    let mut p: *mut WTS_SESSION_INFOW = null_mut();
    let mut n = 0u32;
    // SAFETY: the local server, version 1; `p` and `n` receive the list.
    if unsafe { WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut p, &mut n) } == 0 {
        return Err(win_err("WTSEnumerateSessionsW", last_error()));
    }
    // SAFETY: Windows returned `n` entries at `p`.
    let list = unsafe { std::slice::from_raw_parts(p, n as usize) };
    // State 0 is WTSActive.
    let out = list.iter().filter(|s| s.State == 0 && s.SessionId != 0).map(|s| s.SessionId).collect();
    // SAFETY: `p` was allocated by WTSEnumerateSessionsW.
    unsafe { WTSFreeMemory(p as _) };
    Ok(out)
}

/// The primary token of the user who is signed in to a session. Only a service with the right to act as part of the operating
/// system (SYSTEM) may ask for it.
pub struct UserToken(Handle);

pub fn session_user(session: u32) -> io::Result<(Identity, UserToken)> {
    let mut t: HANDLE = null_mut();
    // SAFETY: `t` receives a primary token of the user of the session.
    if unsafe { WTSQueryUserToken(session, &mut t) } == 0 {
        return Err(win_err("WTSQueryUserToken", last_error()));
    }
    let token = UserToken(Handle(t));
    let identity = identity_of_token(token.0 .0)?;
    Ok((identity, token))
}

/// A process that this service started. It is closed when the value is dropped (the process itself goes on).
pub struct SessionProcess(Handle, u32);

impl SessionProcess {
    /// The process number: the pipe tells it for the client, and the start token works only for it.
    pub fn pid(&self) -> u32 {
        self.1
    }

    pub fn is_running(&self) -> bool {
        // SAFETY: the handle is a valid process handle; a zero wait only looks. 0x102 is WAIT_TIMEOUT.
        unsafe { WaitForSingleObject(self.0 .0, 0) == 0x102 }
    }
}

/// Start `exe` in the session of a user, on the interactive desktop, with the environment block of the user plus `extra_env`
/// (the start token goes there, never on the command line: door C).
pub fn start_in_session(token: &UserToken, exe: &std::path::Path, extra_env: &[(&str, &str)]) -> io::Result<SessionProcess> {
    let mut env: *mut c_void = null_mut();
    // SAFETY: a valid primary token; `env` receives an environment block of the user.
    if unsafe { CreateEnvironmentBlock(&mut env, token.0 .0, 0) } == 0 {
        return Err(win_err("CreateEnvironmentBlock", last_error()));
    }
    // Copy the block (strings that end with NUL, the list ends with an empty string), then add our variables.
    let mut block: Vec<u16> = Vec::new();
    {
        let mut p = env as *const u16;
        loop {
            // SAFETY: the block is a list of NUL ended strings that ends with an empty string; the loop stops there.
            let c = unsafe { *p };
            if c == 0 && block.last().is_none_or(|l| *l == 0) {
                break;
            }
            block.push(c);
            // SAFETY: still inside the block.
            p = unsafe { p.add(1) };
        }
    }
    // SAFETY: `env` came from CreateEnvironmentBlock.
    unsafe { DestroyEnvironmentBlock(env) };
    for (k, v) in extra_env {
        block.extend(format!("{k}={v}").encode_utf16());
        block.push(0);
    }
    block.push(0);
    block.push(0);
    let exe_text = exe.to_string_lossy().into_owned();
    let exe_w = wide(&exe_text);
    let mut cmd = wide(&format!("\"{exe_text}\""));
    let mut desktop = wide("winsta0\\default");
    // SAFETY: a zeroed STARTUPINFOW is valid; `cb` and `lpDesktop` are set next.
    let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
    si.cb = size_of::<STARTUPINFOW>() as u32;
    si.lpDesktop = desktop.as_mut_ptr();
    // SAFETY: a zeroed PROCESS_INFORMATION is valid; the call fills it.
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    const CREATE_UNICODE_ENVIRONMENT: u32 = 0x400;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // SAFETY: every pointer is valid for the call; `cmd` is writable as the API requires.
    let ok = unsafe {
        CreateProcessAsUserW(
            token.0 .0,
            exe_w.as_ptr(),
            cmd.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
            block.as_ptr() as *const c_void,
            null(),
            &si,
            &mut pi,
        )
    };
    if ok == 0 {
        return Err(win_err("CreateProcessAsUserW", last_error()));
    }
    drop(Handle(pi.hThread));
    Ok(SessionProcess(Handle(pi.hProcess), pi.dwProcessId))
}

/// Every running program with its file and its user. A process that cannot be opened (a protected one) is listed
/// with its file name only and an empty owner, so that it never matches a user.
pub fn processes() -> Vec<super::ProcInfo> {
    let mut out = Vec::new();
    // SAFETY: a snapshot of the process list; the handle is closed by `Handle`.
    let snap = Handle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) });
    if !snap.is_valid() {
        return out;
    }
    // SAFETY: an all zero PROCESSENTRY32W is valid; `dwSize` is set as the call needs.
    let mut e: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: `e` is a valid entry with its size set.
    let mut more = unsafe { Process32FirstW(snap.0, &mut e) } != 0;
    while more {
        let pid = e.th32ProcessID;
        let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
        let mut exe = String::from_utf16_lossy(&e.szExeFile[..n]);
        let mut owner = String::new();
        // SAFETY: opens a handle with the two rights that are asked for; closed by `Handle`.
        let h = Handle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) });
        if h.is_valid() {
            let mut buf = vec![0u16; 1024];
            let mut len = buf.len() as u32;
            // SAFETY: the buffer holds `len` units.
            if unsafe { QueryFullProcessImageNameW(h.0, 0, buf.as_mut_ptr(), &mut len) } != 0 {
                exe = String::from_utf16_lossy(&buf[..len as usize]);
            }
            let mut t: HANDLE = null_mut();
            // SAFETY: `t` receives a token handle that `Handle` closes.
            if unsafe { OpenProcessToken(h.0, TOKEN_QUERY, &mut t) } != 0 {
                let t = Handle(t);
                if let Ok(id) = identity_of_token(t.0) {
                    owner = id.sys_id;
                }
            }
        }
        let ids = program_ids(&exe);
        out.push(super::ProcInfo { pid, exe, owner, ids });
        // SAFETY: the same entry and snapshot.
        more = unsafe { Process32NextW(snap.0, &mut e) } != 0;
    }
    out
}

/// The identity tokens of a program file: `file:<original file name of the version resource, key form>` and, for a signed
/// program, `sig:<signer>|file:<same>`. A renamed copy has the same original file name and the same signer. A file that cannot
/// be read gives none.
fn program_ids(path: &str) -> Vec<String> {
    if !path.contains(['\\', '/']) {
        return Vec::new();
    }
    let Some(orig) = original_file_name(path) else { return Vec::new() };
    let file = format!("file:{}", pulse_core::identity::normalize_key(Some(&orig)).to_lowercase());
    let mut ids = vec![file.clone()];
    if let Some(signer) = signer_of(path) {
        ids.push(format!("sig:{}|{file}", signer.to_lowercase()));
    }
    ids
}

/// `OriginalFilename` of the version resource of a program file.
fn original_file_name(path: &str) -> Option<String> {
    let p = wide(path);
    let mut handle = 0u32;
    // SAFETY: `p` is a NUL ended string; `handle` is an out value.
    let size = unsafe { GetFileVersionInfoSizeW(p.as_ptr(), &mut handle) };
    if size == 0 {
        return None;
    }
    let mut block = vec![0u8; size as usize];
    // SAFETY: the buffer holds `size` bytes.
    if unsafe { GetFileVersionInfoW(p.as_ptr(), 0, size, block.as_mut_ptr() as *mut c_void) } == 0 {
        return None;
    }
    // The first language and code page of the resource ("\\VarFileInfo\\Translation": pairs of two u16).
    let mut ptr: *mut c_void = null_mut();
    let mut len = 0u32;
    let key = wide("\\VarFileInfo\\Translation");
    // SAFETY: `block` is a version block; `ptr` points into it and is read only while `block` lives.
    if unsafe { VerQueryValueW(block.as_ptr() as *const c_void, key.as_ptr(), &mut ptr, &mut len) } == 0 || len < 4 || ptr.is_null() {
        return None;
    }
    // SAFETY: `len` is at least 4 bytes.
    let (lang, page) = unsafe { (*(ptr as *const u16), *(ptr as *const u16).add(1)) };
    let sub = wide(&format!("\\StringFileInfo\\{lang:04x}{page:04x}\\OriginalFilename"));
    // SAFETY: as above.
    if unsafe { VerQueryValueW(block.as_ptr() as *const c_void, sub.as_ptr(), &mut ptr, &mut len) } == 0 || len == 0 || ptr.is_null() {
        return None;
    }
    // SAFETY: the value is a UTF-16 string of `len` units in the block.
    let units = unsafe { std::slice::from_raw_parts(ptr as *const u16, len as usize) };
    let n = units.iter().position(|c| *c == 0).unwrap_or(units.len());
    let s = String::from_utf16_lossy(&units[..n]);
    (!s.is_empty()).then_some(s)
}

/// The name of the signer of the embedded signature of a program file (no check that the signature is valid: the only use is
/// to tell two programs with the same original file name apart). None for a file with no embedded signature.
fn signer_of(path: &str) -> Option<String> {
    const CERT_QUERY_OBJECT_FILE: u32 = 1;
    const CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBEDDED: u32 = 1 << 10;
    const CERT_QUERY_FORMAT_FLAG_BINARY: u32 = 2;
    const CMSG_SIGNER_INFO_PARAM: u32 = 6;
    const ENCODING: u32 = 0x0001_0001; // X509_ASN_ENCODING | PKCS_7_ASN_ENCODING
    const CERT_FIND_SUBJECT_CERT: u32 = 11 << 16;
    const CERT_NAME_SIMPLE_DISPLAY_TYPE: u32 = 4;
    let p = wide(path);
    let mut store: *mut c_void = null_mut();
    let mut msg: *mut c_void = null_mut();
    // SAFETY: `p` is a NUL ended string; the out values are set by the call and closed below.
    let ok = unsafe {
        CryptQueryObject(
            CERT_QUERY_OBJECT_FILE,
            p.as_ptr() as *const c_void,
            CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBEDDED,
            CERT_QUERY_FORMAT_FLAG_BINARY,
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut store,
            &mut msg,
            null_mut(),
        )
    };
    if ok == 0 {
        return None;
    }
    let name = (|| {
        let mut size = 0u32;
        // SAFETY: a null buffer asks for the size.
        if unsafe { CryptMsgGetParam(msg, CMSG_SIGNER_INFO_PARAM, 0, null_mut(), &mut size) } == 0 || size == 0 {
            return None;
        }
        // 8 byte units: the structure holds pointers.
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        // SAFETY: the buffer holds `size` bytes.
        if unsafe { CryptMsgGetParam(msg, CMSG_SIGNER_INFO_PARAM, 0, buf.as_mut_ptr() as *mut c_void, &mut size) } == 0 {
            return None;
        }
        // SAFETY: the call wrote a CMSG_SIGNER_INFO at the start of the buffer; the pointers inside point into the same buffer.
        let signer = unsafe { &*(buf.as_ptr() as *const CMSG_SIGNER_INFO) };
        // SAFETY: an all zero CERT_INFO is valid; the two fields that identify a certificate are set.
        let mut info: CERT_INFO = unsafe { std::mem::zeroed() };
        info.Issuer = signer.Issuer;
        info.SerialNumber = signer.SerialNumber;
        // SAFETY: `store` is open; `info` lives through the call.
        let cert = unsafe { CertFindCertificateInStore(store, ENCODING, 0, CERT_FIND_SUBJECT_CERT, &info as *const CERT_INFO as *const c_void, null()) };
        if cert.is_null() {
            return None;
        }
        let mut name = vec![0u16; 256];
        // SAFETY: the buffer holds 256 units; the certificate is freed after.
        let n = unsafe { CertGetNameStringW(cert, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, null(), name.as_mut_ptr(), name.len() as u32) };
        // SAFETY: the context came from the find call.
        unsafe { CertFreeCertificateContext(cert) };
        (n > 1).then(|| String::from_utf16_lossy(&name[..(n - 1) as usize]))
    })();
    // SAFETY: both were opened by `CryptQueryObject` and are closed once.
    unsafe {
        CryptMsgClose(msg);
        CertCloseStore(store, 0);
    }
    name
}

/// End a process. Polite: ask each top window of the process to close (`WM_CLOSE`). Forced: `TerminateProcess`. The service
/// runs as SYSTEM, so it may end the process of any user.
pub fn end_process(pid: u32, force: bool) -> io::Result<()> {
    if !force {
        use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE};
        struct Target {
            pid: u32,
            posted: u32,
        }
        unsafe extern "system" fn each(hwnd: windows_sys::Win32::Foundation::HWND, param: isize) -> i32 {
            // SAFETY: `param` is the address of the `Target` that lives through `EnumWindows`.
            let t = unsafe { &mut *(param as *mut Target) };
            let mut owner = 0u32;
            // SAFETY: plain call with an out pointer.
            unsafe { GetWindowThreadProcessId(hwnd, &mut owner) };
            // SAFETY: a post of a message to a window handle that may be gone; the call then fails and nothing happens.
            if owner == t.pid && unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } != 0 {
                t.posted += 1;
            }
            1
        }
        let mut t = Target { pid, posted: 0 };
        // SAFETY: the callback only reads and writes `t`, which outlives the call.
        unsafe { EnumWindows(Some(each), &mut t as *mut Target as isize) };
        if t.posted > 0 {
            return Ok(());
        }
        // A program with no window cannot be asked: end it.
    }
    // SAFETY: opens a handle with the one right that is asked for; closed by `Handle`.
    let h = Handle(unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) });
    if !h.is_valid() {
        return Err(win_err("OpenProcess", last_error()));
    }
    // SAFETY: a valid handle with the terminate right.
    if unsafe { TerminateProcess(h.0, 1) } == 0 {
        return Err(win_err("TerminateProcess", last_error()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("pulse-os-win-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// An owner that is not in the list is not trusted, for the folder and for a child. The owner of a folder that this test makes is the
    /// user of the test, so the list with that user trusts it.
    #[test]
    fn owner_must_be_in_the_list() {
        let d = fresh("owner");
        std::fs::write(d.join("a.db"), b"x").unwrap();
        assert_eq!(untrusted_reason(&d, &trusted_owners().unwrap()).unwrap(), None);
        let why = untrusted_reason(&d, &["S-1-5-32-545".to_string()]).unwrap().expect("a stranger list must refuse");
        assert!(why.contains("belongs to"), "{why}");
        assert_eq!(untrusted_reason(&d.join("missing"), &[]).unwrap(), None, "a folder that is not there is fine");
    }

    /// The well-known SID of the Administrators group has a name; an unknown text has none.
    #[test]
    fn a_sid_gets_its_account_name() {
        let name = account_name_of("S-1-5-32-544").expect("a name for the Administrators group");
        assert!(name.eq_ignore_ascii_case("Administrators"), "{name}");
        assert_eq!(account_name_of("not a sid"), None);
        assert_eq!(account_name_of(&sid_of_account(&name).unwrap()), Some(name));
    }

    /// A junction anywhere in the folder is refused, and the folder is then moved aside with its content, never deleted.
    #[test]
    fn junction_moves_the_folder_aside() {
        let d = fresh("junction");
        let target = fresh("junction-target");
        std::fs::write(d.join("keep.txt"), b"data").unwrap();
        let link = d.join("logs");
        let ok = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&link).arg(&target).output().unwrap();
        assert!(ok.status.success(), "mklink failed");
        let why = untrusted_reason(&d, &trusted_owners().unwrap()).unwrap().expect("a junction must be refused");
        assert!(why.contains("link or junction"), "{why}");
        let aside = move_aside_if_untrusted(&d).unwrap().expect("moved aside");
        assert!(!d.exists(), "the old folder name is free");
        assert_eq!(std::fs::read(aside.join("keep.txt")).unwrap(), b"data", "the content is kept");
        assert!(target.exists(), "the target of the junction is not touched");
        assert_eq!(move_aside_if_untrusted(&d).unwrap(), None, "nothing there now");
    }

    /// The lock sets the owner check at its end: a folder that is good stays good, and a planted junction makes the lock fail.
    #[test]
    fn lock_checks_the_folder_at_its_end() {
        let d = fresh("lock");
        lock_data_dir(&d).unwrap();
        let target = fresh("lock-target");
        let ok = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(d.join("logs")).arg(&target).output().unwrap();
        assert!(ok.status.success(), "mklink failed");
        assert!(lock_data_dir(&d).is_err(), "a junction in the folder must fail the lock");
    }

    /// Old `step-*` folders go; the current one, a young one, a non-step folder, a loose file and a folder with a junction stay.
    #[test]
    fn old_update_steps_are_removed_and_nothing_else() {
        use std::time::Duration;
        let staging = fresh("steps");
        let outside = fresh("steps-outside");
        std::fs::write(outside.join("precious.txt"), b"x").unwrap();
        for n in ["step-1-1", "step-2-2", "step-keep", "other", "step-link"] {
            std::fs::create_dir_all(staging.join(n)).unwrap();
            std::fs::write(staging.join(n).join("f.dll"), b"x").unwrap();
        }
        std::fs::write(staging.join("step-file"), b"x").unwrap();
        let ok = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(staging.join("step-link").join("j")).arg(&outside).output().unwrap();
        assert!(ok.status.success(), "mklink failed");
        let keep = staging.join("step-keep");
        assert_eq!(remove_old_update_steps(&staging, Some(&keep), Duration::from_secs(3600)), 0, "young folders stay");
        assert_eq!(remove_old_update_steps(&staging, Some(&keep), Duration::ZERO), 2);
        assert!(!staging.join("step-1-1").exists() && !staging.join("step-2-2").exists());
        for n in ["step-keep", "other", "step-link", "step-file"] {
            assert!(staging.join(n).exists(), "{n} must stay");
        }
        assert!(outside.join("precious.txt").exists(), "the target of the junction is not touched");
    }
}

/// The SID text of SYSTEM.
const SYSTEM_SID: &str = "S-1-5-18";

/// Should the service end the program that holds the name of the system door? Only a program of another account than SYSTEM, and
/// never one whose owner could not be read (a protected program).
pub fn holder_is_to_end(owner: &str) -> bool {
    !owner.is_empty() && owner != SYSTEM_SID
}

/// The program that serves the pipe `name`: its process number and its owner (the SID text; empty when it cannot be read). The
/// pipe is opened with the right to read attributes only, which is all that the call for the server process needs.
pub fn pipe_server_process(name: &str) -> Option<(u32, String)> {
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    const SHARE_READ_WRITE: u32 = 0x3;
    const OPEN_EXISTING: u32 = 3;
    let wname = wide(name);
    // SAFETY: a NUL ended name; no security attributes and no template file.
    let h = Handle(unsafe { CreateFileW(wname.as_ptr(), FILE_READ_ATTRIBUTES, SHARE_READ_WRITE, null(), OPEN_EXISTING, 0, null_mut()) });
    if !h.is_valid() {
        return None;
    }
    let mut pid = 0u32;
    // SAFETY: a valid pipe handle and an out pointer.
    if unsafe { GetNamedPipeServerProcessId(h.0, &mut pid) } == 0 || pid == 0 {
        return None;
    }
    let owner = processes().into_iter().find(|p| p.pid == pid).map(|p| p.owner).unwrap_or_default();
    Some((pid, owner))
}
