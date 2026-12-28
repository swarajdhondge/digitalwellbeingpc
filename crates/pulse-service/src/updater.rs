//! The updater behind the door: `update.status`, `update.check`, `update.install` and the event `update.changed`.
//!
//! Which program holds the updater: the service. It already holds the update mode (a setting), the alert book (the notice
//! "update ready"), the door events (so no face polls) and the one timer. It must also be the program that ends when an
//! update is installed, because `Update.exe` waits for the process that asked, replaces `current\` and starts the service
//! again. The helper and the shell hold no updater; the tray item "Check for Updates" is `sys.tray_action` (`check_updates`).
//! The service opens no port. A check reads the feed of the latest release page of the public repository over HTTPS (`updater_feed`) and
//! downloads a package only with its Ed25519 signature checked against the key built into the build; a development build may read a feed
//! folder (no signature) or a test address instead. Linux has no installer inside: it only tells that a newer version exists.
//!
//! The work of a check or a download runs on a thread of its own, so the brain never waits for a file. The thread tells the
//! brain by the waker (`Msg::UpdateChanged`); the brain then reads the view and sends `update.changed`.

use crate::errors::DoorError;
use crate::log::Logger;
use crate::updater_feed::{self, DownloadError, Remote};
use pulse_types::update::UpdateState;
use pulse_update::engine::Engine;
use pulse_update::feed::Asset;
use pulse_update::install::Layout;
use pulse_update::version::Version;
use pulse_update::{CHANNEL, PACKAGE_ID, SYSTEM_CHANNEL};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// What `update.status` shows, before the brain turns the time into a stamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateView {
    pub state: UpdateState,
    pub current_version: String,
    pub available_version: Option<String>,
    /// UTC milliseconds of the end of the last check.
    pub last_checked_ms: Option<i64>,
    pub reason: Option<String>,
    pub message: Option<String>,
}

/// The way for the thread of a check to wake the brain.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// The updater, as the brain sees it. A test puts a stub in its place (as for `Importer`).
pub trait Updater: Send {
    fn view(&self) -> UpdateView;
    /// The brain gives the log and the waker once, at the start.
    fn set_runtime(&mut self, _log: Arc<Logger>, _wake: Waker) {}
    /// Begin a check. With `download`, a newer package is copied too (the modes that download). Nothing happens while another
    /// check or download runs. `Err` when this build cannot update (`not_available`).
    fn start_check(&mut self, download: bool) -> Result<(), DoorError>;
    /// A person asked to install. Starts the download when it is not done. `Err(bad_params no_update)` when nothing is found.
    fn request_install(&mut self) -> Result<(), DoorError>;
    /// True once after an install was asked and the package is ready to hand over.
    fn install_ready(&mut self) -> bool;
    /// Hand over to the updater program, which waits for process `wait_pid`, and make the view `installing`.
    fn hand_over(&mut self, wait_pid: u32, restart_args: &[&str]) -> Result<(), String>;
    /// The version of a package that waits in the packages folder from an earlier run (also after a restart).
    fn pending_version(&self) -> Option<String>;
}

/// A build that cannot update: a development build or a release with no feed. `update.status` says why.
pub struct NoUpdater {
    pub current_version: String,
    pub reason: &'static str,
}

impl NoUpdater {
    pub fn dev_build() -> NoUpdater {
        NoUpdater { current_version: pulse_update::version::app_version(), reason: "dev_build" }
    }
}

impl Updater for NoUpdater {
    fn view(&self) -> UpdateView {
        UpdateView {
            state: UpdateState::Unavailable,
            current_version: self.current_version.clone(),
            available_version: None,
            last_checked_ms: None,
            reason: Some(self.reason.to_string()),
            message: None,
        }
    }
    fn start_check(&mut self, _download: bool) -> Result<(), DoorError> {
        Err(not_available(self.reason))
    }
    fn request_install(&mut self) -> Result<(), DoorError> {
        Err(not_available(self.reason))
    }
    fn install_ready(&mut self) -> bool {
        false
    }
    fn hand_over(&mut self, _wait_pid: u32, _restart_args: &[&str]) -> Result<(), String> {
        Err("this build cannot update".to_string())
    }
    fn pending_version(&self) -> Option<String> {
        None
    }
}

fn not_available(reason: &str) -> DoorError {
    let mut e = DoorError::new(pulse_types::error::ErrorCode::NotAvailable);
    e.data = Some(pulse_types::error::ErrorData { reason: Some(reason.to_string()), ..Default::default() });
    e
}

fn no_update() -> DoorError {
    DoorError::bad_params("no_update")
}

/// The verifier of a build that installs nothing (Linux): no signature is good.
struct NoKey;

impl pulse_update::sysupdate::Verifier for NoKey {
    fn verify(&self, _message: &[u8], _signature: &[u8]) -> bool {
        false
    }
}

/// Where a check looks and where a package comes from: the release feed (`remote`), or the feed folder of a development build.
#[derive(Clone)]
struct Source {
    engine: Engine,
    remote: Option<Remote>,
    notice_only: bool,
    /// The full install (system mode): the package is a tar file for the update step of the service, not a Velopack package.
    system: bool,
}

/// Why a check or a download ended in a failure: what goes into the log, and which sentence the person reads.
struct Failure {
    log: String,
    person: &'static str,
}

impl Source {
    fn check(&self) -> Result<Option<Asset>, Failure> {
        let found = match &self.remote {
            Some(r) => updater_feed::check(r.fetch.as_ref(), &self.engine.channel, &self.engine.package_id, &self.engine.current),
            None => self.engine.check().map_err(|e| e.to_string()),
        };
        found.map_err(|log| Failure { log, person: "Pulse could not read the update feed." })
    }

