//! The `Swap` of the full install that works file by file, so it is the same on Windows and on Unix and a Linux test machine tests it.
//!
//! Why file by file and not the folder: the program that runs the update step lives in the folder that is replaced, and Windows does not
//! rename a folder that holds a running program. A running program file CAN be renamed, so every file that exists is renamed to
//! `<name>.pulse-old` and the new file is copied in its place. A way back removes the new files and renames the old ones back. The things that
//! are system specific are closures from the caller: stop and start the service, ask `hello`.

use crate::sysupdate::Swap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The end of the name that an old file gets while an update runs.
pub const OLD_SUFFIX: &str = ".pulse-old";

pub struct FolderSwap {
    /// The program folder that is replaced (`C:\Program Files\Pulse`).
    pub program_dir: PathBuf,
    /// A folder that only admins may write, where the package is unpacked (a sub folder of the staging folder).
    pub work_dir: PathBuf,
    pub stop_service: Box<dyn FnMut() -> Result<(), String>>,
    pub start_service: Box<dyn FnMut() -> Result<(), String>>,
    /// True once the new service answers `hello` with the new version.
    pub hello_probe: Box<dyn FnMut() -> bool>,
    /// What was done: (path in the program folder, whether an old file was renamed to `.pulse-old`).
    done: Vec<(PathBuf, bool)>,
}

impl FolderSwap {
    pub fn new(
        program_dir: PathBuf,
        work_dir: PathBuf,
        stop_service: Box<dyn FnMut() -> Result<(), String>>,
        start_service: Box<dyn FnMut() -> Result<(), String>>,
        hello_probe: Box<dyn FnMut() -> bool>,
    ) -> FolderSwap {
        FolderSwap { program_dir, work_dir, stop_service, start_service, hello_probe, done: Vec::new() }
    }
}

fn old_name(p: &Path) -> PathBuf {
    let mut n = p.as_os_str().to_os_string();
    n.push(OLD_SUFFIX);
    PathBuf::from(n)
}

