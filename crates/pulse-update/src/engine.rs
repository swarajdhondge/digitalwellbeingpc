//! The work of an update: look in the feed, copy the package into `packages\` and check it, hand over to `Update.exe`.
//! It is plain and blocking; the service runs it on a thread of its own (`pulse-service/src/updater.rs`).

use crate::feed::{self, Asset, FeedError};
use crate::install::Layout;
use crate::sha256;
use crate::version::Version;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub enum UpdateError {
    Feed(FeedError),
    /// The package named by the feed is not in the feed folder, or cannot be copied.
    Copy(PathBuf, std::io::Error),
    /// The package that was copied does not have the SHA-256 of the feed. The copy is removed.
    BadHash { file: String, wanted: String, got: String },
    /// `Update.exe` could not be started.
    Start(std::io::Error),
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::Feed(e) => write!(f, "{e}"),
            UpdateError::Copy(p, e) => write!(f, "the package {} cannot be copied: {e}", p.display()),
            UpdateError::BadHash { file, wanted, got } => write!(f, "the package {file} has the wrong SHA-256 (the feed says {wanted}, the file has {got})"),
            UpdateError::Start(e) => write!(f, "Update.exe could not be started: {e}"),
        }
    }
}

impl std::error::Error for UpdateError {}

impl From<FeedError> for UpdateError {
    fn from(e: FeedError) -> Self {
        UpdateError::Feed(e)
    }
}

/// An update source that is a folder, for the installed package `current`.
#[derive(Debug, Clone)]
pub struct Engine {
    pub layout: Layout,
    pub feed_dir: PathBuf,
    pub package_id: String,
    pub channel: String,
    pub current: Version,
}

impl Engine {
    /// Look in the feed. `Some` is a package that is newer than the installed one.
    pub fn check(&self) -> Result<Option<Asset>, UpdateError> {
        let assets = feed::read_feed(&self.feed_dir, &self.channel)?;
        Ok(feed::newest_full(&assets, &self.package_id, &self.current).cloned())
    }

