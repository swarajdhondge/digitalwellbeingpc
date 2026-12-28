//! The data folder must be on a local disk (data-format 1.1): SQLite's WAL mode needs shared memory,
//! which does not work over a network file system.
//!
//! How a network path is found, per system (and what is NOT found):
//! - Windows: the path is made absolute and the nearest existing folder is resolved (`canonicalize`, which turns a
//!   mapped drive letter into its `\\server\share` form). A UNC path (`\\server\share`, `\\?\UNC\...`) is refused.
//!   For a drive letter, `GetDriveTypeW` must not answer `DRIVE_REMOTE`. NOT found: a folder junction or
//!   symbolic link that points to a network share inside a local drive, DFS roots, a local drive that is itself
//!   a network block device (iSCSI), and a drive type of "unknown".
//! - Linux: the mount table `/proc/self/mountinfo`. The longest mount point that holds the path decides; its file
//!   system type must not be a network type (nfs, cifs, smb3,...) or a virtual-machine shared folder (virtiofs,
//!   9p, vboxsf,...), where WAL does not work either. NOT found: a network share below a local mount that is
//!   reached by a symbolic link in a part of the path that does not exist yet, and a mount table that cannot be read.
//! - macOS: the output of `/sbin/mount` (no libc call is needed), the same rule with the file system type in
//!   brackets (nfs, smbfs, afpfs, webdav,...). NOT found: an automounted (autofs) path that is not mounted yet.
//! - When the check itself cannot run, the folder is allowed and the open report carries a note.

use std::path::{Path, PathBuf};

use crate::error::{Result, StoreError};

/// File system types that are refused (lower case).
const NETWORK_TYPES: &[&str] = &[
    "nfs",
    "nfs3",
    "nfs4",
    "smbfs",
    "smb",
    "smb2",
    "smb3",
    "cifs",
    "afpfs",
    "afs",
    "webdav",
    "davfs",
    "ncpfs",
    "coda",
    "9p",
    "lustre",
    "glusterfs",
    "ceph",
    "virtiofs",
    "vboxsf",
    "vmhgfs",
    "prl_fs",
    "fuse.sshfs",
    "fuse.rclone",
    "fuse.s3fs",
    "fuse.davfs",
    "fuse.glusterfs",
    "fuse.gvfsd-fuse",
];

#[derive(Debug, PartialEq, Eq)]
pub enum Place {
    Local,
    Network(String),
    /// The check could not run; the text says why.
    Unknown(String),
}

/// Refuse a network path. Returns a note when the check could not run (the folder is then allowed).
pub fn require_local(path: &Path) -> Result<Option<String>> {
    match classify(path) {
        Place::Local => Ok(None),
        Place::Network(reason) => Err(StoreError::NetworkPath { path: path.to_path_buf(), reason }),
        Place::Unknown(why) => Ok(Some(why)),
    }
}

fn nearest_existing(path: &Path) -> PathBuf {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut p = abs.as_path();
    loop {
        if p.exists() {
            return p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        }
        match p.parent() {
            Some(parent) => p = parent,
            None => return abs.clone(),
        }
    }
}