    fn download(&self, asset: &Asset) -> Result<PathBuf, Failure> {
        match &self.remote {
            Some(r) => updater_feed::download(r, &self.engine.layout.packages_dir, asset).map_err(|e| Failure {
                person: match e {
                    DownloadError::Refused(_) => "Pulse did not use the update, because it did not pass the check.",
                    _ => "Pulse could not download the update.",
                },
                log: e.to_string(),
            }),
            None => self.engine.download(asset).map_err(|e| Failure { log: e.to_string(), person: "Pulse could not download the update." }),
        }
    }

    /// A package that waits in the packages folder from an earlier run. With the release feed it counts only when its signature is good.
    fn pending(&self) -> Option<(Version, PathBuf)> {
        if self.notice_only {
            return None;
        }
        let (v, path) = if self.system {
            self.engine.layout.pending_system_package(&self.engine.package_id, &self.engine.current)?
        } else {
            self.engine.pending()?
        };
        match &self.remote {
            Some(r) => updater_feed::verify_file(r.verifier.as_ref(), &path, &v.to_string()).ok().map(|()| (v, path)),
            None => Some((v, path)),
        }
    }
}

struct Shared {
    view: UpdateView,
    asset: Option<Asset>,
    package: Option<PathBuf>,
    want_install: bool,
    install_ready: bool,
    busy: bool,
}

/// The updater of an installed package: with the release feed (signed packages), or with a feed folder (a development build).
pub struct PackageUpdater {
    engine: Engine,
    remote: Option<Remote>,
    /// Linux: the check tells that a newer version exists; nothing is downloaded or installed.
    notice_only: bool,
    system: bool,
    shared: Arc<Mutex<Shared>>,
    log: Option<Arc<Logger>>,
    wake: Option<Waker>,
}