    /// Copy the package of `asset` into `packages\` and check its SHA-256 (when the feed has one). The file is written under a
    /// name with `.part` and renamed when it is whole, so a package that is half copied is never taken for a pending one.
    /// Returns the path of the package. A package that is already there with the right hash is not copied again.
    pub fn download(&self, asset: &Asset) -> Result<PathBuf, UpdateError> {
        let dest = self.layout.packages_dir.join(&asset.file_name);
        if dest.is_file() && hash_ok(&dest, &asset.sha256).is_ok() {
            return Ok(dest);
        }
        let src = self.feed_dir.join(&asset.file_name);
        std::fs::create_dir_all(&self.layout.packages_dir).map_err(|e| UpdateError::Copy(self.layout.packages_dir.clone(), e))?;
        let part = self.layout.packages_dir.join(format!("{}.part", asset.file_name));
        std::fs::copy(&src, &part).map_err(|e| UpdateError::Copy(src.clone(), e))?;
        if let Err(e) = hash_ok(&part, &asset.sha256) {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
        std::fs::rename(&part, &dest).map_err(|e| UpdateError::Copy(dest.clone(), e))?;
        Ok(dest)
    }

    /// A package that was downloaded earlier and waits (also after the service was restarted).
    pub fn pending(&self) -> Option<(Version, PathBuf)> {
        self.layout.pending_package(&self.package_id, &self.current)
    }

    /// Hand over to `Update.exe`: it waits for the process `wait_pid`, replaces `current\` and starts the main program again
    /// with `restart_args`. After this the caller must end its own process quickly.
    pub fn apply(&self, package: &Path, wait_pid: u32, restart_args: &[&str]) -> Result<(), UpdateError> {
        self.layout.start_apply(package, wait_pid, true, restart_args).map_err(UpdateError::Start)
    }
}

/// The file has the SHA-256 that the feed names. A feed with no hash passes (a hand-made feed of a test).
fn hash_ok(path: &Path, wanted: &str) -> Result<(), UpdateError> {
    if wanted.is_empty() {
        return Ok(());
    }
    let got = sha256::hex_of_file(path).map_err(|e| UpdateError::Copy(path.to_path_buf(), e))?;
    if got.eq_ignore_ascii_case(wanted) {
        Ok(())
    } else {
        Err(UpdateError::BadHash { file: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), wanted: wanted.to_string(), got })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pulse-update-engine-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A feed folder with one package `3.1.0`, and an engine for an install at `3.0.0`.
    fn setup(name: &str, content: &[u8], hash: &str) -> (PathBuf, Engine) {
        let base = temp(name);
        let feed_dir = base.join("feed");
        std::fs::create_dir_all(&feed_dir).unwrap();
        std::fs::write(feed_dir.join("DigitalWellbeingPC-3.1.0-win-full.nupkg"), content).unwrap();
        let json = format!(
            r#"{{"Assets":[{{"PackageId":"DigitalWellbeingPC","Version":"3.1.0","Type":"Full","FileName":"DigitalWellbeingPC-3.1.0-win-full.nupkg","SHA1":"","SHA256":"{hash}","Size":{}}}]}}"#,
            content.len()
        );
        std::fs::write(feed_dir.join("releases.win.json"), json).unwrap();
        let engine = Engine {
            layout: Layout::from_root(&base.join("DigitalWellbeingPC")),
            feed_dir,
            package_id: "DigitalWellbeingPC".into(),
            channel: "win".into(),
            current: Version::parse("3.0.0").unwrap(),
        };
        (base, engine)
    }

    #[test]
    fn a_newer_package_in_the_feed_is_found_and_downloaded_whole() {
        let content = b"package bytes";
        let (base, e) = setup("good", content, &sha256::hex_of(content));
        let asset = e.check().unwrap().expect("3.1.0 is newer than 3.0.0");
        assert_eq!(asset.version.to_string(), "3.1.0");
        assert_eq!(e.pending(), None, "nothing is downloaded yet");
        let path = e.download(&asset).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), content);
        assert_eq!(e.pending().unwrap().1, path, "after the download the package is pending");
        assert!(!e.layout.packages_dir.join("DigitalWellbeingPC-3.1.0-win-full.nupkg.part").exists());
        // A second download of the same package copies nothing and still answers.
        assert_eq!(e.download(&asset).unwrap(), path);
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_package_with_the_wrong_hash_is_refused_and_leaves_no_file() {
        let (base, e) = setup("badhash", b"package bytes", &sha256::hex_of(b"other bytes"));
        let asset = e.check().unwrap().unwrap();
        match e.download(&asset) {
            Err(UpdateError::BadHash { .. }) => {}
            other => panic!("the wrong hash must be refused, got {other:?}"),
        }
        assert_eq!(std::fs::read_dir(&e.layout.packages_dir).unwrap().count(), 0, "no package and no .part file is left");
        assert_eq!(e.pending(), None);
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn no_newer_package_is_no_update() {
        let (base, mut e) = setup("none", b"x", "");
        e.current = Version::parse("3.1.0").unwrap();
        assert!(e.check().unwrap().is_none());
        e.current = Version::parse("9.0.0").unwrap();
        assert!(e.check().unwrap().is_none(), "never a downgrade");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_missing_feed_is_an_error_not_a_crash() {
        let (base, mut e) = setup("nofeed", b"x", "");
        e.feed_dir = base.join("nowhere");
        assert!(matches!(e.check(), Err(UpdateError::Feed(FeedError::Read(..)))));
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_missing_package_file_is_an_error() {
        let (base, e) = setup("nopkg", b"x", "");
        let asset = e.check().unwrap().unwrap();
        std::fs::remove_file(e.feed_dir.join(&asset.file_name)).unwrap();
        assert!(matches!(e.download(&asset), Err(UpdateError::Copy(..))));
        std::fs::remove_dir_all(&base).ok();
    }
}