pub fn classify(path: &Path) -> Place {
    let real = nearest_existing(path);
    #[cfg(windows)]
    {
        classify_windows(&real)
    }
    #[cfg(not(windows))]
    {
        classify_unix(&real)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Windows

#[cfg(windows)]
fn classify_windows(real: &Path) -> Place {
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(p)) = real.components().next() else {
        return Place::Unknown(format!("{} has no drive or share name", real.display()));
    };
    match p.kind() {
        Prefix::UNC(..) | Prefix::VerbatimUNC(..) => Place::Network("a \\\\server\\share path".to_string()),
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
            use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
            const DRIVE_REMOTE: u32 = 4;
            let root: Vec<u16> = format!("{}:\\", letter as char).encode_utf16().chain(std::iter::once(0)).collect();
            // SAFETY: `root` is a NUL-terminated UTF-16 string that lives through the call.
            let t = unsafe { GetDriveTypeW(root.as_ptr()) };
            if t == DRIVE_REMOTE {
                Place::Network(format!("drive {}: is a network drive", letter as char))
            } else {
                Place::Local
            }
        }
        _ => Place::Unknown("a device path that the check does not know".to_string()),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// macOS and Linux

#[cfg(not(windows))]
fn classify_unix(real: &Path) -> Place {
    let table = match read_mount_table() {
        Ok(t) => t,
        Err(why) => return Place::Unknown(why),
    };
    match find_fs_type(&table, real) {
        Some(t) if is_network_type(&t) => Place::Network(format!("the file system type is `{t}`")),
        Some(_) => Place::Local,
        None => Place::Unknown(format!("no mount point of the mount table holds {}", real.display())),
    }
}

#[cfg(not(windows))]
fn read_mount_table() -> std::result::Result<Vec<(PathBuf, String)>, String> {
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/self/mountinfo")
            .map_err(|e| format!("cannot read /proc/self/mountinfo: {e}"))?;
        Ok(parse_linux_mountinfo(&text))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let out =
            std::process::Command::new("/sbin/mount").output().map_err(|e| format!("cannot run /sbin/mount: {e}"))?;
        if !out.status.success() {
            return Err(format!("/sbin/mount exited with {}", out.status));
        }
        Ok(parse_bsd_mount(&String::from_utf8_lossy(&out.stdout)))
    }
}

#[allow(dead_code)]
pub fn is_network_type(fs_type: &str) -> bool {
    let t = fs_type.to_ascii_lowercase();
    NETWORK_TYPES.contains(&t.as_str()) || (t.starts_with("fuse.") && t.contains("sshfs"))
}

/// The file system type of the longest mount point that holds `path`.
#[allow(dead_code)]
pub fn find_fs_type(table: &[(PathBuf, String)], path: &Path) -> Option<String> {
    table
        .iter()
        .filter(|(mp, _)| path.starts_with(mp))
        .max_by_key(|(mp, _)| mp.components().count())
        .map(|(_, t)| t.clone())
}

#[allow(dead_code)] // the mount table parsers are used by one system each; the tests run both
fn unescape_octal(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            let v = ((b[i + 1] - b'0') as u32 * 64 + (b[i + 2] - b'0') as u32 * 8 + (b[i + 3] - b'0') as u32) as u8;
            out.push(v);
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `/proc/self/mountinfo`: `36 35 98:0 /root /mount/point opts... - fstype source superopts`.
#[allow(dead_code)]
pub fn parse_linux_mountinfo(text: &str) -> Vec<(PathBuf, String)> {
    let mut v = Vec::new();
    for line in text.lines() {
        let Some((left, right)) = line.split_once(" - ") else { continue };
        let fields: Vec<&str> = left.split(' ').collect();
        let Some(mp) = fields.get(4) else { continue };
        let Some(fs_type) = right.split(' ').next() else { continue };
        v.push((PathBuf::from(unescape_octal(mp)), fs_type.to_string()));
    }
    v
}

/// Output of `/sbin/mount` on macOS and the BSDs: `//user@host/share on /Volumes/share (smbfs, nodev, nosuid)`.
#[allow(dead_code)]
pub fn parse_bsd_mount(text: &str) -> Vec<(PathBuf, String)> {
    let mut v = Vec::new();
    for line in text.lines() {
        let Some(open) = line.rfind(" (") else { continue };
        let head = &line[..open];
        let opts = line[open + 2..].trim_end_matches(')');
        let Some(fs_type) = opts.split(',').next().map(str::trim) else { continue };
        let Some(on) = head.find(" on /") else { continue };
        let mount_point = &head[on + 4..];
        v.push((PathBuf::from(mount_point), fs_type.to_string()));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linux_table_finds_the_longest_mount_and_its_type() {
        let t = parse_linux_mountinfo(
            "22 1 8:1 / / rw,relatime shared:1 - ext4 /dev/sda1 rw\n\
             40 22 0:35 / /mnt/share\\040one rw shared:9 - cifs //srv/share rw,vers=3.0\n\
             41 22 0:36 / /data rw - virtiofs share rw\n",
        );
        assert_eq!(find_fs_type(&t, Path::new("/home/a/pulse")).as_deref(), Some("ext4"));
        assert_eq!(find_fs_type(&t, Path::new("/mnt/share one/pulse")).as_deref(), Some("cifs"));
        assert!(is_network_type("cifs"));
        assert!(is_network_type("virtiofs"));
        assert!(!is_network_type("ext4"));
    }

    #[test]
    fn mac_table_finds_smb_and_apfs() {
        let t = parse_bsd_mount(
            "/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)\n\
             //me@nas/docs on /Volumes/docs (smbfs, nodev, nosuid, mounted by me)\n\
             /dev/disk3s5 on /System/Volumes/Data (apfs, local, journaled, nobrowse)\n",
        );
        assert_eq!(find_fs_type(&t, Path::new("/Volumes/docs/Pulse")).as_deref(), Some("smbfs"));
        assert_eq!(find_fs_type(&t, Path::new("/System/Volumes/Data/Users/a")).as_deref(), Some("apfs"));
        assert!(is_network_type("smbfs"));
        assert!(is_network_type("nfs"));
        assert!(!is_network_type("apfs"));
    }

    #[test]
    fn a_normal_local_folder_is_local_also_when_it_does_not_exist_yet() {
        let p = classify(&std::env::temp_dir());
        assert!(!matches!(p, Place::Network(_)), "the temp folder was called a network path: {p:?}");
        // on macOS and Linux the mount table can be read in every test machine, so the answer must be a sure "local"
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            assert_eq!(p, Place::Local);
            assert_eq!(classify(&std::env::temp_dir().join("not-made-yet").join("and-not-this-either")), Place::Local);
        }
        assert!(require_local(&std::env::temp_dir()).unwrap().is_none() || cfg!(windows));
    }
}