/// Unpack a package (a tar or zip file; `tar` of Windows 10 and later, macOS and Linux reads both) into the empty folder `dest`.
fn unpack(payload: &Path, dest: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|e| format!("cannot make {}: {e}", dest.display()))?;
    let tar = if cfg!(windows) {
        PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string())).join("System32").join("tar.exe")
    } else {
        PathBuf::from("tar")
    };
    let out = Command::new(&tar).arg("-xf").arg(payload).arg("-C").arg(dest).output().map_err(|e| format!("cannot start tar: {e}"))?;
    if !out.status.success() {
        return Err(format!("tar failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(())
}

/// Every file under `root`, as a path relative to `root`.
fn files_under(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut found = Vec::new();
    let mut todo = vec![PathBuf::new()];
    while let Some(rel) = todo.pop() {
        for entry in std::fs::read_dir(root.join(&rel)).map_err(|e| format!("cannot read {}: {e}", root.join(&rel).display()))? {
            let entry = entry.map_err(|e| e.to_string())?;
            let r = rel.join(entry.file_name());
            if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                todo.push(r);
            } else {
                found.push(r);
            }
        }
    }
    found.sort();
    Ok(found)
}

impl Swap for FolderSwap {
    fn replace(&mut self, staged_payload: &Path) -> Result<(), String> {
        self.done.clear();
        let new_dir = self.work_dir.join("new");
        if new_dir.exists() {
            std::fs::remove_dir_all(&new_dir).map_err(|e| format!("cannot clear {}: {e}", new_dir.display()))?;
        }
        unpack(staged_payload, &new_dir)?;
        let files = files_under(&new_dir)?;
        if files.is_empty() {
            return Err("the package holds no file".to_string());
        }
        (self.stop_service)()?;
        for rel in files {
            let dest = self.program_dir.join(&rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("cannot make {}: {e}", parent.display()))?;
            }
            let old = old_name(&dest);
            let had = dest.exists();
            if had {
                if old.exists() {
                    std::fs::remove_file(&old).map_err(|e| format!("cannot clear {}: {e}", old.display()))?;
                }
                std::fs::rename(&dest, &old).map_err(|e| format!("cannot move {} aside: {e}", dest.display()))?;
            }
            self.done.push((dest.clone(), had));
            std::fs::copy(new_dir.join(&rel), &dest).map_err(|e| format!("cannot copy {}: {e}", dest.display()))?;
        }
        (self.start_service)()
    }

    fn hello(&mut self) -> bool {
        (self.hello_probe)()
    }

    fn restore(&mut self) -> Result<(), String> {
        // The new service may run or not: stop it, so that its files can be removed. A service that is already stopped is not an error here.
        let _ = (self.stop_service)();
        let mut failed = Vec::new();
        while let Some((dest, had)) = self.done.pop() {
            if dest.exists() {
                if let Err(e) = std::fs::remove_file(&dest) {
                    failed.push(format!("{}: {e}", dest.display()));
                    continue;
                }
            }
            if had {
                if let Err(e) = std::fs::rename(old_name(&dest), &dest) {
                    failed.push(format!("{}: {e}", dest.display()));
                }
            }
        }
        if !failed.is_empty() {
            return Err(failed.join("; "));
        }
        (self.start_service)()
    }

    fn commit(&mut self) {
        for (dest, had) in self.done.drain(..) {
            if had {
                // An old file that cannot be removed now (it is still open) stays as `.pulse-old`; the next update clears it first.
                let _ = std::fs::remove_file(old_name(&dest));
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::sign::{self, tests::test_seed, Ed25519Verifier};
    use crate::sysupdate::{apply, stage_and_check, update_step, Outcome, Refused};
    use crate::version::Version;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pulse-folderswap-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A package: a tar file of the files `(name, text)`.
    fn make_tar(base: &Path, files: &[(&str, &str)]) -> PathBuf {
        let src = base.join("pack-src");
        std::fs::remove_dir_all(&src).ok();
        std::fs::create_dir_all(&src).unwrap();
        for (n, t) in files {
            std::fs::write(src.join(n), t).unwrap();
        }
        let out = base.join("pack.tar");
        let st = Command::new("tar").arg("-cf").arg(&out).arg("-C").arg(&src).arg(".").status().unwrap();
        assert!(st.success());
        out
    }

    struct Rig {
        base: PathBuf,
        program: PathBuf,
        log: Rc<RefCell<Vec<&'static str>>>,
    }

    fn rig(name: &str) -> Rig {
        let base = dir(name);
        let program = base.join("program");
        std::fs::create_dir_all(&program).unwrap();
        std::fs::write(program.join("service.bin"), "old service").unwrap();
        std::fs::write(program.join("keep.bin"), "old only").unwrap();
        Rig { base, program, log: Rc::new(RefCell::new(Vec::new())) }
    }

    fn swap_for(r: &Rig, hello_after_start: bool) -> FolderSwap {
        let (l1, l2) = (r.log.clone(), r.log.clone());
        FolderSwap::new(
            r.program.clone(),
            r.base.join("staging").join("work"),
            Box::new(move || { l1.borrow_mut().push("stop"); Ok(()) }),
            Box::new(move || { l2.borrow_mut().push("start"); Ok(()) }),
            Box::new(move || hello_after_start),
        )
    }

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn a_signed_package_replaces_the_files_and_the_old_ones_are_cleared() {
        let r = rig("good");
        let seed = test_seed("good");
        let tar = make_tar(&r.base, &[("service.bin", "new service"), ("extra.bin", "added")]);
        let sig = r.base.join("pack.sig");
        std::fs::write(&sig, sign::sign(&seed, "3.1.0", &std::fs::read(&tar).unwrap())).unwrap();
        let v = Ed25519Verifier::from_public_bytes(&sign::public_key(&seed)).unwrap();
        let mut swap = swap_for(&r, true);
        let out = update_step(&tar, &sig, "3.1.0", &Version::parse("3.0.0").unwrap(), &r.base.join("staging"), &v, &mut swap, Duration::from_secs(2), Duration::from_millis(5));
        assert_eq!(out.unwrap(), Outcome::Updated);
        assert_eq!(read(&r.program.join("service.bin")), "new service");
        assert_eq!(read(&r.program.join("extra.bin")), "added");
        assert_eq!(read(&r.program.join("keep.bin")), "old only", "a file that the package does not hold stays");
        assert!(!old_name(&r.program.join("service.bin")).exists(), "the old file is cleared after hello");
        assert_eq!(*r.log.borrow(), ["stop", "start"]);
    }

    /// The new service is silent: the old files come back, the added file goes, the old service starts again.
    #[test]
    fn a_silent_new_service_puts_the_old_files_back() {
        let r = rig("silent");
        let seed = test_seed("silent");
        let tar = make_tar(&r.base, &[("service.bin", "broken service"), ("extra.bin", "added")]);
        let staged = {
            let sig = r.base.join("pack.sig");
            std::fs::write(&sig, sign::sign(&seed, "3.1.0", &std::fs::read(&tar).unwrap())).unwrap();
            let v = Ed25519Verifier::from_public_bytes(&sign::public_key(&seed)).unwrap();
            stage_and_check(&tar, &sig, "3.1.0", &Version::parse("3.0.0").unwrap(), &r.base.join("staging"), &v).unwrap()
        };
        let mut swap = swap_for(&r, false);
        let o = apply(&staged, &mut swap, Duration::from_millis(40), Duration::from_millis(5));
        assert!(matches!(o, Outcome::RolledBack(_)), "{o:?}");
        assert_eq!(read(&r.program.join("service.bin")), "old service");
        assert_eq!(read(&r.program.join("keep.bin")), "old only");
        assert!(!r.program.join("extra.bin").exists());
        assert!(!old_name(&r.program.join("service.bin")).exists());
        assert_eq!(r.log.borrow().last(), Some(&"start"), "the old service is started again");
    }

    /// The three attacks of, sent straight to the update step with the real Ed25519 check: nothing in the program folder changes.
    #[test]
    fn the_three_attacks_are_refused_and_change_no_file() {
        let r = rig("attacks");
        let (good, other) = (test_seed("good"), test_seed("other"));
        let v = Ed25519Verifier::from_public_bytes(&sign::public_key(&good)).unwrap();
        let installed = Version::parse("3.0.0").unwrap();
        let tar = make_tar(&r.base, &[("service.bin", "planted")]);
        let payload = std::fs::read(&tar).unwrap();
        let step = |sigbytes: &[u8], version: &str, n: &str| {
            let sig = r.base.join(format!("{n}.sig"));
            std::fs::write(&sig, sigbytes).unwrap();
            let mut swap = swap_for(&r, true);
            update_step(&tar, &sig, version, &installed, &r.base.join(format!("staging-{n}")), &v, &mut swap, Duration::from_secs(1), Duration::from_millis(5))
        };
        // Unsigned: an empty file, and a file of the wrong length.
        assert_eq!(step(&[], "3.1.0", "none").unwrap_err(), Refused::BadSignature);
        assert_eq!(step(&[7u8; 64], "3.1.0", "junk").unwrap_err(), Refused::BadSignature);
        // Attack 3: signed with another key.
        assert_eq!(step(&sign::sign(&other, "3.1.0", &payload), "3.1.0", "other").unwrap_err(), Refused::BadSignature);
        // Attack 2: rightly signed, but not newer; and a lie about the version.
        assert!(matches!(step(&sign::sign(&good, "2.9.0", &payload), "2.9.0", "low").unwrap_err(), Refused::NotNewer { .. }));
        assert_eq!(step(&sign::sign(&good, "2.9.0", &payload), "9.9.9", "lie").unwrap_err(), Refused::BadSignature);
        // Attack 1: a package changed after it was signed.
        let mut changed = payload.clone();
        changed.push(0);
        std::fs::write(&tar, &changed).unwrap();
        assert_eq!(step(&sign::sign(&good, "3.1.0", &payload), "3.1.0", "changed").unwrap_err(), Refused::BadSignature);
        assert_eq!(read(&r.program.join("service.bin")), "old service", "no attack changed a program file");
        assert!(r.log.borrow().is_empty(), "no attack stopped the service");
    }
}
