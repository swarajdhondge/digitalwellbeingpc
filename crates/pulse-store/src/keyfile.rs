//! The system's random source, the key file and its second copy (data-format 2.6).
//!
//! The key is 32 bytes from the operating system's random source: `/dev/urandom` through the standard library on
//! Unix, `BCryptGenRandom` through `windows-sys` on Windows. The key file is 40 bytes: `PULSEK01`, then the key.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

pub type Key = [u8; 32];

pub const KEY_NAME: &str = "pulse.key";
pub const KEY_BAK_NAME: &str = "pulse.key.bak";
pub const KEY_MAGIC: &[u8; 8] = b"PULSEK01";

/// Fill `buf` from the operating system's random source.
pub fn os_random(buf: &mut [u8]) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Read;
        fs::File::open("/dev/urandom")?.read_exact(buf)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Cryptography::{BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom};
        // SAFETY: `buf` is a valid writable slice for its whole length; a null algorithm handle is allowed
        // together with BCRYPT_USE_SYSTEM_PREFERRED_RNG.
        let status = unsafe {
            BCryptGenRandom(std::ptr::null_mut(), buf.as_mut_ptr(), buf.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG)
        };
        if status == 0 {
            Ok(())
        } else {
            Err(io::Error::other(format!("BCryptGenRandom failed with status 0x{status:08x}")))
        }
    }
}

pub fn random_key() -> io::Result<Key> {
    let mut k = [0u8; 32];
    os_random(&mut k)?;
    Ok(k)
}

/// A version 4 UUID (16 bytes) from the system's random source: no UUID library.
pub fn new_uuid() -> io::Result<[u8; 16]> {
    let mut u = [0u8; 16];
    os_random(&mut u)?;
    u[6] = (u[6] & 0x0f) | 0x40;
    u[8] = (u[8] & 0x3f) | 0x80;
    Ok(u)
}

/// The usual text of a UUID, lower case: `xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`.
pub fn uuid_text(u: &[u8; 16]) -> String {
    let h = hex(u);
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

pub fn hex(bytes: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(D[(b >> 4) as usize] as char);
        s.push(D[(b & 15) as usize] as char);
    }
    s
}

/// What is wrong with a key file.
#[derive(Debug)]
pub enum KeyFileProblem {
    Missing,
    Bad(String),
    Io(io::Error),
}

/// Write `<name>.new`, flush it to disk, rename it to `<name>` (data-format 2.6). On Unix the mode is 0600.
pub fn write_key_file(dir: &Path, name: &str, key: &Key) -> io::Result<()> {
    let tmp = dir.join(format!("{name}.new"));
    let _ = fs::remove_file(&tmp); // a half-written `.new` of an earlier crash
    let mut o = fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(&tmp)?;
    f.write_all(KEY_MAGIC)?;
    f.write_all(key)?;
    f.sync_all()?;
    drop(f);
    fs::rename(&tmp, dir.join(name))
}

pub fn read_key_file(path: &Path) -> Result<Key, KeyFileProblem> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(KeyFileProblem::Missing),
        Err(e) => return Err(KeyFileProblem::Io(e)),
    };
    if bytes.len() != 40 || &bytes[..8] != KEY_MAGIC {
        return Err(KeyFileProblem::Bad(format!(
            "it is {} bytes and does not start with PULSEK01 (40 bytes expected)",
            bytes.len()
        )));
    }
    let mut k = [0u8; 32];
    k.copy_from_slice(&bytes[8..]);
    Ok(k)
}

/// Make a new key and write `pulse.key` and then `pulse.key.bak`.
pub fn create_key_files(dir: &Path) -> io::Result<Key> {
    let key = random_key()?;
    write_key_file(dir, KEY_NAME, &key)?;
    write_key_file(dir, KEY_BAK_NAME, &key)?;
    Ok(key)
}
