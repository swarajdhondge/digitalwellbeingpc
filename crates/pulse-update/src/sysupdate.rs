//! The own update step of a full (system mode) install. The service runs it in its own process, so the person who asks
//! for the update never touches the files that are replaced.
//!
//! What does not depend on is here: the staging, the order of the checks, the downgrade rule, the swap with a way back,
//! and the health check (the new service must answer `hello` within 30 s). What waits for the probe and for a later decision is behind
//! two small traits: `Verifier` (the signature library and the key type) and `Swap` (how the files of one system are replaced).
//!
//! The order is the defence. 1. The package and its signature are copied into `staging` (a folder that only admins may write; the
//! caller makes it). 2. Every check reads the COPY, never the file that the person handed over, so a package that is changed after the
//! copy changes nothing. 3. The signature covers the version text and the payload, so the version cannot be lied about. 4. A version
//! that is not newer than the installed one is refused. 5. Only then are the files replaced.

use crate::version::Version;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The time that a new service has to answer `hello`.
pub const HELLO_WAIT: Duration = Duration::from_secs(30);

/// Checks a signature against the key that is built into the service. The library and the key type are still open.
pub trait Verifier {
    /// `message` is what `signed_message` makes. True only if `signature` is a good signature of it by the built-in key.
    fn verify(&self, message: &[u8], signature: &[u8]) -> bool;
}

/// How the files of one system are replaced and put back (Windows: the program folder and the service entry; macOS: the app and the
/// launch daemon). Each is run in the test machine of that system.
pub trait Swap {
    /// Keep the old files, put the staged package in their place and start the new service.
    fn replace(&mut self, staged_payload: &Path) -> Result<(), String>;
    /// Does the new service answer `hello`? Called until it says yes or `wait` has passed.
    fn hello(&mut self) -> bool;
    /// Put the old files back and start the old service.
    fn restore(&mut self) -> Result<(), String>;
    /// The new service answered: the old files are not needed any more. Nothing to do by default.
    fn commit(&mut self) {}
}

/// The bytes that are signed: the version text, a line end, the payload.
pub fn signed_message(version: &str, payload: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(version.len() + 1 + payload.len());
    m.extend_from_slice(version.as_bytes());
    m.push(b'\n');
    m.extend_from_slice(payload);
    m
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// A file cannot be copied or read.
    Io(String),
    /// The version text is not a version.
    BadVersion(String),
    /// The signature is not good for the built-in key (also: a package of another key, or a changed package).
    BadSignature,
    /// The version is not newer than the installed one.
    NotNewer { offered: String, installed: String },
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::Io(e) => write!(f, "update refused: a file cannot be read: {e}"),
            Refused::BadVersion(v) => write!(f, "update refused: {v:?} is not a version"),
            Refused::BadSignature => write!(f, "update refused: the signature is not good for the key of this install"),
            Refused::NotNewer { offered, installed } => write!(f, "update refused: version {offered} is not newer than {installed}"),
        }
    }
}

impl std::error::Error for Refused {}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The new service answers. The new version runs.
    Updated,
    /// The new service did not answer in time (or the swap failed). The old files are back; the person is told with this text.
    RolledBack(String),
    /// The new service did not answer and the old files could not be put back. The worst case: the person is told.
    RollbackFailed(String),
}

/// A staged package: the copy that all checks read.
#[derive(Debug)]
pub struct Staged {
    pub version: Version,
    pub payload: PathBuf,
}

/// Steps 1 to 4. `source_*` is what the person or the downloader handed over; `staging` is the admin-only folder.
pub fn stage_and_check(
    source_payload: &Path,
    source_signature: &Path,
    version_text: &str,
    installed: &Version,
    staging: &Path,
    verifier: &dyn Verifier,
) -> Result<Staged, Refused> {
    let io = |e: std::io::Error| Refused::Io(e.to_string());
    std::fs::create_dir_all(staging).map_err(io)?;
    let payload = staging.join("payload");
    let signature = staging.join("signature");
    std::fs::copy(source_payload, &payload).map_err(io)?;
    std::fs::copy(source_signature, &signature).map_err(io)?;
    // From here on the copy is read, never the source.
    let bytes = std::fs::read(&payload).map_err(io)?;
    let sig = std::fs::read(&signature).map_err(io)?;
    if !verifier.verify(&signed_message(version_text, &bytes), &sig) {
        return Err(Refused::BadSignature);
    }
    let version = Version::parse(version_text).ok_or_else(|| Refused::BadVersion(version_text.to_string()))?;
    if version <= *installed {
        return Err(Refused::NotNewer { offered: version.to_string(), installed: installed.to_string() });
    }
    Ok(Staged { version, payload })
}

