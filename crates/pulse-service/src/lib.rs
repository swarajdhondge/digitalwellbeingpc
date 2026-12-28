//! The service: the store, the counting core, the rule engines and the door, as one program of one user.
//!
//! `spec/door.md` is what this crate serves. The caller of a connection is read from the Unix socket or the named pipe,
//! never from a message. One thread (the brain, `brain/mod.rs`) owns the state and the one timer. Each connection has a
//! thread that reads and a thread that writes; a subscriber that does not read is dropped when its queue is full, and
//! never blocks anything else.
//!
//! Two run modes. User mode: one service for one user. System mode: one service for the PC that runs as
//! SYSTEM or root; every user of the PC opens the one door, the service reads who calls from the socket or the pipe, and gives
//! each caller only that user's data. The brain keeps one slot of state for each user (`brain/users.rs`).

/// Linking PCs (stage 6): parked for 3.1. Off unless the cargo feature `linking` is on.
pub const LINKING_ON: bool = cfg!(feature = "linking");
/// The account with our server: parked for 3.1. Off unless the cargo feature `accounts` is on.
pub const ACCOUNTS_ON: bool = cfg!(feature = "accounts");

pub mod brain;
pub mod bridge;
pub mod clock;
pub mod config;
pub mod devkeys;
pub mod diskfull;
pub mod conn;
pub mod errors;
pub mod export_as;
pub mod family;
pub mod family_reset;
pub mod fullupdate;
pub mod health;
pub mod ids;
pub mod importer;
pub mod keylost;
pub mod light_move;
pub mod log;
pub mod msg;
pub mod os;
pub mod path_entry;
pub mod peer;
pub mod testpair;
pub mod tofull;
pub mod startup;
pub mod texts;
pub mod transport;
#[cfg(windows)]
pub mod winsvc;
pub mod updater;
pub mod updater_feed;

use crate::clock::Clock;
use crate::config::Config;
use crate::log::Logger;
use crate::msg::{ConnId, Ctl, Info, Msg, NewConn};
use crate::os::Identity;
use crate::transport::{BindError, Closer};
use pulse_store::StoreError;
use pulse_types::model::RunMode;
use pulse_types::EVENT_BUFFER;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// Why the service did not start.
#[derive(Debug)]
pub enum StartError {
    /// Another service of the same user runs. This one changed nothing and says so.
    AlreadyRunning(String),
    /// A program of another account of this PC holds the door of Pulse.
    OtherAccount,
    /// A mode that this build does not serve.
    Unsupported(String),
    Store(StoreError),
    Os(String),
    Other(String),
    /// The disk has no space left (the first import of the old data stopped for it). The text is the reason.
    DiskFull(String),
}

impl StartError {
    /// The start failed because the disk is full: a store error that says so, or the first import. `data_dir`: SQLite reports a
    /// failed write only as "disk I/O error"; with the volume of the data folder nearly out of space that is a full disk.
    pub fn is_disk_full(&self, data_dir: &Path) -> bool {
        match self {
            StartError::Store(e) => e.is_disk_full_at(data_dir),
            StartError::DiskFull(_) => true,
            _ => false,
        }
    }
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartError::AlreadyRunning(why) => {
                write!(f, "Pulse is already running for this user ({why}). This service did not start and changed nothing.")
            }
            StartError::OtherAccount => write!(f, "{}", transport::OTHER_ACCOUNT_TEXT),
            StartError::Unsupported(why) => write!(f, "{why}"),
            StartError::Store(e) => write!(f, "the data file could not be opened: {e}"),
            StartError::Os(s) | StartError::Other(s) => write!(f, "{s}"),
            StartError::DiskFull(why) => write!(f, "the disk is full: {why}"),
        }
    }
}

impl std::error::Error for StartError {}

/// A connection that a test holds itself, with no socket. It goes through the same brain code as a socket connection
/// (the lines, the checks, the queue of 256), with an identity that the test chooses. It is not reachable over the door.
pub struct LocalConn {
    pub id: ConnId,
    to_brain: Sender<Msg>,
    rx: Receiver<Vec<u8>>,
}

