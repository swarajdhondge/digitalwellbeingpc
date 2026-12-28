//! The Unix socket to the service (macOS and Linux). The C calls are declared by hand, as in the service (no `libc`
//! crate, an earlier step decision).

use crate::{MAX_LINE, ServerMustBe};
use std::ffi::c_int;
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn geteuid() -> u32;
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn getpeereid(fd: c_int, euid: *mut u32, egid: *mut u32) -> c_int;
}

#[cfg(not(target_os = "macos"))]
unsafe extern "C" {
    fn getsockopt(fd: c_int, level: c_int, name: c_int, val: *mut std::ffi::c_void, len: *mut u32) -> c_int;
}

/// The user id of the program that runs this code.
pub fn own_uid() -> u32 {
    // SAFETY: a call with no arguments.
    unsafe { geteuid() }
}

/// The user id of the program on the other end of a connected Unix socket, read from the socket itself.
pub fn peer_uid(stream: &impl AsRawFd) -> io::Result<u32> {
    let fd = stream.as_raw_fd();
    #[cfg(target_os = "macos")]
    {
        let (mut uid, mut gid) = (0u32, 0u32);
        // SAFETY: `fd` is a valid socket and the out pointers are valid.
        if unsafe { getpeereid(fd, &mut uid, &mut gid) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(uid)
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
        let rc = unsafe { getsockopt(fd, SOL_SOCKET, SO_PEERCRED, (&mut cred as *mut Ucred).cast(), &mut len) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(cred.uid)
    }
}

fn check_server(stream: &UnixStream, must: ServerMustBe) -> io::Result<()> {
    let server = peer_uid(stream)?;
    let wanted = match must {
        ServerMustBe::SameUser => own_uid(),
        ServerMustBe::SystemService => 0,
    };
    if server != wanted {
        let why = match must {
            ServerMustBe::SameUser => "it runs as another user",
            ServerMustBe::SystemService => "it does not run as root",
        };
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("the program on the other end of the socket is not the Pulse service ({why})"),
        ));
    }
    Ok(())
}

/// An open connection. Read with [`Pipe::reader`] on one thread, write with [`Pipe::writer`] on another.
pub struct Pipe {
    stream: UnixStream,
}

/// Open the socket. A socket that does not exist yet (the service is still starting) or that nobody answers on is
/// tried again until `timeout`. Any other error is returned at once. The server is checked before this returns.
pub fn connect(path: &str, must: ServerMustBe, timeout: Duration) -> io::Result<Pipe> {
    let start = Instant::now();
    loop {
        match UnixStream::connect(path) {
            Ok(stream) => {
                check_server(&stream, must)?;
                return Ok(Pipe { stream });
            }
            Err(e) => {
                let retry = matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused);
                if !retry || start.elapsed() > timeout {
                    return Err(e);
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

impl Pipe {
    pub fn reader(&self) -> io::Result<PipeReader> {
        Ok(PipeReader { stream: self.stream.try_clone()?, buf: Vec::new() })
    }

    pub fn writer(&self) -> io::Result<PipeWriter> {
        Ok(PipeWriter { stream: self.stream.try_clone()? })
    }
}

pub struct PipeReader {
    stream: UnixStream,
    buf: Vec<u8>,
}

impl PipeReader {
    /// The longest wait for the service in one read (`None`: wait for ever). A read that waits longer gives an error of
    /// kind `TimedOut` (or `WouldBlock`, which this call turns into `TimedOut`).
    pub fn set_read_timeout(&mut self, limit: Option<Duration>) -> io::Result<()> {
        self.stream.set_read_timeout(limit)
    }

    /// The next line, without its line feed. `Ok(None)` when the service closed the connection. A line over the limit
    /// is an error (door section A: the service closes the connection for it too).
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
            match self.stream.read(&mut chunk) {
                Ok(0) => return Ok(None),
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "the service did not answer in time"));
                }
                Err(e) => return Err(e),
            }
        }
    }
}

pub struct PipeWriter {
    stream: UnixStream,
}

impl PipeWriter {
    /// Write the whole text (a line with its line feed).
    pub fn send(&mut self, line: &str) -> io::Result<()> {
        self.stream.write_all(line.as_bytes())
    }
}
