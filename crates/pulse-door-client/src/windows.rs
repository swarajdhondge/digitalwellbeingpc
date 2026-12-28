//! The named pipe to the service (Windows). One pipe handle opened for overlapped I/O, so that one thread can wait in
//! a read while another writes (a plain handle makes a write wait for a read that waits for the service).
//!
//! The door's pipe names are in `spec/door.md` section A. The client checks the server before it sends anything: in
//! user mode the server process must run as the same user, in system mode it must run in session 0.

use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_NOT_CONNECTED, HANDLE,
    INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING, ReadFile, SECURITY_IDENTIFICATION, SECURITY_IMPERSONATION,
    SECURITY_SQOS_PRESENT, WriteFile,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_sys::Win32::System::Pipes::{GetNamedPipeServerProcessId, GetNamedPipeServerSessionId};
use windows_sys::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    WaitForSingleObject,
};

const GENERIC_READ: u32 = 0x8000_0000;
/// The write rights of a pipe client: `FILE_WRITE_DATA | FILE_WRITE_ATTRIBUTES`. Not `GENERIC_WRITE`: that also carries
/// `FILE_CREATE_PIPE_INSTANCE`, which the system door does not give to users (a user could make a second instance of the pipe).
const PIPE_CLIENT_WRITE: u32 = 0x0002 | 0x0100;
use crate::{MAX_LINE, ServerMustBe};

pub const SYSTEM_PIPE: &str = r"\\.\pipe\pulse3-system";

fn last_error() -> io::Error {
    io::Error::last_os_error()
}

struct Owned(HANDLE);
// SAFETY: a kernel handle is just a number that any thread of the process may use or close.
unsafe impl Send for Owned {}
unsafe impl Sync for Owned {}
impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: owned by this value and closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The SID of the user of a token, as text.
fn token_user_sid_text(token: HANDLE) -> io::Result<String> {
    let mut need = 0u32;
    // SAFETY: a first call with no buffer gives the size.
    unsafe { GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut need) };
    if need == 0 {
        return Err(last_error());
    }
    let mut buf = vec![0u8; need as usize];
    // SAFETY: `buf` holds `need` bytes.
    if unsafe { GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), need, &mut need) } == 0 {
        return Err(last_error());
    }
    // SAFETY: the buffer starts with a TOKEN_USER whose SID points inside the buffer.
    let sid = unsafe { (*(buf.as_ptr() as *const TOKEN_USER)).User.Sid };
    let mut text: *mut u16 = std::ptr::null_mut();
    // SAFETY: `sid` is valid; `text` receives a LocalAlloc string.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(last_error());
    }
    let mut n = 0;
    // SAFETY: Windows returned a NUL-terminated string.
    while unsafe { *text.add(n) } != 0 {
        n += 1;
    }
    // SAFETY: `n` units were just read.
    let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(text, n) });
    // SAFETY: allocated by ConvertSidToStringSidW with LocalAlloc.
    unsafe { LocalFree(text.cast()) };
    Ok(s)
}

/// The SID text of the user that runs this program.
pub fn own_sid_text() -> io::Result<String> {
    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: `token` is a valid out pointer.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return Err(last_error());
    }
    let token = Owned(token);
    token_user_sid_text(token.0)
}

/// The number that Windows gives the desktop session of this program.
pub fn own_session_id() -> io::Result<u32> {
    let mut id = 0u32;
    // SAFETY: valid out pointer.
    if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut id) } == 0 {
        return Err(last_error());
    }
    Ok(id)
}

/// The door of the user's own service (`spec/door.md` section A).
pub fn user_pipe_name() -> io::Result<String> {
    Ok(format!(r"\\.\pipe\pulse3-user-{}", own_sid_text()?))
}

fn check_server(handle: HANDLE, must: ServerMustBe) -> io::Result<()> {
    let mut pid = 0u32;
    // SAFETY: valid pipe handle and out pointer.
    if unsafe { GetNamedPipeServerProcessId(handle, &mut pid) } == 0 {
        return Err(last_error());
    }
    let refuse = |why: &str| Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("the program on the other end of the pipe is not the Pulse service ({why})")));
    match must {
        ServerMustBe::SystemService => {
            let mut session = u32::MAX;
            // The pipe says in which session its server runs. `ProcessIdToSessionId(pid)` is refused with "access denied" for a
            // normal user, because the service is a protected SYSTEM process (found in the full install test machine).
            // SAFETY: valid pipe handle and out pointer.
            if unsafe { GetNamedPipeServerSessionId(handle, &mut session) } == 0 {
                return Err(last_error());
            }
            if session != 0 {
                return refuse("it does not run in session 0");
            }
            Ok(())
        }
        ServerMustBe::SameUser => {
            // SAFETY: plain call; a null result is handled.
            let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
            if process.is_null() {
                return Err(last_error());
            }
            let process = Owned(process);
            let mut token: HANDLE = std::ptr::null_mut();
            // SAFETY: valid process handle and out pointer.
            if unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token) } == 0 {
                return Err(last_error());
            }
            let token = Owned(token);
            if token_user_sid_text(token.0)? != own_sid_text()? {
                return refuse("it runs as another user");
            }
            Ok(())
        }
    }
}

