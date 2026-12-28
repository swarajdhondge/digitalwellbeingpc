//! The Unix socket. Folder mode 0700 and socket mode 0600 (door A, user mode); in system mode the `run` folder is 0755 and the
//! socket 0666, and the caller is still read from the socket; the peer is read with the system's own
//! call (`getpeereid` or `SO_PEERCRED`).
//!
//! One start at a time: a lock file next to the socket is taken before the socket file is touched, and
//! kept while the door is open. Only the holder may test, remove a stale file and bind. The lock file is never removed (a
//! removed lock file lets two starts hold two different files).

use super::{Accepted, BindError, Closer, Door, Listener};
use std::fs::File;
use std::io::{self, BufReader};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The longest socket path that every Unix accepts (macOS 104 bytes with the end mark).
const MAX_PATH_BYTES: usize = 100;

struct StreamCloser(UnixStream);

impl Closer for StreamCloser {
    fn close(&self) {
        // The other end may be gone already; that is the aim.
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}

struct UnixDoor {
    listener: UnixListener,
    path: PathBuf,
    stop: Arc<AtomicBool>,
    /// The device and inode of the socket file that this door made: only that file is removed at the end.
    file_id: Option<(u64, u64)>,
    /// The lock of this start; it is released when the door is dropped.
    _lock: File,
}

impl Drop for UnixDoor {
    fn drop(&mut self) {
        // The socket file is ours: remove it, so that the next start finds no stale file. Not when the path holds another
        // file by now (a file of another service must stay).
        if let (Some(id), Ok(m)) = (self.file_id, std::fs::symlink_metadata(&self.path)) {
            if (m.dev(), m.ino()) == id {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}

/// Take the lock of the start. `AlreadyRunning` when another start (or a running service) of this user holds it.
fn take_start_lock(address: &str) -> Result<File, BindError> {
    let lock_path = format!("{address}.lock");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(&lock_path)
        .map_err(|e| BindError::Failed(format!("cannot open the lock file of the door: {e}")))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(BindError::AlreadyRunning),
        Err(std::fs::TryLockError::Error(e)) => Err(BindError::Failed(format!("cannot lock the door: {e}"))),
    }
}

impl Listener for UnixDoor {
    fn accept(&mut self) -> io::Result<Option<Accepted>> {
        loop {
            let (stream, _) = match self.listener.accept() {
                Ok(c) => c,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            if self.stop.load(Ordering::SeqCst) {
                return Ok(None);
            }
            let reader = stream.try_clone()?;
            let peer = stream.try_clone()?;
            let closer = stream.try_clone()?;
            return Ok(Some(Accepted {
                reader: Box::new(BufReader::new(reader)),
                writer: Box::new(stream),
                closer: Arc::new(StreamCloser(closer)),
                resolve: Box::new(move || crate::os::peer_identity(&peer)),
            }));
        }
    }
}

/// Open the door. `system`: the door of system mode (door A): the `run` folder is open to all users (mode 0755) and the socket
/// too (mode 0666), because every user of the PC may open it. The service reads who calls from the socket (door C).
pub fn bind(address: &str, system: bool) -> Result<Door, BindError> {
    let path = Path::new(address);
    if address.len() >= MAX_PATH_BYTES {
        return Err(BindError::Failed(format!(
            "the socket path is {} bytes long; a Unix socket path may have at most {} bytes",
            address.len(),
            MAX_PATH_BYTES - 1
        )));
    }
    if let Some(dir) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(if system { 0o755 } else { 0o700 })
            .create(dir)
            .map_err(|e| BindError::Failed(format!("cannot make the folder of the door: {e}")))?;
        if system {
            // A mask of the process may have narrowed the mode: the `run` folder is open to every user (door A).
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| BindError::Failed(format!("cannot set the mode of the folder of the door: {e}")))?;
        }
    }
    // Only the holder of the lock may touch the socket file.
    let lock = take_start_lock(address)?;
    if path.exists() {
        match UnixStream::connect(path) {
            // A service answers: this is a second service of the same user. Touch nothing.
            Ok(_) => return Err(BindError::AlreadyRunning),
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused || e.kind() == io::ErrorKind::NotFound => {
                // Nobody answers: the file is stale (a service that was killed). Remove it (door A).
                std::fs::remove_file(path).map_err(|e| BindError::Failed(format!("cannot remove the stale socket file: {e}")))?;
            }
            Err(e) => return Err(BindError::Failed(format!("cannot test the socket of the door: {e}"))),
        }
    }
    let listener = match UnixListener::bind(path) {
        Ok(l) => l,
        // The name was taken between the test and the bind: another service just started.
        Err(e) if e.kind() == io::ErrorKind::AddrInUse => return Err(BindError::AlreadyRunning),
        Err(e) => return Err(BindError::Failed(format!("cannot open the door: {e}"))),
    };
    let file_id = std::fs::symlink_metadata(path).ok().map(|m| (m.dev(), m.ino()));
    let door = UnixDoor { listener, path: path.to_path_buf(), stop: Arc::new(AtomicBool::new(false)), file_id, _lock: lock };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(if system { 0o666 } else { 0o600 }))
        .map_err(|e| BindError::Failed(format!("cannot set the mode of the socket: {e}")))?;
    let stop = door.stop.clone();
    let wake_path = door.path.clone();
    let waker: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        stop.store(true, Ordering::SeqCst);
        // A connection wakes the thread that waits in `accept`.
        let _ = UnixStream::connect(&wake_path);
    });
    Ok(Door { listener: Box::new(door), waker, address: address.to_string() })
}