fn lock(m: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    // A thread that panicked while it held the lock must not stop the updater: the state is plain data.
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

impl PackageUpdater {
    /// The updater for the program `exe`. `feed_dir` is the test feed folder of a development build, `test_url` its test address (no
    /// signature is needed for the folder; the address is checked like the release). With neither, the feed is the latest release page,
    /// and a build with no public key built in cannot update (`no_source`). A program that is not in `current\` of a Velopack install
    /// gives `dev_build`, and nothing fails (2.x row 231).
    pub fn for_program(exe: &Path, feed_dir: Option<PathBuf>, test_url: Option<String>) -> Box<dyn Updater> {
        let current_text = pulse_update::version::app_version();
        // The Store build has no updater of its own: the Store updates it. Decided when the program is built, so the
        // Velopack updater is never started, wherever the program sits.
        if cfg!(feature = "store") {
            return Box::new(NoUpdater { current_version: current_text, reason: "store" });
        }
        let Some(layout) = Layout::detect(exe) else {
            // A packaged program that is not the Store build (the same answer as the Store build gives).
            #[cfg(windows)]
            if pulse_sys_windows::win::package::is_packaged() {
                return Box::new(NoUpdater { current_version: current_text, reason: "store" });
            }
            return Box::new(NoUpdater { current_version: current_text, reason: "dev_build" });
        };
        let Some(current) = Version::parse(&current_text) else {
            return Box::new(NoUpdater { current_version: current_text, reason: "init_failed" });
        };
        let engine = |feed_dir: PathBuf| Engine { layout: layout.clone(), feed_dir, package_id: PACKAGE_ID.to_string(), channel: CHANNEL.to_string(), current: current.clone() };
        if let Some(dir) = feed_dir {
            return Box::new(PackageUpdater::new(engine(dir)));
        }
        let (base, allow_http) = match test_url {
            Some(url) => (url, true),
            None => (updater_feed::RELEASE_FEED_BASE.to_string(), false),
        };
        match pulse_update::sign::built_in_key() {
            Some(Ok(v)) => {
                let remote = Remote { fetch: Arc::new(updater_feed::HttpFetch::new(&base, allow_http)), verifier: Arc::new(v) };
                Box::new(PackageUpdater::new_with(engine(PathBuf::new()), Some(remote), false))
            }
            Some(Err(_)) => Box::new(NoUpdater { current_version: current_text, reason: "init_failed" }),
            None => Box::new(NoUpdater { current_version: current_text, reason: "no_source" }),
        }
    }

    /// The updater of the full install (system mode, the service of the PC): the same release page and the same signature check as the
    /// light version, with the feed of the channel `SYSTEM_CHANNEL`. The package is a tar file that `--apply-update` takes (with its rollback);
    /// the files wait in `<data>/update/packages`, a folder of the data folder that is closed to normal users. A program that is not an
    /// installed full version (no `sq.version` beside it) gives `dev_build`.
    pub fn for_system(exe: &Path, data_dir: &Path, test_url: Option<String>) -> Box<dyn Updater> {
        let current_text = pulse_update::version::app_version();
        if cfg!(feature = "store") {
            return Box::new(NoUpdater { current_version: current_text, reason: "store" });
        }
        if exe.parent().and_then(pulse_update::version::installed_version).is_none() {
            return Box::new(NoUpdater { current_version: current_text, reason: "dev_build" });
        }
        let Some(current) = Version::parse(&current_text) else {
            return Box::new(NoUpdater { current_version: current_text, reason: "init_failed" });
        };
        let engine = Engine { layout: Layout::from_root(&data_dir.join("update")), feed_dir: PathBuf::new(), package_id: PACKAGE_ID.to_string(), channel: SYSTEM_CHANNEL.to_string(), current };
        let (base, allow_http) = match test_url {
            Some(url) => (url, true),
            None => (updater_feed::RELEASE_FEED_BASE.to_string(), false),
        };
        match pulse_update::sign::built_in_key() {
            Some(Ok(v)) => {
                let remote = Remote { fetch: Arc::new(updater_feed::HttpFetch::new(&base, allow_http)), verifier: Arc::new(v) };
                Box::new(PackageUpdater::build(engine, Some(remote), false, true))
            }
            Some(Err(_)) => Box::new(NoUpdater { current_version: current_text, reason: "init_failed" }),
            None => Box::new(NoUpdater { current_version: current_text, reason: "no_source" }),
        }
    }

    /// Linux (and any system with no installer of ours): looks in the release feed and tells that a newer version exists. The packages
    /// are files on the release page that the person fetches; nothing is downloaded here, so no key is needed.
    pub fn notice_only(test_url: Option<String>) -> Box<dyn Updater> {
        let current_text = pulse_update::version::app_version();
        let Some(current) = Version::parse(&current_text) else {
            return Box::new(NoUpdater { current_version: current_text, reason: "init_failed" });
        };
        let (base, allow_http) = match test_url {
            Some(url) => (url, true),
            None => (updater_feed::RELEASE_FEED_BASE.to_string(), false),
        };
        let engine = Engine { layout: Layout::from_root(Path::new("/nonexistent-pulse-notice")), feed_dir: PathBuf::new(), package_id: PACKAGE_ID.to_string(), channel: CHANNEL.to_string(), current };
        let remote = Remote { fetch: Arc::new(updater_feed::HttpFetch::new(&base, allow_http)), verifier: Arc::new(NoKey) };
        Box::new(PackageUpdater::new_with(engine, Some(remote), true))
    }

    pub fn new(engine: Engine) -> PackageUpdater {
        PackageUpdater::new_with(engine, None, false)
    }

    pub fn new_with(engine: Engine, remote: Option<Remote>, notice_only: bool) -> PackageUpdater {
        PackageUpdater::build(engine, remote, notice_only, false)
    }

    pub fn build(engine: Engine, remote: Option<Remote>, notice_only: bool, system: bool) -> PackageUpdater {
        let mut view = UpdateView {
            state: UpdateState::Idle,
            current_version: engine.current.to_string(),
            available_version: None,
            last_checked_ms: None,
            reason: None,
            message: None,
        };
        let source = Source { engine: engine.clone(), remote: remote.clone(), notice_only, system };
        // A package from an earlier run that waits in `packages\` is ready at once (with the release feed: only if its signature is good).
        let package = source.pending().map(|(v, path)| {
            view.state = UpdateState::Ready;
            view.available_version = Some(v.to_string());
            path
        });
        PackageUpdater {
            engine,
            remote,
            notice_only,
            system,
            shared: Arc::new(Mutex::new(Shared { view, asset: None, package, want_install: false, install_ready: false, busy: false })),
            log: None,
            wake: None,
        }
    }

    fn source(&self) -> Source {
        Source { engine: self.engine.clone(), remote: self.remote.clone(), notice_only: self.notice_only, system: self.system }
    }

    fn spawn(&self, name: &str, work: impl FnOnce(Source, Arc<Mutex<Shared>>, Option<Arc<Logger>>, Option<Waker>) + Send + 'static) {
        let (source, shared, log, wake) = (self.source(), self.shared.clone(), self.log.clone(), self.wake.clone());
        if let Err(e) = std::thread::Builder::new().name(name.to_string()).spawn(move || work(source, shared, log, wake)) {
            if let Some(l) = &self.log {
                l.error("cannot start the thread of the updater", Some(&e));
            }
            let mut s = lock(&self.shared);
            s.busy = false;
            fail(&mut s, "Pulse could not start the update work.");
        }
    }
}

/// System mode: start `pulse-service --apply-update <package> <package>.sig <version>` as a program of its own that outlives this service (the
/// step stops the service, replaces the files with a way back, starts the service again, and puts the old files back if the new one is silent).
/// What it says goes to `apply.log` in `log_dir`.
fn start_system_step(package: &Path, version: &str, log_dir: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find this program: {e}"))?;
    std::fs::create_dir_all(log_dir).map_err(|e| format!("cannot make {}: {e}", log_dir.display()))?;
    let log = std::fs::File::create(log_dir.join("apply.log")).map_err(|e| format!("cannot write apply.log: {e}"))?;
    let log2 = log.try_clone().map_err(|e| format!("cannot write apply.log: {e}"))?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--apply-update").arg(package).arg(updater_feed::sig_path(package)).arg(version);
    cmd.stdin(std::process::Stdio::null()).stdout(log).stderr(log2);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn().map(|_| ()).map_err(|e| format!("cannot start the update step: {e}"))
}

fn fail(s: &mut Shared, why: &str) {
    s.view.state = UpdateState::Failed;
    s.view.message = Some(why.to_string());
    s.view.last_checked_ms = Some(now_ms());
}

fn notify(wake: &Option<Waker>) {
    if let Some(w) = wake {
        w();
    }
}

/// The work of a check, with the download when asked. It is a plain function so that a test can run it with no thread.
fn run_check(source: &Source, download: bool, shared: &Mutex<Shared>, log: &Option<Arc<Logger>>, wake: &Option<Waker>) {
    let found = source.check();
    let asset = match found {
        Err(e) => {
            if let Some(l) = log {
                l.error(&format!("the update check failed: {}", e.log), None);
            }
            {
                let mut s = lock(shared);
                fail(&mut s, e.person);
                s.busy = false;
            }
            notify(wake);
            return;
        }
        Ok(None) => {
            {
                let mut s = lock(shared);
                s.view.state = UpdateState::Idle;
                s.view.available_version = None;
                s.view.message = None;
                s.view.last_checked_ms = Some(now_ms());
                s.asset = None;
                s.package = None;
                s.want_install = false;
                s.busy = false;
            }
            notify(wake);
            return;
        }
        Ok(Some(a)) => a,
    };
    {
        let mut s = lock(shared);
        s.view.available_version = Some(asset.version.to_string());
        s.view.message = None;
        s.view.last_checked_ms = Some(now_ms());
        s.asset = Some(asset.clone());
        if download || s.want_install {
            s.view.state = UpdateState::Downloading;
        } else {
            s.view.state = UpdateState::Available;
            s.busy = false;
        }
    }
    notify(wake);
    if download || lock(shared).want_install {
        run_download(source, &asset, shared, log, wake);
    }
}

/// Copy the package of `asset` and check it. The state ends `ready`, or `failed`.
fn run_download(source: &Source, asset: &Asset, shared: &Mutex<Shared>, log: &Option<Arc<Logger>>, wake: &Option<Waker>) {
    let result = source.download(asset);
    {
        let mut s = lock(shared);
        match result {
            Ok(path) => {
                s.view.state = UpdateState::Ready;
                s.view.message = None;
                s.package = Some(path);
                if s.want_install {
                    s.install_ready = true;
                }
            }
            Err(e) => {
                if let Some(l) = log {
                    l.error(&format!("the update download failed: {}", e.log), None);
                }
                s.want_install = false;
                fail(&mut s, e.person);
            }
        }
        s.busy = false;
    }
    notify(wake);
}

impl Updater for PackageUpdater {
    fn view(&self) -> UpdateView {
        lock(&self.shared).view.clone()
    }

    fn set_runtime(&mut self, log: Arc<Logger>, wake: Waker) {
        self.log = Some(log);
        self.wake = Some(wake);
    }

    fn start_check(&mut self, download: bool) -> Result<(), DoorError> {
        {
            let mut s = lock(&self.shared);
            if s.busy || s.view.state == UpdateState::Installing {
                return Ok(());
            }
            s.busy = true;
            s.view.state = UpdateState::Checking;
            s.view.message = None;
        }
        let download = download && !self.notice_only;
        self.spawn("pulse-update-check", move |source, shared, log, wake| run_check(&source, download, &shared, &log, &wake));
        Ok(())
    }

    fn request_install(&mut self) -> Result<(), DoorError> {
        let mut s = lock(&self.shared);
        match s.view.state {
            UpdateState::Ready => {
                s.want_install = true;
                s.install_ready = true;
                Ok(())
            }
            UpdateState::Downloading | UpdateState::Checking => {
                s.want_install = true;
                Ok(())
            }
            UpdateState::Available if self.notice_only => Err(no_update()),
            UpdateState::Available => {
                let Some(asset) = s.asset.clone() else { return Err(no_update()) };
                s.want_install = true;
                s.busy = true;
                s.view.state = UpdateState::Downloading;
                drop(s);
                self.spawn("pulse-update-download", move |source, shared, log, wake| {
                    notify(&wake);
                    run_download(&source, &asset, &shared, &log, &wake)
                });
                Ok(())
            }
            _ => Err(no_update()),
        }
    }

    fn install_ready(&mut self) -> bool {
        let mut s = lock(&self.shared);
        std::mem::take(&mut s.install_ready)
    }

    fn hand_over(&mut self, wait_pid: u32, restart_args: &[&str]) -> Result<(), String> {
        let package = {
            let s = lock(&self.shared);
            s.package.clone().or_else(|| self.source().pending().map(|(_, p)| p))
        };
        let Some(package) = package else { return Err("no package is ready".to_string()) };
        let applied = if self.system {
            // The version of the package file is the one that the signature covers.
            let version = self.source().pending().map(|(v, _)| v.to_string()).or_else(|| lock(&self.shared).view.available_version.clone()).unwrap_or_default();
            start_system_step(&package, &version, &self.engine.layout.root)
        } else {
            self.engine.apply(&package, wait_pid, restart_args).map_err(|e| e.to_string())
        };
        match applied {
            Ok(()) => {
                let mut s = lock(&self.shared);
                s.view.state = UpdateState::Installing;
                Ok(())
            }
            Err(e) => {
                let mut s = lock(&self.shared);
                s.want_install = false;
                fail(&mut s, "Pulse could not start the updater.");
                Err(e)
            }
        }
    }

    fn pending_version(&self) -> Option<String> {
        self.source().pending().map(|(v, _)| v.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pulse_update::sha256;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pulse-service-updater-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// An engine for an install at `3.0.0` and a feed that holds `3.1.0` (or nothing).
    fn engine(name: &str, newer: bool) -> (PathBuf, Engine) {
        let base = temp(name);
        let feed_dir = base.join("feed");
        std::fs::create_dir_all(&feed_dir).unwrap();
        let body = b"a package";
        let json = if newer {
            std::fs::write(feed_dir.join("DigitalWellbeingPC-3.1.0-win-full.nupkg"), body).unwrap();
            format!(
                r#"{{"Assets":[{{"PackageId":"DigitalWellbeingPC","Version":"3.1.0","Type":"Full","FileName":"DigitalWellbeingPC-3.1.0-win-full.nupkg","SHA1":"","SHA256":"{}","Size":9}}]}}"#,
                sha256::hex_of(body)
            )
        } else {
            r#"{"Assets":[]}"#.to_string()
        };
        std::fs::write(feed_dir.join(pulse_update::feed::feed_file_name(CHANNEL)), json).unwrap();
        let e = Engine {
            layout: Layout::from_root(&base.join("DigitalWellbeingPC")),
            feed_dir,
            package_id: PACKAGE_ID.into(),
            channel: CHANNEL.into(),
            current: Version::parse("3.0.0").unwrap(),
        };
        (base, e)
    }

    fn state(u: &PackageUpdater) -> UpdateState {
        u.view().state
    }

    /// Wait (at most 10 s) until the thread of the updater has ended its work.
    fn wait_idle(u: &PackageUpdater) {
        for _ in 0..1000 {
            if !lock(&u.shared).busy {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the updater did not finish");
    }

    /// Row 231: a program that is not in an installed package does not fail; the updater says why it cannot update.
    #[cfg(not(feature = "store"))]
    #[test]
    fn a_development_build_is_unavailable_and_does_not_fail() {
        let u = PackageUpdater::for_program(Path::new("/repo/target/debug/pulse-service"), None, None);
        let v = u.view();
        assert_eq!(v.state, UpdateState::Unavailable);
        assert_eq!(v.reason.as_deref(), Some("dev_build"));
        let mut u = u;
        let e = u.start_check(true).unwrap_err();
        assert_eq!(e.code, pulse_types::error::ErrorCode::NotAvailable);
        assert!(u.request_install().is_err());
    }

    /// The Store build (`--features store`): even from a Velopack folder with a feed, the Store updates the program and no updater runs.
    #[cfg(feature = "store")]
    #[test]
    fn the_store_build_never_updates_itself_and_says_store() {
        let (base, _e) = engine("download", true);
        let exe = base.join("DigitalWellbeingPC").join("current").join("pulse-service.exe");
        let mut u = PackageUpdater::for_program(&exe, Some(base.join("feed")), None);
        let v = u.view();
        assert_eq!((v.state, v.reason.as_deref()), (UpdateState::Unavailable, Some("store")));
        assert_eq!(u.start_check(true).unwrap_err().code, pulse_types::error::ErrorCode::NotAvailable);
        assert!(u.request_install().is_err());
        std::fs::remove_dir_all(&base).ok();
    }

    /// A build with no public key built in (every test build) has no way to check a release package: it says `no_source`.
    #[cfg(not(feature = "store"))]
    #[test]
    fn an_install_with_no_key_says_no_source() {
        if pulse_update::sign::built_in_key().is_some() {
            return; // a test run that was built with a key: the answer is another one
        }
        let root = temp("nosource");
        std::fs::create_dir_all(root.join("current")).unwrap();
        std::fs::write(root.join("Update.exe"), b"x").unwrap();
        std::fs::write(root.join("current").join("sq.version"), "<version>3.0.0</version>").unwrap();
        // `app_version` reads the running program's folder, which is not this one: so the version here is the fallback `3.0.0`,
        // which is good enough for the reason.
        let u = PackageUpdater::for_program(&root.join("current").join("pulse-service.exe"), None, None);
        assert_eq!(u.view().reason.as_deref(), Some("no_source"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_check_that_finds_a_package_downloads_it_in_the_modes_that_download() {
        let (base, e) = engine("download", true);
        let mut u = PackageUpdater::new(e);
        assert_eq!(state(&u), UpdateState::Idle);
        u.start_check(true).unwrap();
        wait_idle(&u);
        let v = u.view();
        assert_eq!((v.state, v.available_version.as_deref()), (UpdateState::Ready, Some("3.1.0")));
        assert!(v.last_checked_ms.is_some());
        assert_eq!(u.pending_version().as_deref(), Some("3.1.0"));
        assert!(!u.install_ready(), "nothing was asked yet");
        std::fs::remove_dir_all(&base).ok();
    }

    /// The mode "only when I check": the package is found and not copied until the person asks to install.
    #[test]
    fn a_check_without_download_waits_for_the_person() {
        let (base, e) = engine("nodownload", true);
        let mut u = PackageUpdater::new(e);
        u.start_check(false).unwrap();
        wait_idle(&u);
        assert_eq!(state(&u), UpdateState::Available);
        assert_eq!(u.pending_version(), None, "no package is copied");
        u.request_install().unwrap();
        wait_idle(&u);
        assert_eq!(state(&u), UpdateState::Ready);
        assert!(u.install_ready(), "the download ended and the install was asked: hand over now");
        assert!(!u.install_ready(), "once");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn install_with_a_ready_package_is_ready_at_once() {
        let (base, e) = engine("ready", true);
        let mut u = PackageUpdater::new(e);
        u.start_check(true).unwrap();
        wait_idle(&u);
        u.request_install().unwrap();
        assert!(u.install_ready());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn nothing_new_is_idle_and_install_is_refused() {
        let (base, e) = engine("nothing", false);
        let mut u = PackageUpdater::new(e);
        u.start_check(true).unwrap();
        wait_idle(&u);
        let v = u.view();
        assert_eq!((v.state, v.available_version), (UpdateState::Idle, None));
        assert!(v.last_checked_ms.is_some(), "a check that found nothing is still a check");
        let err = u.request_install().unwrap_err();
        assert_eq!(err.code, pulse_types::error::ErrorCode::BadParams);
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_broken_feed_is_a_failed_state_with_a_plain_message_and_no_path() {
        let (base, mut e) = engine("broken", true);
        e.feed_dir = base.join("nowhere");
        let mut u = PackageUpdater::new(e);
        u.start_check(true).unwrap();
        wait_idle(&u);
        let v = u.view();
        assert_eq!(v.state, UpdateState::Failed);
        let m = v.message.unwrap();
        assert!(!m.contains("nowhere") && !m.contains('\\') && !m.contains('/'), "{m}");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_package_that_waits_from_an_earlier_run_is_ready_at_start() {
        let (base, e) = engine("pending", true);
        std::fs::create_dir_all(&e.layout.packages_dir).unwrap();
        std::fs::write(e.layout.packages_dir.join("DigitalWellbeingPC-3.1.0-win-full.nupkg"), b"a package").unwrap();
        let u = PackageUpdater::new(e);
        let v = u.view();
        assert_eq!((v.state, v.available_version.as_deref()), (UpdateState::Ready, Some("3.1.0")));
        assert_eq!(u.pending_version().as_deref(), Some("3.1.0"));
        std::fs::remove_dir_all(&base).ok();
    }

    /// Row 229 (the part that belongs here): looking at the update state creates no folder and no file.
    #[test]
    fn reading_the_mode_creates_nothing() {
        let (base, e) = engine("creates-nothing", true);
        let before = std::fs::read_dir(&base).unwrap().count();
        let u = PackageUpdater::new(e);
        let _ = (u.view(), u.pending_version());
        assert!(!u.engine.layout.root.exists(), "no install folder is made by looking");
        assert_eq!(std::fs::read_dir(&base).unwrap().count(), before);
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_second_check_while_one_runs_changes_nothing() {
        let (base, e) = engine("busy", true);
        let mut u = PackageUpdater::new(e);
        lock(&u.shared).busy = true;
        lock(&u.shared).view.state = UpdateState::Checking;
        u.start_check(true).unwrap();
        assert_eq!(state(&u), UpdateState::Checking);
        std::fs::remove_dir_all(&base).ok();
    }

    // ---- the release feed (a stub in place of the network) ----

    use std::collections::HashMap;

    /// The release page as a map of file name to bytes; a name that is not there is a network fault.
    struct Page(HashMap<String, Vec<u8>>);

    impl updater_feed::Fetch for Page {
        fn get(&self, name: &str, _max: usize) -> Result<Vec<u8>, String> {
            self.0.get(name).cloned().ok_or_else(|| "network fault: connection failed".to_string())
        }
    }

    fn verifier_of(seed: &[u8; 32]) -> Arc<dyn pulse_update::sysupdate::Verifier + Send + Sync> {
        Arc::new(pulse_update::sign::Ed25519Verifier::from_public_bytes(&pulse_update::sign::public_key(seed)).unwrap())
    }

    const KEY_A: [u8; 32] = [7; 32];
    const KEY_B: [u8; 32] = [9; 32];
    const PACKAGE: &str = "DigitalWellbeingPC-3.0.1-win-full.nupkg";

    /// A release page that offers `version` of the package, signed by `signer`.
    fn page(version: &str, signer: &[u8; 32], body: &[u8]) -> Page {
        let file = format!("DigitalWellbeingPC-{version}-win-full.nupkg");
        let json = format!(
            r#"{{"Assets":[{{"PackageId":"DigitalWellbeingPC","Version":"{version}","Type":"Full","FileName":"{file}","SHA1":"","SHA256":"{}","Size":{}}}]}}"#,
            sha256::hex_of(body),
            body.len()
        );
        let mut m = HashMap::new();
        m.insert(pulse_update::feed::feed_file_name(CHANNEL), json.into_bytes());
        m.insert(format!("{file}.sig"), pulse_update::sign::sign(signer, version, body).to_vec());
        m.insert(file, body.to_vec());
        Page(m)
    }

    fn remote_updater(name: &str, page: Page, notice_only: bool) -> (PathBuf, PackageUpdater) {
        let (base, e) = engine(name, false);
        let remote = Remote { fetch: Arc::new(page), verifier: verifier_of(&KEY_A) };
        (base, PackageUpdater::new_with(e, Some(remote), notice_only))
    }

    #[test]
    fn the_release_feed_finds_a_newer_signed_version_and_keeps_it_with_its_signature() {
        let (base, mut u) = remote_updater("remote-new", page("3.0.1", &KEY_A, b"a release package"), false);
        u.start_check(true).unwrap();
        wait_idle(&u);
        let v = u.view();
        assert_eq!((v.state, v.available_version.as_deref()), (UpdateState::Ready, Some("3.0.1")));
        assert_eq!(u.pending_version().as_deref(), Some("3.0.1"));
        let dir = base.join("DigitalWellbeingPC").join("packages");
        assert!(dir.join(PACKAGE).is_file() && dir.join(format!("{PACKAGE}.sig")).is_file());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn the_release_feed_with_the_same_version_finds_nothing() {
        let (base, mut u) = remote_updater("remote-same", page("3.0.0", &KEY_A, b"x"), false);
        u.start_check(true).unwrap();
        wait_idle(&u);
        let v = u.view();
        assert_eq!((v.state, v.available_version), (UpdateState::Idle, None));
        assert!(v.last_checked_ms.is_some());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_package_with_a_bad_signature_is_refused_and_nothing_is_kept() {
        for (name, signer, tampered) in [("remote-otherkey", KEY_B, false), ("remote-tampered", KEY_A, true)] {
            let mut p = page("3.0.1", &signer, b"a release package");
            if tampered {
                // Same feed hash is changed to match, so only the signature can catch it.
                let bad = b"a changed package".to_vec();
                let feed = String::from_utf8(p.0[&pulse_update::feed::feed_file_name(CHANNEL)].clone()).unwrap().replace(&sha256::hex_of(b"a release package"), &sha256::hex_of(&bad));
                p.0.insert(pulse_update::feed::feed_file_name(CHANNEL), feed.into_bytes());
                p.0.insert(PACKAGE.to_string(), bad);
            }
            let (base, mut u) = remote_updater(name, p, false);
            u.start_check(true).unwrap();
            wait_idle(&u);
            let v = u.view();
            assert_eq!(v.state, UpdateState::Failed, "{name}");
            let m = v.message.unwrap();
            assert!(m.contains("did not pass the check") && !m.contains('/') && !m.contains('\\'), "{m}");
            assert_eq!(u.pending_version(), None, "{name}");
            assert!(!base.join("DigitalWellbeingPC").join("packages").join(PACKAGE).exists(), "{name}: the refused package is not kept");
            assert!(u.request_install().is_err(), "{name}: nothing to install");
            std::fs::remove_dir_all(&base).ok();
        }
    }

    #[test]
    fn a_package_that_is_not_the_one_of_the_feed_is_refused() {
        let mut p = page("3.0.1", &KEY_A, b"a release package");
        p.0.insert(PACKAGE.to_string(), b"another package".to_vec());
        let (base, mut u) = remote_updater("remote-hash", p, false);
        u.start_check(true).unwrap();
        wait_idle(&u);
        assert_eq!(u.view().state, UpdateState::Failed);
        assert_eq!(u.pending_version(), None);
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_missing_signature_file_is_a_failure_not_an_install() {
        let mut p = page("3.0.1", &KEY_A, b"a release package");
        p.0.remove(&format!("{PACKAGE}.sig"));
        let (base, mut u) = remote_updater("remote-nosig", p, false);
        u.start_check(true).unwrap();
        wait_idle(&u);
        assert_eq!(u.view().state, UpdateState::Failed);
        assert_eq!(u.pending_version(), None);
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn network_down_is_a_failed_state_with_a_plain_message_and_no_crash() {
        let (base, mut u) = remote_updater("remote-down", Page(HashMap::new()), false);
        u.start_check(true).unwrap();
        wait_idle(&u);
        let v = u.view();
        assert_eq!(v.state, UpdateState::Failed);
        assert_eq!(v.message.as_deref(), Some("Pulse could not read the update feed."));
        assert!(v.last_checked_ms.is_some());
        // The next check still runs (the thread did not die holding a lock).
        u.start_check(true).unwrap();
        wait_idle(&u);
        assert_eq!(u.view().state, UpdateState::Failed);
        std::fs::remove_dir_all(&base).ok();
    }

    /// A release page that answers 404 for every file (no feed for the channel yet).
    struct NoFeed;

    impl updater_feed::Fetch for NoFeed {
        fn get(&self, _name: &str, _max: usize) -> Result<Vec<u8>, String> {
            Err(updater_feed::NOT_FOUND.to_string())
        }
    }

    #[test]
    fn a_release_page_without_a_feed_for_the_channel_is_up_to_date_not_a_failure() {
        let (base, e) = engine("remote-404", false);
        let remote = Remote { fetch: Arc::new(NoFeed), verifier: verifier_of(&KEY_A) };
        let mut u = PackageUpdater::new_with(e, Some(remote), false);
        u.start_check(true).unwrap();
        wait_idle(&u);
        let v = u.view();
        assert_eq!(v.state, UpdateState::Idle);
        assert_eq!(v.message, None);
        assert!(v.last_checked_ms.is_some());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_package_in_the_folder_without_a_good_signature_is_not_pending() {
        let (base, e) = engine("remote-pending", false);
        std::fs::create_dir_all(&e.layout.packages_dir).unwrap();
        std::fs::write(e.layout.packages_dir.join(PACKAGE), b"planted").unwrap();
        let remote = Remote { fetch: Arc::new(Page(HashMap::new())), verifier: verifier_of(&KEY_A) };
        let u = PackageUpdater::new_with(e.clone(), Some(remote.clone()), false);
        assert_eq!((u.view().state, u.pending_version()), (UpdateState::Idle, None), "no signature file");
        std::fs::write(e.layout.packages_dir.join(format!("{PACKAGE}.sig")), pulse_update::sign::sign(&KEY_B, "3.0.1", b"planted")).unwrap();
        assert_eq!(PackageUpdater::new_with(e.clone(), Some(remote.clone()), false).pending_version(), None, "signature of another key");
        std::fs::write(e.layout.packages_dir.join(format!("{PACKAGE}.sig")), pulse_update::sign::sign(&KEY_A, "3.0.1", b"planted")).unwrap();
        assert_eq!(PackageUpdater::new_with(e, Some(remote), false).pending_version().as_deref(), Some("3.0.1"));
        std::fs::remove_dir_all(&base).ok();
    }

    /// Linux: a newer version is told and nothing is downloaded or installed, even in the mode that downloads.
    #[test]
    fn the_notice_only_updater_tells_about_a_newer_version_and_downloads_nothing() {
        let (base, mut u) = remote_updater("remote-notice", page("3.0.1", &KEY_B, b"a release package"), true);
        u.start_check(true).unwrap();
        wait_idle(&u);
        let v = u.view();
        assert_eq!((v.state, v.available_version.as_deref(), v.reason), (UpdateState::Available, Some("3.0.1"), None));
        assert!(u.request_install().is_err(), "there is nothing to install");
        assert!(!base.join("DigitalWellbeingPC").join("packages").exists(), "nothing was downloaded");
        assert_eq!(u.pending_version(), None);
        std::fs::remove_dir_all(&base).ok();
    }

    // ---- the full install (system mode): the same release page, the tar package of the channel `SYSTEM_CHANNEL` ----

    const SYS_PACKAGE: &str = "DigitalWellbeingPC-3.0.1-syswin-full.tar";

    /// A release page that offers the system package `version`, signed by `signer`.
    fn sys_page(version: &str, signer: &[u8; 32], body: &[u8]) -> Page {
        let file = format!("DigitalWellbeingPC-{version}-syswin-full.tar");
        let json = format!(
            r#"{{"Assets":[{{"PackageId":"DigitalWellbeingPC","Version":"{version}","Type":"Full","FileName":"{file}","SHA1":"","SHA256":"{}","Size":{}}}]}}"#,
            sha256::hex_of(body),
            body.len()
        );
        let mut m = HashMap::new();
        m.insert(pulse_update::feed::feed_file_name(SYSTEM_CHANNEL), json.into_bytes());
        m.insert(format!("{file}.sig"), pulse_update::sign::sign(signer, version, body).to_vec());
        m.insert(file, body.to_vec());
        Page(m)
    }

    fn sys_updater(name: &str, page: Page) -> (PathBuf, PackageUpdater) {
        let (base, mut e) = engine(name, false);
        e.channel = SYSTEM_CHANNEL.into();
        e.layout = Layout::from_root(&base.join("update"));
        let remote = Remote { fetch: Arc::new(page), verifier: verifier_of(&KEY_A) };
        (base, PackageUpdater::build(e, Some(remote), false, true))
    }

    #[test]
    fn system_mode_finds_a_newer_signed_tar_and_keeps_it_with_its_signature() {
        let (base, mut u) = sys_updater("sys-new", sys_page("3.0.1", &KEY_A, b"a system package"));
        u.start_check(true).unwrap();
        wait_idle(&u);
        let v = u.view();
        assert_eq!((v.state, v.available_version.as_deref()), (UpdateState::Ready, Some("3.0.1")));
        assert_eq!(u.pending_version().as_deref(), Some("3.0.1"));
        let dir = base.join("update").join("packages");
        assert!(dir.join(SYS_PACKAGE).is_file() && dir.join(format!("{SYS_PACKAGE}.sig")).is_file());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn system_mode_with_the_same_version_finds_nothing() {
        let (base, mut u) = sys_updater("sys-same", sys_page("3.0.0", &KEY_A, b"x"));
        u.start_check(true).unwrap();
        wait_idle(&u);
        let v = u.view();
        assert_eq!((v.state, v.available_version), (UpdateState::Idle, None));
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn system_mode_refuses_a_bad_signature_and_a_wrong_hash_and_keeps_nothing() {
        let mut wrong_hash = sys_page("3.0.1", &KEY_A, b"a system package");
        wrong_hash.0.insert(SYS_PACKAGE.to_string(), b"another package".to_vec());
        let mut no_sig = sys_page("3.0.1", &KEY_A, b"a system package");
        no_sig.0.remove(&format!("{SYS_PACKAGE}.sig"));
        for (name, page) in [("sys-otherkey", sys_page("3.0.1", &KEY_B, b"a system package")), ("sys-hash", wrong_hash), ("sys-nosig", no_sig)] {
            let (base, mut u) = sys_updater(name, page);
            u.start_check(true).unwrap();
            wait_idle(&u);
            assert_eq!(u.view().state, UpdateState::Failed, "{name}");
            assert_eq!(u.pending_version(), None, "{name}");
            assert!(!base.join("update").join("packages").join(SYS_PACKAGE).exists(), "{name}: the refused package is not kept");
            assert!(u.request_install().is_err(), "{name}: nothing to install");
            std::fs::remove_dir_all(&base).ok();
        }
    }

    #[test]
    fn system_mode_with_the_network_down_fails_plainly_and_keeps_working() {
        let (base, mut u) = sys_updater("sys-down", Page(HashMap::new()));
        u.start_check(true).unwrap();
        wait_idle(&u);
        assert_eq!(u.view().message.as_deref(), Some("Pulse could not read the update feed."));
        u.start_check(true).unwrap();
        wait_idle(&u);
        assert_eq!(u.view().state, UpdateState::Failed);
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn a_tar_in_the_folder_without_a_good_signature_is_not_pending_in_system_mode() {
        let (base, mut e) = engine("sys-pending", false);
        e.layout = Layout::from_root(&base.join("update"));
        std::fs::create_dir_all(&e.layout.packages_dir).unwrap();
        std::fs::write(e.layout.packages_dir.join(SYS_PACKAGE), b"planted").unwrap();
        let remote = Remote { fetch: Arc::new(Page(HashMap::new())), verifier: verifier_of(&KEY_A) };
        assert_eq!(PackageUpdater::build(e.clone(), Some(remote.clone()), false, true).pending_version(), None, "no signature file");
        std::fs::write(e.layout.packages_dir.join(format!("{SYS_PACKAGE}.sig")), pulse_update::sign::sign(&KEY_A, "3.0.1", b"planted")).unwrap();
        assert_eq!(PackageUpdater::build(e.clone(), Some(remote.clone()), false, true).pending_version().as_deref(), Some("3.0.1"));
        assert_eq!(PackageUpdater::build(e, Some(remote), false, false).pending_version(), None, "the light version does not take a tar");
        std::fs::remove_dir_all(&base).ok();
    }
}