/// An open pipe. Read with [`Pipe::reader`] on one thread, write with [`Pipe::writer`] on another.
pub struct Pipe {
    handle: Arc<Owned>,
}

/// Open the pipe. A pipe that does not exist yet (the service is still starting) or is busy is tried again until
/// `timeout`. Any other error is returned at once.
pub fn connect(name: &str, must: ServerMustBe, timeout: Duration) -> io::Result<Pipe> {
    let wname = wide(name);
    let start = Instant::now();
    loop {
        // The user door: the service may read who we are, and it may not act as us (SECURITY_IDENTIFICATION). The system door: the
        // server is checked right below, before this client sends one byte, and the server of the system door is the SYSTEM service
        // that writes an export as the caller (door E.3, `data.export`, step 1), which needs SECURITY_IMPERSONATION. A program that is not
        // that service cannot hold the system door (the pipe has the first instance flag), and Windows lets a server act as a client only
        // after the server has read a message, which this client sends only after the check.
        let level = if must == ServerMustBe::SystemService { SECURITY_IMPERSONATION } else { SECURITY_IDENTIFICATION };
        // SAFETY: `wname` is NUL-terminated.
        let h = unsafe {
            CreateFileW(
                wname.as_ptr(),
                GENERIC_READ | PIPE_CLIENT_WRITE,
                FILE_SHARE_NONE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | level,
                std::ptr::null_mut(),
            )
        };
        if h != INVALID_HANDLE_VALUE {
            let pipe = Pipe { handle: Arc::new(Owned(h)) };
            check_server(h, must)?;
            return Ok(pipe);
        }
        let e = last_error();
        let retry = e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32);
        if !retry || start.elapsed() > timeout {
            return Err(e);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

impl Pipe {
    pub fn reader(&self) -> io::Result<PipeReader> {
        Ok(PipeReader { handle: self.handle.clone(), event: new_event()?, buf: Vec::new(), limit: None })
    }

    pub fn writer(&self) -> io::Result<PipeWriter> {
        Ok(PipeWriter { handle: self.handle.clone(), event: new_event()? })
    }
}

fn new_event() -> io::Result<Owned> {
    // SAFETY: a manual reset event with no name and no security attributes.
    let e = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
    if e.is_null() { Err(last_error()) } else { Ok(Owned(e)) }
}

/// One overlapped call, then wait for it to end. Returns the bytes moved, or 0 at the end of the pipe.
/// With a `limit`, a call that is still pending after it is cancelled and the result is an error of kind `TimedOut`.
fn overlapped(handle: HANDLE, event: HANDLE, limit: Option<Duration>, start: impl FnOnce(*mut OVERLAPPED) -> i32) -> io::Result<u32> {
    // SAFETY: all-zero is a valid OVERLAPPED.
    let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
    ov.hEvent = event;
    if start(&mut ov) == 0 {
        let err = last_error();
        if err.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
            return end_of_pipe_or(err);
        }
    }
    let mut n = 0u32;
    if let Some(limit) = limit {
        // SAFETY: valid event handle.
        if unsafe { WaitForSingleObject(event, limit.as_millis().min(u128::from(u32::MAX - 1)) as u32) } != 0 {
            // SAFETY: the one pending call on this handle that uses `ov` is cancelled, then waited for, so `ov` and
            // the buffer of the caller are not used after this function returns.
            unsafe {
                CancelIoEx(handle, &ov);
                GetOverlappedResult(handle, &ov, &mut n, 1);
            }
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the service did not answer in time"));
        }
    }
    // SAFETY: `ov` is the structure that the call above used; it lives until here. TRUE: wait for the end.
    if unsafe { GetOverlappedResult(handle, &ov, &mut n, 1) } == 0 {
        return end_of_pipe_or(last_error());
    }
    Ok(n)
}

fn end_of_pipe_or(err: io::Error) -> io::Result<u32> {
    match err.raw_os_error().map(|c| c as u32) {
        Some(c) if c == ERROR_BROKEN_PIPE || c == ERROR_PIPE_NOT_CONNECTED || c == ERROR_NO_DATA => Ok(0),
        _ => Err(err),
    }
}

pub struct PipeReader {
    handle: Arc<Owned>,
    event: Owned,
    buf: Vec<u8>,
    limit: Option<Duration>,
}

impl PipeReader {
    /// The longest wait for the service in one read (`None`: wait for ever). A read that waits longer is cancelled and
    /// gives an error of kind `TimedOut`.
    pub fn set_read_timeout(&mut self, limit: Option<Duration>) -> io::Result<()> {
        self.limit = limit;
        Ok(())
    }

    /// The next line, without its line feed. `Ok(None)` when the service closed the pipe. A line over the limit is
    /// an error (door section A: the service closes the connection for it too).
    pub fn read_line(&mut self) -> io::Result<Option<String>> {
        loop {
            if let Some(i) = self.buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=i).collect();
                let text = String::from_utf8_lossy(&line[..line.len() - 1]).trim_end_matches('\r').to_string();
                return Ok(Some(text));
            }
            if self.buf.len() > MAX_LINE {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "a line from the service is too long"));
            }
            let mut chunk = [0u8; 8192];
            let (h, ev) = (self.handle.0, self.event.0);
            // SAFETY: `chunk` lives during the call and the wait inside `overlapped`.
            let n = overlapped(h, ev, self.limit, |ov| unsafe { ReadFile(h, chunk.as_mut_ptr().cast(), chunk.len() as u32, std::ptr::null_mut(), ov) })?;
            if n == 0 {
                return Ok(None);
            }
            self.buf.extend_from_slice(&chunk[..n as usize]);
        }
    }
}