/// Step 5: replace, wait for `hello` up to `wait`, or put the old files back.
pub fn apply(staged: &Staged, swap: &mut dyn Swap, wait: Duration, poll: Duration) -> Outcome {
    if let Err(e) = swap.replace(&staged.payload) {
        return rollback(swap, format!("the new files could not be put in place: {e}"));
    }
    let start = Instant::now();
    loop {
        if swap.hello() {
            swap.commit();
            return Outcome::Updated;
        }
        if start.elapsed() >= wait {
            return rollback(swap, "the new service did not answer in time".to_string());
        }
        std::thread::sleep(poll);
    }
}

/// The whole update step of the service (steps 1 to 5): every check reads the staged copy, and nothing is replaced before the signature,
/// the version text and the order of versions are good. A caller cannot skip a check: this is the one door to `Swap::replace`.
pub fn update_step(
    source_payload: &Path,
    source_signature: &Path,
    version_text: &str,
    installed: &Version,
    staging: &Path,
    verifier: &dyn Verifier,
    swap: &mut dyn Swap,
    wait: Duration,
    poll: Duration,
) -> Result<Outcome, Refused> {
    let staged = stage_and_check(source_payload, source_signature, version_text, installed, staging, verifier)?;
    Ok(apply(&staged, swap, wait, poll))
}

