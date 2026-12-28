//! One shell for each user. A second start does not open a second shell: it hands its argument (the click
//! target of an alert) to the shell that runs, and ends. With an earlier question the shell runs hidden, so without this a
//! click target would be lost.
//!
//! No plugin crate. On macOS and Linux the first shell listens on a Unix socket in the data
//! folder. On Windows the first shell holds a named mutex and serves a named pipe of this user. The messages are one
//! line of text each, at most [`MAX_MESSAGE`] bytes. The client side is the checked client of the door
//! (`pulse-door-client`): it talks only to a program of the same user.

use std::io;
use std::time::Duration;

/// The longest message of a second start, in bytes. A longer one is cut off and ignored.
pub const MAX_MESSAGE: usize = 256;

/// How long a second start waits for the first shell to take its message (a first shell that is just starting, or that
/// is busy with another message).
#[cfg(windows)]
const HAND_OVER_WAIT: Duration = Duration::from_secs(3);

/// The result of [`claim`].
pub enum Claim {
    /// This is the first shell. Keep the value for as long as the shell runs: it holds the one-instance lock and serves
    /// the messages of later starts to the function that was given to [`claim`].
    First(Server),
    /// Another shell of this user runs and has the message. This one must end.
    Second,
}

/// The one-instance lock of the first shell. Dropping it on Unix removes the socket file.
pub struct Server {
    #[cfg(unix)]
    path: std::path::PathBuf,
    #[cfg(windows)]
    _mutex: windows::Mutex,
}

#[cfg(unix)]
impl Drop for Server {
    fn drop(&mut self) {
        // Only the file of this shell: a later shell may already have a socket of its own at this path, but then this
        // shell was not the first any more, so it was already ended.
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Become the first shell, or hand `message` to the first one. `address` is [`crate::config::shell_address`].
/// `on_message` runs on another thread for each message of a later start.
pub fn claim(address: &str, message: &str, on_message: impl Fn(String) + Send + 'static) -> io::Result<Claim> {
    imp::claim(address, message, on_message)
}

fn clean(message: &str) -> String {
    message.chars().filter(|c| !c.is_control()).take(MAX_MESSAGE).collect()
}

#[cfg(unix)]
mod imp {
    use super::*;
    use pulse_door_client::{ServerMustBe, connect, own_uid, peer_uid};
    use std::io::{BufRead, BufReader, Read};
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::os::unix::net::UnixListener;
    use std::path::Path;

    pub fn claim(address: &str, message: &str, on_message: impl Fn(String) + Send + 'static) -> io::Result<Claim> {
        let path = Path::new(address);
        if let Some(dir) = path.parent() {
            // The folder is private to this user (door section A: mode 0700).
            let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir);
        }
        for _ in 0..2 {
            match connect(address, ServerMustBe::SameUser, Duration::ZERO) {
                Ok(pipe) => {
                    pipe.writer()?.send(&format!("{}\n", clean(message)))?;
                    return Ok(Claim::Second);
                }
                Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => {}
                Err(e) => return Err(e),
            }
            // Nobody answers: a file that is left over from a shell that was killed is removed, then this shell binds.
            let _ = std::fs::remove_file(path);
            match UnixListener::bind(path) {
                Ok(listener) => {
                    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
                    std::thread::spawn(move || serve(listener, on_message));
                    return Ok(Claim::First(Server { path: path.to_path_buf() }));
                }
                // Two shells started at once: the other one bound first. Ask it.
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(io::ErrorKind::AddrInUse, "another shell answers on the socket and then did not"))
    }

    fn serve(listener: UnixListener, on_message: impl Fn(String)) {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            if peer_uid(&stream).ok() != Some(own_uid()) {
                continue;
            }
            // A client that never sends a line must not hold the shell: it has one second.
            let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
            let mut line = String::new();
            let mut reader = BufReader::new(stream.take(MAX_MESSAGE as u64 + 1));
            if reader.read_line(&mut line).is_ok() && !line.trim().is_empty() {
                on_message(clean(line.trim_end_matches(['\r', '\n'])));
            }
        }
    }
}

#[cfg(windows)]
mod windows {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    /// A named mutex that this process holds until it ends.
    pub struct Mutex(HANDLE);
    // SAFETY: a kernel handle is a number that any thread may use or close.
    unsafe impl Send for Mutex {}
    impl Drop for Mutex {
        fn drop(&mut self) {
            // SAFETY: owned by this value and closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// `Some` when this process made the mutex, `None` when another process holds it already.
    pub fn take(name: &str) -> std::io::Result<Option<Mutex>> {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: a NUL-terminated name, default security (this user's session).
        let h = unsafe { CreateMutexW(std::ptr::null(), 1, wide.as_ptr()) };
        if h.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: reads the error of the call above, on the same thread.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // SAFETY: the handle is ours and closed once.
            unsafe { CloseHandle(h) };
            return Ok(None);
        }
        Ok(Some(Mutex(h)))
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use pulse_door_client::{ServerMustBe, connect, serve_one};

    pub fn claim(address: &str, message: &str, on_message: impl Fn(String) + Send + 'static) -> io::Result<Claim> {
        // The mutex says who is first. The name is the pipe name with the characters that a mutex name does not allow
        // replaced (a backslash is not allowed after the prefix).
        let mutex_name = format!("Local\\{}", address.replace('\\', "_").replace('.', "_"));
        match windows::take(&mutex_name)? {
            Some(mutex) => {
                let address = address.to_string();
                std::thread::spawn(move || serve(&address, on_message));
                Ok(Claim::First(Server { _mutex: mutex }))
            }
            None => {
                // The first shell may be between two clients (the pipe is made again after each one): connect waits.
                let pipe = connect(address, ServerMustBe::SameUser, HAND_OVER_WAIT)?;
                pipe.writer()?.send(&format!("{}\n", clean(message)))?;
                Ok(Claim::Second)
            }
        }
    }

    fn serve(address: &str, on_message: impl Fn(String)) {
        loop {
            match serve_one(address, Duration::from_secs(3600)) {
                Ok(pipe) => {
                    if let Ok(mut reader) = pipe.reader() {
                        let _ = reader.set_read_timeout(Some(Duration::from_secs(1)));
                        if let Ok(Some(line)) = reader.read_line() {
                            if !line.trim().is_empty() {
                                on_message(clean(&line));
                            }
                        }
                    }
                    pipe.disconnect();
                }
                Err(e) if e.kind() == io::ErrorKind::TimedOut => {}
                Err(e) => {
                    eprintln!("the shell pipe stopped: {e}");
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        }
    }
}