struct NoClose;
impl Closer for NoClose {
    fn close(&self) {}
}

impl LocalConn {
    /// Send one line (the line feed is added).
    pub fn send(&self, line: &str) {
        let mut bytes = line.as_bytes().to_vec();
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
        }
        // A brain that has stopped ends the test anyway; the send then fails and the test sees no answer.
        let _ = self.to_brain.send(Msg::Line { conn: self.id, bytes, held: None });
    }

    /// The next line that the service sent, parsed, or None after the time.
    pub fn recv(&self, wait: Duration) -> Option<serde_json::Value> {
        let bytes = self.rx.recv_timeout(wait).ok()?;
        if bytes.is_empty() {
            return None;
        }
        serde_json::from_slice(&bytes).ok()
    }

    /// The other side closes the connection (a client that goes away, a helper that ends).
    pub fn close(&self) {
        let _ = self.to_brain.send(Msg::Closed { conn: self.id });
    }

    /// Every line that waits now.
    pub fn drain(&self) -> Vec<serde_json::Value> {
        let mut out = Vec::new();
        while let Ok(b) = self.rx.try_recv() {
            if let Ok(v) = serde_json::from_slice(&b) {
                out.push(v);
            }
        }
        out
    }
}

/// Stops a running service from another thread. It asks the brain to save, tell the subscribers and end; `Running::wait` then returns.
#[derive(Clone)]
pub struct StopHandle {
    to_brain: Sender<Msg>,
}

impl StopHandle {
    pub fn stop(&self) {
        let (tx, rx) = channel();
        if self.to_brain.send(Msg::Ctl(Ctl::Stop(tx))).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(30));
        }
    }
}

/// A service that runs.
pub struct Running {
    to_brain: Sender<Msg>,
    brain: Option<JoinHandle<()>>,
    acceptor: Option<JoinHandle<()>>,
    waker: Arc<dyn Fn() + Send + Sync>,
    stop: Arc<AtomicBool>,
    address: String,
    data_dir: PathBuf,
    next_id: Arc<AtomicU64>,
    clock: Arc<dyn Clock>,
}

/// Make the data folder, and on Unix check it (door A): a real folder (no link) that belongs to the user of
/// the service. A wider mode than 0700 is made 0700. Returns true when the mode had to be changed.
///
/// System mode (door A): the folder is mode 0711 (other users may only enter it, to reach the `run` folder with the socket), and
/// the files in it stay private to root (mode 0600, made by the store). Windows: the folder is closed to everyone except SYSTEM
/// and the administrators (`os::lock_data_dir`).
fn make_data_dir(dir: &Path, system: bool) -> Result<bool, StartError> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(if system { 0o711 } else { 0o700 });
    }
    // Windows system mode: a normal user may have made the folder before the first start (any user may make folders in
    // `C:\ProgramData`). Such a folder, or one with a link in it, is moved aside (never deleted: it may hold data) first.
    #[cfg(windows)]
    let made_by_lock = system;
    #[cfg(not(windows))]
    let made_by_lock = false;
    #[cfg(windows)]
    if system {
        let moved = os::move_aside_if_untrusted(dir).map_err(|e| StartError::Os(format!("cannot check the data folder: {e}")))?;
        // The folder is made in one call with its locked descriptor (review finding H2), so no normal user can open it between
        // the make and the lock. After a move aside, a folder that is there again is an attack: stop, never accept it.
        if let Some(parent) = dir.parent() {
            std::fs::create_dir_all(parent).map_err(|e| StartError::Os(format!("cannot make the parent of the data folder: {e}")))?;
        }
        let made = os::create_locked_dir(dir).map_err(|e| StartError::Os(format!("cannot make the data folder: {e}")))?;
        if !made && moved.is_some() {
            return Err(StartError::Os(format!("the data folder {} was made again after it was moved aside; Pulse does not use it", dir.display())));
        }
    }
    if !made_by_lock {
        b.create(dir).map_err(|e| StartError::Os(format!("cannot make the data folder: {e}")))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let m = std::fs::symlink_metadata(dir).map_err(|e| StartError::Os(format!("cannot read the data folder: {e}")))?;
        if !m.file_type().is_dir() {
            return Err(StartError::Os(format!("the data folder {} is a link or not a folder; Pulse does not use it", dir.display())));
        }
        if m.uid().to_string() != os::own_session_id() {
            return Err(StartError::Os(format!("the data folder {} belongs to another user; Pulse does not use it", dir.display())));
        }
        let want = if system { 0o711 } else { 0o700 };
        let wrong = if system { m.permissions().mode() & 0o777 != want } else { m.permissions().mode() & 0o077 != 0 };
        if wrong {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(want))
                .map_err(|e| StartError::Os(format!("cannot set the mode of the data folder: {e}")))?;
            return Ok(true);
        }
    }
    #[cfg(windows)]
    if system {
        os::lock_data_dir(dir).map_err(|e| StartError::Os(format!("cannot close the data folder to other users: {e}")))?;
        // Folders of old updates that the update step made (a running update made its own a short time ago: an hour is kept).
        os::remove_old_update_steps(&dir.join("update-staging"), None, std::time::Duration::from_secs(3600));
    }
    Ok(false)
}

