//! What the parts of the service say to the one thread that owns the state (the "brain").
//!
//! The parts are: the thread that accepts connections, and for each connection one thread that reads and one that
//! writes. They never touch the state. They only send `Msg` to the brain, and the brain puts finished lines in the
//! bounded queue of each connection (door E.5: a subscriber that does not read can never block the service).

use crate::errors::DoorError;
use crate::os::Identity;
use crate::transport::Closer;
use std::sync::mpsc::{Sender, SyncSender};
use std::sync::Arc;

pub type ConnId = u64;

/// A new connection that is allowed to talk (the caller was identified).
pub struct NewConn {
    pub id: ConnId,
    /// The queue of lines for the writer thread. An empty line means: close after the lines before it.
    pub out: SyncSender<Vec<u8>>,
    pub closer: Arc<dyn Closer>,
    pub identity: Identity,
    /// Who the connection is for the door (door C). The sockets and the pipes give `os_user`; only the local web address gives
    /// `read_key`.
    pub caller: pulse_types::model::CallerKind,
    /// Set by the brain after a good `helper.hello`. The accept loop then never closes this connection to make room (review
    /// 2026-12-20, door item 1: a child could push their own helper out with a flood of connections).
    pub is_helper: Arc<std::sync::atomic::AtomicBool>,
}

/// A request of the owner of the service, not of a client of the door (the test rig and the program that starts it).
pub enum Ctl {
    /// Answer when every message before this one is handled, and every wake that is due has run.
    Sync(Sender<()>),
    /// Save, tell the subscribers, close the files and stop.
    Stop(Sender<()>),
    /// A one-time start token for the helper of this session (door C). `user`: the system id of the user whose slot gets it (system
    /// mode); None is the user that the service itself runs as.
    /// `pid`: the one process that may use the token (Windows system mode; None: any process of the user and session).
    IssueToken { user: Option<String>, session_id: String, pid: Option<u32>, reply: Sender<String> },
    /// The state of the timer and the counters, for tests and for `status`.
    Info(Sender<Info>),
    /// A command to the helper that a later stage asks for (`do.close_app`: stage 5; `do.screen_action`: stages 4 and 5).
    /// Stage 1 has no rule that asks for them. The service sends one only where the capability list allows it (door E.6);
    /// otherwise the answer is `not_available` with the capability.
    Command { what: OwnerCommand, reply: Sender<Result<(), DoorError>> },
    /// A request of the way that carries messages between linked PCs (`spec/linking.md` section 6.7 and 11).
    Link { req: crate::brain::remote::LinkReq, reply: Sender<Result<crate::brain::remote::LinkAnswer, DoorError>> },
}

#[derive(Debug, Clone)]
pub enum OwnerCommand {
    CloseApp { app: pulse_types::model::AppKey, force: bool },
    ScreenAction(pulse_types::helper::ScreenAction),
}

/// The queue of lines for the brain is bounded: for one connection (lines and bytes), and for all connections together (bytes).
/// The cap of one connection is small, so one connection cannot fill the whole queue and make the others get `busy`.
pub const MAX_QUEUED_LINES_PER_CONN: usize = 64;
pub const MAX_QUEUED_BYTES_PER_CONN: usize = 2 * 1024 * 1024;
pub const MAX_QUEUED_BYTES: usize = 64 * 1024 * 1024;
/// System mode: all connections of one user together may hold this many bytes, so one user cannot fill the global cap and make the
/// lines of the other users get `busy`. The global cap stays as the last guard.
pub const MAX_QUEUED_BYTES_PER_USER: usize = 8 * 1024 * 1024;

/// What the connections have in the queue of the brain, in bytes (all connections).
pub type QueuedBytes = Arc<std::sync::atomic::AtomicUsize>;

/// What one connection has in the queue of the brain.
#[derive(Default)]
pub struct ConnQueue {
    lines: std::sync::atomic::AtomicUsize,
    bytes: std::sync::atomic::AtomicUsize,
}

impl ConnQueue {
    pub fn new() -> Arc<ConnQueue> {
        Arc::new(ConnQueue::default())
    }
}

/// A place in the queue of the brain. It gives the place back when it is dropped (the brain has handled the line, or the queue is gone).
pub struct Held {
    all: QueuedBytes,
    user: Option<QueuedBytes>,
    conn: Arc<ConnQueue>,
    bytes: usize,
}

