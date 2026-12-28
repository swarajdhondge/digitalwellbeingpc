//! The free space of the volume that holds a folder. Used to tell a full disk from a damaged file when SQLite reports only
//! "disk I/O error" (a write, a sync or the growth of the `-shm` file that fails with no space left says that and no more).

use std::path::Path;

/// Below this the disk is taken as full when a write or sync of SQLite fails (a file write needs a few pages; 16 MiB is far
/// above what one Pulse step needs and far below a disk that merely feels full).
pub const LOW_SPACE_BYTES: u64 = 16 * 1024 * 1024;

/// The free bytes of the volume that holds `dir` (the nearest folder that exists), for the caller who may write there. None when
/// it cannot be read.
pub fn free_bytes(dir: &Path) -> Option<u64> {
    let mut at = Some(dir);
    while let Some(d) = at {
        if d.exists() {
            return free_bytes_of(d);
        }
        at = d.parent();
    }
    None
}

/// The free space of the volume that holds `dir` is read and is below `LOW_SPACE_BYTES`.
pub fn is_low_on_space(dir: &Path) -> bool {
    free_bytes(dir).is_some_and(|n| n < LOW_SPACE_BYTES)
}

#[cfg(windows)]
fn free_bytes_of(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut free_to_caller = 0u64;
    let (mut total, mut free) = (0u64, 0u64);
    // SAFETY: a NUL-terminated path and three valid places for the answers.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_to_caller, &mut total, &mut free) };
    (ok != 0).then_some(free_to_caller)
}

#[cfg(unix)]
fn free_bytes_of(dir: &Path) -> Option<u64> {
    use std::ffi::{c_char, c_int, CString};
    use std::os::unix::ffi::OsStrExt;
    unsafe extern "C" {
        fn statvfs(path: *const c_char, buf: *mut u8) -> c_int;
    }
    let path = CString::new(dir.as_os_str().as_bytes()).ok()?;
    // `struct statvfs` is larger than the first five fields; 512 bytes cover it on macOS, glibc and musl. Layout of the fields
    // that are read (C calls are declared by hand, as in `os/unix.rs`): `f_bsize` and `f_frsize` are `unsigned long`; Linux has
    // `fsblkcnt_t` of 64 bits (blocks at 16, free at 24, available at 32), macOS 32 bits (blocks at 16, free at 20, available at 24).
    let mut buf = [0u64; 64];
    // SAFETY: a NUL-terminated path and a buffer that is larger than the struct.
    let rc = unsafe { statvfs(path.as_ptr(), buf.as_mut_ptr().cast::<u8>()) };
    if rc != 0 {
        return None;
    }
    let frsize = buf[1];
    #[cfg(target_os = "macos")]
    let avail = u64::from(u32::from_ne_bytes(buf[3].to_ne_bytes()[..4].try_into().ok()?));
    #[cfg(not(target_os = "macos"))]
    let avail = buf[4];
    Some(avail.saturating_mul(frsize))
}

#[cfg(not(any(windows, unix)))]
fn free_bytes_of(_dir: &Path) -> Option<u64> {
    None
}