/// Start the service of the user (user mode) or of the PC (system mode): open the door, open the data file, start the brain.
/// A start that fails for any reason but "already running" writes the reason to the log (with the free bytes when the disk is
/// full), so that nobody has to guess why no service runs (the program has no console).
pub fn start(cfg: Config) -> Result<Running, StartError> {
    let (data_dir, clock, zone) = (cfg.data_dir.clone(), cfg.clock.clone(), cfg.zone);
    let result = start_inner(cfg);
    if let Err(e) = &result {
        diskfull::log_start_failure(
            &data_dir,
            e,
            Box::new(move || {
                let utc = clock.utc_ms();
                (utc, zone.make().offset_min(utc))
            }),
        );
    }
    result
}

fn start_inner(cfg: Config) -> Result<Running, StartError> {
    let system = match cfg.run_mode {
        RunMode::User => false,
        RunMode::System => true,
        _ => return Err(StartError::Unsupported("This build does not know this run mode.".to_string())),
    };
    let own: Identity = os::own_identity().map_err(|e| StartError::Os(format!("cannot tell who runs the service: {e}")))?;
    // System mode is for a service that runs as SYSTEM or root (door C: "admin"). A service of an ordinary user would hold the
    // data of every user in a file that this user could read. A development build may run it as an ordinary user (the design:
    // the test switches do nothing in a release build).
    if system && !own.admin && !cfg!(debug_assertions) {
        return Err(StartError::Unsupported("System mode needs a service that runs as SYSTEM or root.".to_string()));
    }
    let address = cfg
        .door_address
        .clone()
        .unwrap_or_else(|| if system { config::door_address_for_system(&cfg.data_dir) } else { config::door_address_for_user(&cfg.data_dir, &own) });
    let tightened = make_data_dir(&cfg.data_dir, system)?;
    // The door first: a second service of the same user finds the first one here, before it touches anything else.
    let (clock, zone) = (cfg.clock.clone(), cfg.zone);
    let make_log = |data_dir: &Path| {
        let stamp_clock = clock.clone();
        Arc::new(Logger::open(
            data_dir,
            Box::new(move || {
                let utc = stamp_clock.utc_ms();
                (utc, zone.make().offset_min(utc))
            }),
        ))
    };
    let door = match transport::bind(&address, &own, system) {
        Ok(d) => d,
        Err(BindError::AlreadyRunning) => {
            return Err(StartError::AlreadyRunning("another service answers on the door of this user".to_string()));
        }
        Err(BindError::OtherAccount) => {
            // One line in the log, so that a person who looks for the missing tracking finds the reason.
            make_log(&cfg.data_dir).error(transport::OTHER_ACCOUNT_TEXT, None);
            return Err(StartError::OtherAccount);
        }
        Err(BindError::Failed(s)) => return Err(StartError::Os(s)),
    };
    let log = make_log(&cfg.data_dir);
    if tightened {
        log.warning(if system {
            "the data folder had another mode than 0711; it is 0711 now"
        } else {
            "the data folder had a wider mode than 0700; it is 0700 now"
        });
    }
    let data_dir = cfg.data_dir.clone();
    let (to_brain, rx) = channel::<Msg>();
    let (ready_tx, ready_rx) = channel::<Result<(), StartError>>();
    let (blog, bown, baddr) = (log.clone(), own.clone(), address.clone());
    let self_tx = to_brain.clone();
    let lost = keylost::KeyLost {
        service_version: cfg.service_version.clone(),
        run_mode: cfg.run_mode,
        data_dir: cfg.data_dir.clone(),
        clock: cfg.clock.clone(),
        offset_min: cfg.zone.make().offset_min(cfg.clock.utc_ms()),
    };
    let brain = std::thread::Builder::new()
        .name("pulse-brain".to_string())
        .spawn(move || match brain::Brain::new(cfg, blog.clone(), bown, baddr) {
            Ok(mut b) => {
                b.set_self_sender(self_tx);
                b.run(rx, ready_tx)
            }
            // The key file is lost (data-format 2.6): the service stays up, says `key_lost` and serves nothing else.
            Err(StartError::Store(e @ (StoreError::MissingKey { .. } | StoreError::WrongKey { .. } | StoreError::BadKeyFile { .. }))) => {
                blog.error("the key file is lost: the data file cannot be opened", Some(&e));
                let _ = ready_tx.send(Ok(()));
                lost.run(rx);
            }
            Err(e) => {
                let _ = ready_tx.send(Err(e));
            }
        })
        .map_err(|e| StartError::Os(format!("cannot start the thread of the service: {e}")))?;
    // The door answers from now on, also while the import of the first start runs. `start` returns
    // when the service is ready: for a first start that is when the import ends.
    let stop = Arc::new(AtomicBool::new(false));
    let next_id = Arc::new(AtomicU64::new(1));
    let waker = door.waker.clone();
    let (atx, astop, anext, alog, aown) = (to_brain.clone(), stop.clone(), next_id.clone(), log.clone(), own.clone());
    let acceptor = std::thread::Builder::new()
        .name("door-accept".to_string())
        .spawn(move || conn::accept_loop(door.listener, atx, astop, anext, alog, aown, system))
        .map_err(|e| StartError::Os(format!("cannot start the thread of the door: {e}")))?;
    let failed = match ready_rx.recv() {
        Ok(Ok(())) => None,
        Ok(Err(e)) => Some(e),
        Err(_) => Some(StartError::Other("the service ended before it was ready".to_string())),
    };
    if let Some(e) = failed {
        let _ = brain.join();
        stop.store(true, Ordering::SeqCst);
        waker();
        let _ = acceptor.join();
        return Err(e);
    }
    Ok(Running { to_brain, brain: Some(brain), acceptor: Some(acceptor), waker, stop, address, data_dir, next_id, clock })
}