pub struct PipeWriter {
    handle: Arc<Owned>,
    event: Owned,
}

impl PipeWriter {
    /// Write the whole text (a line with its line feed).
    pub fn send(&mut self, line: &str) -> io::Result<()> {
        let bytes = line.as_bytes();
        let mut done = 0usize;
        while done < bytes.len() {
            let (h, ev) = (self.handle.0, self.event.0);
            let part = &bytes[done..];
            // SAFETY: `part` lives during the call and the wait inside `overlapped`.
            let n = overlapped(h, ev, None, |ov| unsafe { WriteFile(h, part.as_ptr().cast(), part.len() as u32, std::ptr::null_mut(), ov) })?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "the pipe is closed"));
            }
            done += n as usize;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The server end. Only the test peer of the door uses it (`examples/door_peer.rs`), so that the helper is tested with
// the same pipe code on both ends. The real service has its own.

/// Make the pipe (first instance, only one client, remote clients refused) and wait for one client.
pub fn serve_one(name: &str, wait: Duration) -> io::Result<Pipe> {
    use windows_sys::Win32::Foundation::ERROR_PIPE_CONNECTED;
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    let wname = wide(name);
    // SAFETY: NUL-terminated name; default security (this user and the administrators).
    let h = unsafe {
        CreateNamedPipeW(
            wname.as_ptr(),
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            65536,
            65536,
            0,
            std::ptr::null(),
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(last_error());
    }
    let pipe = Pipe { handle: Arc::new(Owned(h)) };
    let event = new_event()?;
    // SAFETY: all-zero is a valid OVERLAPPED.
    let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
    ov.hEvent = event.0;
    // SAFETY: valid handle and OVERLAPPED that live until the call has ended.
    if unsafe { ConnectNamedPipe(h, &mut ov) } == 0 {
        let err = last_error();
        match err.raw_os_error().map(|c| c as u32) {
            Some(c) if c == ERROR_PIPE_CONNECTED => {}
            Some(c) if c == ERROR_IO_PENDING => {
                // SAFETY: valid event handle.
                if unsafe { WaitForSingleObject(event.0, wait.as_millis().min(u128::from(u32::MAX - 1)) as u32) } != 0 {
                    // SAFETY: the one pending call of this handle is cancelled.
                    unsafe { CancelIoEx(h, &ov) };
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "no client came to the pipe"));
                }
            }
            _ => return Err(err),
        }
    }
    Ok(pipe)
}

impl Pipe {
    /// Server end only: close the connection from our side. The client reads the end of the pipe.
    pub fn disconnect(&self) {
        // SAFETY: valid server pipe handle.
        unsafe { windows_sys::Win32::System::Pipes::DisconnectNamedPipe(self.handle.0) };
    }
}