impl Held {
    /// Take a place for a line of `bytes`. `None` when the connection has `MAX_QUEUED_LINES_PER_CONN` lines or
    /// `MAX_QUEUED_BYTES_PER_CONN` bytes in the queue, the user has `MAX_QUEUED_BYTES_PER_USER` in it (`user`, system mode), or all
    /// connections have `MAX_QUEUED_BYTES` in it.
    pub fn take(all: &QueuedBytes, user: Option<&QueuedBytes>, conn: &Arc<ConnQueue>, bytes: usize) -> Option<Held> {
        use std::sync::atomic::Ordering::SeqCst;
        if conn.lines.fetch_add(1, SeqCst) >= MAX_QUEUED_LINES_PER_CONN {
            conn.lines.fetch_sub(1, SeqCst);
            return None;
        }
        if conn.bytes.fetch_add(bytes, SeqCst).saturating_add(bytes) > MAX_QUEUED_BYTES_PER_CONN {
            conn.bytes.fetch_sub(bytes, SeqCst);
            conn.lines.fetch_sub(1, SeqCst);
            return None;
        }
        if let Some(u) = user {
            if u.fetch_add(bytes, SeqCst).saturating_add(bytes) > MAX_QUEUED_BYTES_PER_USER {
                u.fetch_sub(bytes, SeqCst);
                conn.bytes.fetch_sub(bytes, SeqCst);
                conn.lines.fetch_sub(1, SeqCst);
                return None;
            }
        }
        if all.fetch_add(bytes, SeqCst).saturating_add(bytes) > MAX_QUEUED_BYTES {
            all.fetch_sub(bytes, SeqCst);
            if let Some(u) = user {
                u.fetch_sub(bytes, SeqCst);
            }
            conn.bytes.fetch_sub(bytes, SeqCst);
            conn.lines.fetch_sub(1, SeqCst);
            return None;
        }
        Some(Held { all: all.clone(), user: user.cloned(), conn: conn.clone(), bytes })
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering::SeqCst;
        self.all.fetch_sub(self.bytes, SeqCst);
        if let Some(u) = &self.user {
            u.fetch_sub(self.bytes, SeqCst);
        }
        self.conn.bytes.fetch_sub(self.bytes, SeqCst);
        self.conn.lines.fetch_sub(1, SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Security: one user fills the share of that user over many connections, and another user still gets a place.
    #[test]
    fn one_user_cannot_fill_the_queue_for_the_other_users() {
        let all: QueuedBytes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (ua, ub): (QueuedBytes, QueuedBytes) = (Default::default(), Default::default());
        let big = 1024 * 1024;
        let mut held = Vec::new();
        // User A: several connections of 2 MiB each fill the share of 8 MiB.
        for _ in 0..(MAX_QUEUED_BYTES_PER_USER / big) {
            let c = ConnQueue::new();
            held.push(Held::take(&all, Some(&ua), &c, big).expect("within the share"));
        }
        let c = ConnQueue::new();
        assert!(Held::take(&all, Some(&ua), &c, big).is_none(), "the share of user A is full");
        assert!(Held::take(&all, Some(&ub), &c, big).is_some(), "user B still gets a place");
        assert_eq!(all.load(std::sync::atomic::Ordering::SeqCst), MAX_QUEUED_BYTES_PER_USER, "a refused line holds no byte");
        held.clear();
        assert!(Held::take(&all, Some(&ua), &c, big).is_some(), "the places come back");
    }

    /// One connection cannot take the bytes of the others: after it is full, another connection still gets a place.
    #[test]
    fn one_connection_cannot_fill_the_queue_for_the_others() {
        let all: QueuedBytes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let a = ConnQueue::new();
        let b = ConnQueue::new();
        let big = 1024 * 1024;
        let h1 = Held::take(&all, None, &a, big).expect("first");
        let _h2 = Held::take(&all, None, &a, big).expect("second");
        assert!(Held::take(&all, None, &a, big).is_none(), "the share of one connection is full");
        assert!(Held::take(&all, None, &b, big).is_some(), "another connection still gets a place");
        drop(h1);
        assert!(Held::take(&all, None, &a, big).is_some(), "the place comes back when the line is handled");
    }
}

pub enum Msg {
    Open(NewConn),
    /// One line of a connection. `held` is the place that the line takes in the queue (security: the reader of a
    /// socket or pipe sets it, and it is given back when the brain drops the message. Other senders pass `None`.
    Line { conn: ConnId, bytes: Vec<u8>, held: Option<Held> },
    /// A line longer than `MAX_LINE_BYTES` came (door A): answer `invalid_request` and close.
    TooLong { conn: ConnId },
    Closed { conn: ConnId },
    Ctl(Ctl),
    /// A job that ran on a thread of its own has ended (an export, a backup, the check of a backup for a restore).
    Job(Box<JobDone>),
    /// The thread of the updater changed its state (a check or a download ended): the brain reads the view.
    UpdateChanged,
}

/// The end of a job, with what it made or why it failed.
pub struct JobDone {
    pub job: u64,
    pub result: JobResult,
}

pub enum JobResult {
    /// The files of an export are written, or the reason why not.
    Written(Result<(), DoorError>),
    /// The way back is written into the old folder, as the caller (`data.export_for_pulse_2` in system mode).
    Pulse2(Result<pulse_store::Export2xReport, DoorError>),
    /// The backup is written.
    Backup(Result<pulse_store::BackupWritten, pulse_store::StoreError>),
    /// The manifest of a backup is read (`backup.inspect`).
    Inspected(pulse_types::read::BackupInspectResult),
    /// The backup is checked and the new file is made.
    Staged(Result<pulse_store::Staged, pulse_store::StoreError>),
}

/// The one timer and what asks for it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WakeInfo {
    /// The monotonic moment at which the counting core asked to be woken.
    pub counting: Option<u64>,
    /// The same for the rule engines.
    pub engines: Option<u64>,
    /// The other reasons that the service has: the 10 s sound poll, the answer time of a poll or a command, the end of a
    /// confirm request, the next `usage.changed`.
    pub service: Option<u64>,
    /// The moment at which the one timer fires: the smallest of the three.
    pub timer: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct Info {
    pub wake: WakeInfo,
    pub connections: usize,
    pub helpers: usize,
    /// Commands that the service sent to helpers.
    pub commands_sent: u64,
    /// Calls that came from helpers.
    pub helper_calls: u64,
    /// Focus sounds that the engines asked for and that nothing plays (`SoundCue::FocusCompleted`, waiting for a decision).
    pub unplayed_focus_sounds: u64,
    /// Subscribers that were dropped because their buffer was full.
    pub dropped_subscribers: u64,
    /// How many times the one timer woke the brain by time (not by a message).
    pub timer_wakes: u64,
    pub state_running: bool,
}