impl Running {
    /// The address of the door: the socket path or the pipe name.
    pub fn door_address(&self) -> &str {
        &self.address
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    /// Wait until every message so far is handled and every wake that is due has run.
    pub fn sync(&self) {
        let (tx, rx) = channel();
        if self.to_brain.send(Msg::Ctl(Ctl::Sync(tx))).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(30));
        }
    }

    /// A one-time start token for the helper of a session (door C). The service makes these itself when it starts the
    /// helper; a test asks for one.
    pub fn issue_start_token(&self, session_id: &str) -> Option<String> {
        let (tx, rx) = channel();
        self.to_brain.send(Msg::Ctl(Ctl::IssueToken { user: None, session_id: session_id.to_string(), pid: None, reply: tx })).ok()?;
        rx.recv_timeout(Duration::from_secs(30)).ok()
    }

    /// A one-time start token for the helper of a session of one user (system mode: the slot of that user, door C). The user is
    /// named as the system names it (`Identity::sys_id`) and must have connected once. None: the user is not known.
    pub fn issue_start_token_for(&self, sys_id: &str, session_id: &str) -> Option<String> {
        self.issue_start_token_for_process(sys_id, session_id, None)
    }

    /// As [`Self::issue_start_token_for`], and only the process `pid` may use the token (Windows system mode: the process that
    /// the service started;, door item 4).
    pub fn issue_start_token_for_process(&self, sys_id: &str, session_id: &str, pid: Option<u32>) -> Option<String> {
        let (tx, rx) = channel();
        self.to_brain
            .send(Msg::Ctl(Ctl::IssueToken { user: Some(sys_id.to_string()), session_id: session_id.to_string(), pid, reply: tx }))
            .ok()?;
        rx.recv_timeout(Duration::from_secs(30)).ok()
    }

    /// A handle that can stop the service from another thread (the control handler of a Windows service).
    pub fn stop_handle(&self) -> StopHandle {
        StopHandle { to_brain: self.to_brain.clone() }
    }

    /// The state of the timer and the counters.
    pub fn info(&self) -> Option<Info> {
        let (tx, rx) = channel();
        self.to_brain.send(Msg::Ctl(Ctl::Info(tx))).ok()?;
        rx.recv_timeout(Duration::from_secs(30)).ok()
    }

    /// Ask the helper to close an app (`do.close_app`). Stage 5 builds the rule that asks; stage 1 has none. The service
    /// sends the command only where the capability list says `yes` or `limited`; else the answer is `not_available`.
    pub fn close_app(&self, app: pulse_types::model::AppKey, force: bool) -> Result<(), errors::DoorError> {
        self.owner_command(msg::OwnerCommand::CloseApp { app, force })
    }

    /// Ask the helper for a screen action (`do.screen_action`: stages 4 and 5). Same rule as `close_app`.
    pub fn screen_action(&self, action: pulse_types::helper::ScreenAction) -> Result<(), errors::DoorError> {
        self.owner_command(msg::OwnerCommand::ScreenAction(action))
    }

    /// A request of a way or of the screen about linked PCs: add or remove a PC, put a control in the
    /// outbox, take the controls that wait, hand in a control that came from another PC.
    pub fn link(&self, req: brain::remote::LinkReq) -> Result<brain::remote::LinkAnswer, errors::DoorError> {
        let (tx, rx) = channel();
        self.to_brain.send(Msg::Ctl(Ctl::Link { req, reply: tx })).map_err(|_| errors::DoorError::internal())?;
        rx.recv_timeout(Duration::from_secs(30)).map_err(|_| errors::DoorError::internal())?
    }

    fn owner_command(&self, what: msg::OwnerCommand) -> Result<(), errors::DoorError> {
        let (tx, rx) = channel();
        self.to_brain
            .send(Msg::Ctl(Ctl::Command { what, reply: tx }))
            .map_err(|_| errors::DoorError::internal())?;
        rx.recv_timeout(Duration::from_secs(30)).map_err(|_| errors::DoorError::internal())?
    }

    /// A connection with no socket, for a test (see `LocalConn`). The identity is what a socket would have told.
    pub fn attach_local(&self, identity: Identity) -> LocalConn {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (out, rx) = sync_channel::<Vec<u8>>(EVENT_BUFFER);
        let _ = self.to_brain.send(Msg::Open(NewConn { id, out, closer: Arc::new(NoClose), identity, caller: pulse_types::model::CallerKind::OsUser, is_helper: Arc::new(std::sync::atomic::AtomicBool::new(false)) }));
        LocalConn { id, to_brain: self.to_brain.clone(), rx }
    }

    /// Stop the service and wait for its threads. The data file is closed cleanly.
    pub fn stop(mut self) {
        self.stop_inner();
    }

    /// Wait until the service stops by itself (`service.stop` over the door).
    pub fn wait(mut self) {
        if let Some(b) = self.brain.take() {
            let _ = b.join();
        }
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        let (tx, rx) = channel();
        if self.to_brain.send(Msg::Ctl(Ctl::Stop(tx))).is_ok() {
            let _ = rx.recv_timeout(Duration::from_secs(30));
        }
        if let Some(b) = self.brain.take() {
            let _ = b.join();
        }
        self.stop.store(true, Ordering::SeqCst);
        (self.waker)();
        if let Some(a) = self.acceptor.take() {
            let _ = a.join();
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.brain.is_some() || self.acceptor.is_some() {
            self.stop_inner();
        }
    }
}