fn rollback(swap: &mut dyn Swap, why: String) -> Outcome {
    match swap.restore() {
        Ok(()) => Outcome::RolledBack(why),
        Err(e) => Outcome::RollbackFailed(format!("{why}; the old files could not be put back: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test key: the "signature" is the message reversed, made with `key`. Only for these tests; no real key or library is chosen.
    struct TestKey(u8);
    impl TestKey {
        fn sign(&self, m: &[u8]) -> Vec<u8> {
            let mut s: Vec<u8> = m.iter().rev().map(|b| b ^ self.0).collect();
            s.push(self.0);
            s
        }
    }
    impl Verifier for TestKey {
        fn verify(&self, m: &[u8], s: &[u8]) -> bool {
            s == self.sign(m)
        }
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pulse-sysupdate-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn offer(base: &Path, key: &TestKey, version: &str, payload: &[u8]) -> (PathBuf, PathBuf) {
        let (p, s) = (base.join("p.bin"), base.join("p.sig"));
        std::fs::write(&p, payload).unwrap();
        std::fs::write(&s, key.sign(&signed_message(version, payload))).unwrap();
        (p, s)
    }

    fn installed() -> Version {
        Version::parse("3.0.0").unwrap()
    }

    #[test]
    fn a_good_newer_package_is_staged() {
        let b = dir("good");
        let (p, s) = offer(&b, &TestKey(7), "3.1.0", b"new files");
        let st = stage_and_check(&p, &s, "3.1.0", &installed(), &b.join("staging"), &TestKey(7)).unwrap();
        assert_eq!(st.version.to_string(), "3.1.0");
        assert_eq!(std::fs::read(&st.payload).unwrap(), b"new files");
    }

    /// Attack 1: the package is changed after the copy. The staged copy is what is checked and applied.
    #[test]
    fn attack_package_replaced_after_the_copy_changes_nothing() {
        let b = dir("swapped");
        let (p, s) = offer(&b, &TestKey(7), "3.1.0", b"new files");
        let st = stage_and_check(&p, &s, "3.1.0", &installed(), &b.join("staging"), &TestKey(7)).unwrap();
        std::fs::write(&p, b"planted program").unwrap();
        assert_eq!(std::fs::read(&st.payload).unwrap(), b"new files", "the staged copy is not the source");
        // A package that is changed BEFORE the copy fails the signature.
        let r = stage_and_check(&p, &s, "3.1.0", &installed(), &b.join("staging2"), &TestKey(7));
        assert_eq!(r.unwrap_err(), Refused::BadSignature);
    }

    /// Attack 2: an older package that is rightly signed.
    #[test]
    fn attack_lower_version_is_refused() {
        let b = dir("lower");
        let (p, s) = offer(&b, &TestKey(7), "2.9.0", b"old files");
        let r = stage_and_check(&p, &s, "2.9.0", &installed(), &b.join("staging"), &TestKey(7)).unwrap_err();
        assert!(matches!(r, Refused::NotNewer { .. }), "{r}");
        // The same version is refused too.
        let (p, s) = offer(&b, &TestKey(7), "3.0.0", b"same");
        assert!(matches!(stage_and_check(&p, &s, "3.0.0", &installed(), &b.join("staging"), &TestKey(7)), Err(Refused::NotNewer { .. })));
        // A lie about the version (signed as 2.9.0, offered as 9.0.0) fails the signature.
        let (p, s) = offer(&b, &TestKey(7), "2.9.0", b"old files");
        assert_eq!(stage_and_check(&p, &s, "9.0.0", &installed(), &b.join("staging"), &TestKey(7)).unwrap_err(), Refused::BadSignature);
    }

    /// Attack 3: a package signed with another key.
    #[test]
    fn attack_other_key_is_refused() {
        let b = dir("otherkey");
        let (p, s) = offer(&b, &TestKey(99), "3.1.0", b"new files");
        let r = stage_and_check(&p, &s, "3.1.0", &installed(), &b.join("staging"), &TestKey(7));
        assert_eq!(r.unwrap_err(), Refused::BadSignature);
    }

    struct FakeSwap {
        replace_ok: bool,
        hello_after: Option<u32>,
        calls: u32,
        restored: bool,
        restore_ok: bool,
    }
    impl Swap for FakeSwap {
        fn replace(&mut self, _p: &Path) -> Result<(), String> {
            if self.replace_ok { Ok(()) } else { Err("disk full".into()) }
        }
        fn hello(&mut self) -> bool {
            self.calls += 1;
            self.hello_after.is_some_and(|n| self.calls > n)
        }
        fn restore(&mut self) -> Result<(), String> {
            self.restored = true;
            if self.restore_ok { Ok(()) } else { Err("locked".into()) }
        }
    }

    fn staged() -> Staged {
        Staged { version: Version::parse("3.1.0").unwrap(), payload: PathBuf::from("x") }
    }
    const POLL: Duration = Duration::from_millis(2);

    #[test]
    fn a_new_service_that_answers_keeps_the_new_files() {
        let mut s = FakeSwap { replace_ok: true, hello_after: Some(2), calls: 0, restored: false, restore_ok: true };
        assert_eq!(apply(&staged(), &mut s, Duration::from_secs(5), POLL), Outcome::Updated);
        assert!(!s.restored);
    }

    #[test]
    fn a_new_service_that_is_silent_rolls_back() {
        let mut s = FakeSwap { replace_ok: true, hello_after: None, calls: 0, restored: false, restore_ok: true };
        let o = apply(&staged(), &mut s, Duration::from_millis(30), POLL);
        assert!(matches!(o, Outcome::RolledBack(_)), "{o:?}");
        assert!(s.restored);
    }

    #[test]
    fn a_failed_swap_rolls_back_and_a_failed_rollback_is_reported() {
        let mut s = FakeSwap { replace_ok: false, hello_after: Some(0), calls: 0, restored: false, restore_ok: true };
        assert!(matches!(apply(&staged(), &mut s, Duration::from_secs(5), POLL), Outcome::RolledBack(_)));
        assert!(s.restored);
        let mut s = FakeSwap { replace_ok: true, hello_after: None, calls: 0, restored: false, restore_ok: false };
        assert!(matches!(apply(&staged(), &mut s, Duration::from_millis(10), POLL), Outcome::RollbackFailed(_)));
    }
}
