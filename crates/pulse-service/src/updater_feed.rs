//! The release feed of the updater: the latest GitHub release page of the public repository, read over HTTPS (maintainer 2026-12-27:
//! the files go on the release page like 2.x; updates trust only GitHub and are checked with the Ed25519 release key).
//!
//! What the release page holds, as `vpk pack` and `tools/release/sign` leave it: `releases.<channel>.json` (the feed),
//! `DigitalWellbeingPC-<version>-<channel>-full.nupkg` (the package) and `<package>.sig` (64 bytes, the signature of the version text
//! and the package, `pulse_update::sysupdate::signed_message`). A package is used only when its signature is good for the public key
//! built into this program. The HTTPS client is `pulse-http` (the one client of Pulse); a release build speaks HTTPS only.
//!
//! The network is behind the small trait [`Fetch`], so a test puts a stub in its place.

use pulse_update::feed::{self, Asset};
use pulse_update::sysupdate::{signed_message, Verifier};
use pulse_update::version::Version;
use pulse_update::sha256;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The address that GitHub answers with the asset of the latest release (no API, no token): `<base>/<file name>`.
pub const RELEASE_FEED_BASE: &str = "https://github.com/swarajdhondge/digitalwellbeingpc/releases/latest/download";

/// The biggest feed file, signature and package that are read.
const FEED_MAX: usize = 1 << 20;
const SIG_MAX: usize = 256;
const PACKAGE_MAX: usize = 256 << 20;

/// The answer of `HttpFetch` when the release page has no such file (HTTP 404). For the feed file it means "no feed for this channel yet",
/// which is no update and no fault (the latest release of 2026-12 has a Windows feed but no Mac or full-install feed).
pub const NOT_FOUND: &str = "the release page answered with status 404";

/// Gets one file of the release by its name. The error text names the kind of fault and never an address.
pub trait Fetch: Send + Sync {
    fn get(&self, name: &str, max: usize) -> Result<Vec<u8>, String>;
}

/// The release page through `pulse-http`.
pub struct HttpFetch {
    base: String,
    short: pulse_http::Client,
    long: pulse_http::Client,
}

impl HttpFetch {
    /// `allow_http` works only in a development build (`pulse-http` refuses plain HTTP in a release build whatever is asked).
    pub fn new(base: &str, allow_http: bool) -> HttpFetch {
        HttpFetch {
            base: base.trim_end_matches('/').to_string(),
            short: pulse_http::Client::new(Duration::from_secs(30), allow_http),
            long: pulse_http::Client::new(Duration::from_secs(900), allow_http),
        }
    }
}

impl Fetch for HttpFetch {
    fn get(&self, name: &str, max: usize) -> Result<Vec<u8>, String> {
        let client = if max > FEED_MAX { &self.long } else { &self.short };
        let (status, body) = client.download(&format!("{}/{name}", self.base), max).map_err(|e| e.to_string())?;
        if status == 200 {
            Ok(body.body)
        } else if status == 404 {
            Err(NOT_FOUND.to_string())
        } else {
            Err(format!("the release page answered with status {status}"))
        }
    }
}

/// A release feed and the key that its packages must be signed with.
#[derive(Clone)]
pub struct Remote {
    pub fetch: Arc<dyn Fetch>,
    pub verifier: Arc<dyn Verifier + Send + Sync>,
}

/// The newest full package of the feed that is newer than `current`. `Ok(None)` also when the release page has no feed file for the channel (404). `Err` is a feed that cannot be read (network down, other status, bad JSON).
pub fn check(fetch: &dyn Fetch, channel: &str, package_id: &str, current: &Version) -> Result<Option<Asset>, String> {
    let bytes = match fetch.get(&feed::feed_file_name(channel), FEED_MAX) {
        Ok(b) => b,
        Err(e) if e == NOT_FOUND => return Ok(None),
        Err(e) => return Err(e),
    };
    let text = String::from_utf8(bytes).map_err(|_| "the feed is not text".to_string())?;
    let assets = feed::parse_feed(&text).map_err(|e| e.to_string())?;
    Ok(feed::newest_full(&assets, package_id, current).cloned())
}

#[derive(Debug, PartialEq, Eq)]
pub enum DownloadError {
    /// The package or its signature could not be read from the release page (also: no signature is published).
    Network(String),
    /// The package is not the one that the feed names (SHA-256), or its signature is not good for the built-in key. Nothing is kept.
    Refused(String),
    /// The package cannot be written into the packages folder.
    Write(String),
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DownloadError::Network(e) | DownloadError::Refused(e) | DownloadError::Write(e) => f.write_str(e),
        }
    }
}

pub(crate) fn sig_path(package: &Path) -> PathBuf {
    let mut name = package.as_os_str().to_os_string();
    name.push(".sig");
    PathBuf::from(name)
}

/// The signature of `bytes` as the version `version` is good for the key.
pub fn signature_ok(verifier: &dyn Verifier, version: &str, bytes: &[u8], signature: &[u8]) -> bool {
    verifier.verify(&signed_message(version, bytes), signature)
}

/// A package file of the packages folder with the signature file beside it: both read again, the signature checked.
pub fn verify_file(verifier: &dyn Verifier, package: &Path, version: &str) -> Result<(), String> {
    let bytes = std::fs::read(package).map_err(|e| format!("the package cannot be read: {e}"))?;
    let sig = std::fs::read(sig_path(package)).map_err(|e| format!("the signature file cannot be read: {e}"))?;
    if signature_ok(verifier, version, &bytes, &sig) { Ok(()) } else { Err("the signature is not good for the key of this program".to_string()) }
}

/// Download the package of `asset` and its signature, check the SHA-256 of the feed and the signature, and only then keep the package in
/// `packages_dir` (written under `.part` and renamed, the signature file first, so a package in the folder always has its signature).
/// A package that is there already and passes the check is not downloaded again.
pub fn download(remote: &Remote, packages_dir: &Path, asset: &Asset) -> Result<PathBuf, DownloadError> {
    let dest = packages_dir.join(&asset.file_name);
    let version = asset.version.to_string();
    if dest.is_file() && verify_file(remote.verifier.as_ref(), &dest, &version).is_ok() {
        return Ok(dest);
    }
    let bytes = remote.fetch.get(&asset.file_name, PACKAGE_MAX).map_err(DownloadError::Network)?;
    let sig = remote.fetch.get(&format!("{}.sig", asset.file_name), SIG_MAX).map_err(|e| DownloadError::Network(format!("no signature: {e}")))?;
    if !asset.sha256.is_empty() && !sha256::hex_of(&bytes).eq_ignore_ascii_case(&asset.sha256) {
        return Err(DownloadError::Refused(format!("the package {} has the wrong SHA-256", asset.file_name)));
    }
    if !signature_ok(remote.verifier.as_ref(), &version, &bytes, &sig) {
        return Err(DownloadError::Refused(format!("the signature of {} is not good for the key of this program", asset.file_name)));
    }
    std::fs::create_dir_all(packages_dir).map_err(|e| DownloadError::Write(format!("cannot make the packages folder: {e}")))?;
    let part = packages_dir.join(format!("{}.part", asset.file_name));
    let write = |p: &Path, b: &[u8]| std::fs::write(p, b).map_err(|e| DownloadError::Write(format!("cannot write {}: {e}", p.display())));
    write(&sig_path(&dest), &sig)?;
    write(&part, &bytes)?;
    std::fs::rename(&part, &dest).map_err(|e| DownloadError::Write(format!("cannot rename the package: {e}")))?;
    Ok(dest)
}
