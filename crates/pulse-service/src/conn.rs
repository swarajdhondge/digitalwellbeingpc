//! The threads of a connection. One thread reads lines, one thread writes lines. Neither touches the state: the
//! reader sends `Msg` to the brain, and the writer takes finished lines from a bounded queue (door E.5).

use crate::errors::DoorError;
use crate::log::Logger;
use crate::msg::{ConnId, ConnQueue, Held, Msg, NewConn, QueuedBytes};
use crate::os::Identity;
use crate::transport::{Accepted, Closer, Listener};
use pulse_types::error::ErrorCode;
use pulse_types::{EVENT_BUFFER, MAX_LINE_BYTES};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, Sender, SyncSender};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::thread;

/// One JSON line for the queue of a connection (with its line feed).
pub fn line_of(value: &serde_json::Value) -> Vec<u8> {
    let mut v = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    v.push(b'\n');
    v
}

/// At most this many connections are open at once. A client that opens many connections and says nothing must not
/// use up the file handles and threads of the service. Each connection costs 4 file handles and 2 threads. When the limit is
/// reached, the oldest connection that has not yet sent a whole line is closed to make room for the new one, so a new client
/// still gets in. If every open connection has spoken, the new one is refused in user mode; in system mode the oldest connection of
/// the user who has the most takes that place (see `MAX_OPEN_PER_USER`).
pub const MAX_OPEN: usize = 128;

/// System mode: at most this many connections are open for one user at once (security review H3). The user is the one that the
/// system gave for the connection (`Identity::sys_id`). When a user opens one more, that user's oldest connection is closed, so the
/// new one always gets in and one user cannot use up the places of the others. A helper that comes back is such a new connection.
pub const MAX_OPEN_PER_USER: usize = 16;

/// One open connection, as the accept loop knows it.
struct Open {
    id: ConnId,
    /// Set when a whole line came from this connection.
    spoke: Arc<AtomicBool>,
    closer: Arc<dyn Closer>,
    /// The user of the connection (`Identity::sys_id`), known after its first byte.
    owner: Option<String>,
    /// True once the brain accepted a `helper.hello` on this connection. Such a connection is never closed to make room.
    helper: Arc<AtomicBool>,
}

struct Reg {
    open: VecDeque<Open>,
    flood: FloodLog,
    /// The bytes that each user has in the queue of the brain (system mode, security.
    queued_by_user: std::collections::HashMap<String, QueuedBytes>,
}

type Registry = Arc<Mutex<Reg>>;

/// At most one log line a second for the same kind of flood event; the lines that were left out are counted in the next one.
struct FloodLog {
    last: Option<std::time::Instant>,
    skipped: u32,
}

impl FloodLog {
    fn warn(&mut self, log: &Logger, text: &str) {
        let now = std::time::Instant::now();
        if self.last.is_some_and(|t| now.duration_since(t) < std::time::Duration::from_secs(1)) {
            self.skipped += 1;
            return;
        }
        let more = std::mem::take(&mut self.skipped);
        self.last = Some(now);
        if more == 0 {
            log.warning(text);
        } else {
            log.warning(&format!("{text} ({more} more in the last second)"));
        }
    }
}

/// The accept loop: it makes the threads of each new connection.
pub fn accept_loop(
    mut listener: Box<dyn Listener>,
    to_brain: Sender<Msg>,
    stop: Arc<AtomicBool>,
    next_id: Arc<AtomicU64>,
    log: Arc<Logger>,
    own: Identity,
    system: bool,
) {
    // A flood makes hundreds of these events in a moment. One log line a second is enough (each line is a file write).
    let queued: QueuedBytes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let reg: Registry = Arc::new(Mutex::new(Reg { open: VecDeque::new(), flood: FloodLog { last: None, skipped: 0 }, queued_by_user: Default::default() }));
    loop {
        match listener.accept() {
            Ok(Some(acc)) => {
                let began = std::time::Instant::now();
                let id = next_id.fetch_add(1, Ordering::SeqCst);
                let spoke = Arc::new(AtomicBool::new(false));
                let helper = Arc::new(AtomicBool::new(false));
                {
                    let mut guard = reg.lock().unwrap_or_else(|e| e.into_inner());
                    let Reg { open, flood, .. } = &mut *guard;
                    if open.len() >= MAX_OPEN {
                        match open.iter().position(|o| !o.spoke.load(Ordering::SeqCst) && !o.helper.load(Ordering::SeqCst)) {
                            Some(i) => {
                                if let Some(old) = open.remove(i) {
                                    flood.warn(&log, "too many open connections; the oldest silent one is closed");
                                    old.closer.close();
                                }
                            }
                            None => {
                                // System mode: the user with the most connections gives one place. User mode (one user): refuse.
                                let victim = if system { guard_victim(open) } else { None };
                                match victim.and_then(|i| open.remove(i)) {
                                    Some(old) => {
                                        flood.warn(&log, "too many open connections in use; the oldest of the user with the most is closed");
                                        old.closer.close();
                                    }
                                    None => {
                                        flood.warn(&log, "too many open connections that are in use; a new one is refused");
                                        acc.closer.close();
                                        continue;
                                    }
                                }
                            }
                        }
                    }
                    open.push_back(Open { id, spoke: spoke.clone(), closer: acc.closer.clone(), owner: None, helper: helper.clone() });
                }
                spawn_connection(acc, id, to_brain.clone(), log.clone(), own.clone(), system, reg.clone(), spoke, helper, queued.clone());
                // While the loop is busy, new clients wait in the queue of the socket and are refused when it is full (found in the
                // macOS test machine: a client was refused during a flood of 155). A slow turn is logged, at most once a second, to name the cause.
                let took = began.elapsed();
                if took >= std::time::Duration::from_millis(20) {
                    let mut guard = reg.lock().unwrap_or_else(|e| e.into_inner());
                    let open = guard.open.len();
                    guard.flood.warn(&log, &format!("the accept loop needed {} ms for connection {id} ({open} open)", took.as_millis()));
                }
            }
            Ok(None) => break,
            Err(e) => {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                log.error("the door could not accept a connection", Some(&e));
                thread::sleep(std::time::Duration::from_millis(200));
            }
        }
        if stop.load(Ordering::SeqCst) {
            break;
        }
    }
}

/// What the writer thread of a connection needs. The thread starts when the caller says the first byte, not at the accept: a
/// connection that stays silent (a flood of them) then costs one thread, not two, and the accept loop answers a new client sooner.
struct WriterParts {
    rx: Receiver<Vec<u8>>,
    writer: Box<dyn Write + Send>,
    closer: Arc<dyn Closer>,
    log: Arc<Logger>,
    id: ConnId,
}

impl WriterParts {
    /// Start the writer thread. `false` when it could not start (the connection is closed).
    fn start(self) -> bool {
        let WriterParts { rx, writer, closer, log, id } = self;
        let (wcloser, wlog) = (closer.clone(), log.clone());
        let spawned = thread::Builder::new().name(format!("door-write-{id}")).spawn(move || write_loop(rx, writer, wcloser, wlog));
        if let Err(e) = spawned {
            log.error("cannot start the writer thread of a connection", Some(&e));
            closer.close();
            return false;
        }
        true
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_connection(acc: Accepted, id: ConnId, to_brain: Sender<Msg>, log: Arc<Logger>, own: Identity, system: bool, reg: Registry, spoke: Arc<AtomicBool>, helper: Arc<AtomicBool>, queued: QueuedBytes) {
    let Accepted { reader, writer, closer, resolve } = acc;
    let (out_tx, out_rx) = sync_channel::<Vec<u8>>(EVENT_BUFFER);
    let parts = WriterParts { rx: out_rx, writer, closer: closer.clone(), log: log.clone(), id };
    let rcloser = closer.clone();
    let rlog = log.clone();
    let spawned = thread::Builder::new()
        .name(format!("door-read-{id}"))
        .spawn(move || read_loop(id, reader, resolve, to_brain, out_tx, parts, rcloser, rlog, own, system, reg, spoke, helper, queued));
    if let Err(e) = spawned {
        log.error("cannot start the reader thread of a connection", Some(&e));
        closer.close();
    }
}

fn write_loop(rx: Receiver<Vec<u8>>, mut writer: Box<dyn Write + Send>, closer: Arc<dyn Closer>, log: Arc<Logger>) {
    while let Ok(line) = rx.recv() {
        if line.is_empty() {
            break; // close after the lines before it
        }
        if let Err(e) = writer.write_all(&line).and_then(|()| writer.flush()) {
            // A client that went away gives a broken pipe: that is not a fault of the service.
            if e.kind() != std::io::ErrorKind::BrokenPipe && e.kind() != std::io::ErrorKind::ConnectionReset {
                log.warning(&format!("a connection could not be written: {:?}", e.kind()));
            }
            break;
        }
    }
    closer.close();
}

/// Refuse a caller: one `not_allowed` line, then close. Nothing reaches the brain.
fn refuse(out: &SyncSender<Vec<u8>>, reason: &str) {
    let e = DoorError::not_allowed(reason);
    let line = line_of(&serde_json::to_value(e.response(None)).unwrap_or_default());
    let _ = out.try_send(line);
    let _ = out.try_send(Vec::new());
}

#[allow(clippy::too_many_arguments)]
fn read_loop(
    id: ConnId,
    mut reader: Box<dyn Read + Send>,
    resolve: Box<dyn FnOnce() -> std::io::Result<Identity> + Send>,
    to_brain: Sender<Msg>,
    out: SyncSender<Vec<u8>>,
    parts: WriterParts,
    closer: Arc<dyn Closer>,
    log: Arc<Logger>,
    own: Identity,
    system: bool,
    reg: Registry,
    spoke: Arc<AtomicBool>,
    helper: Arc<AtomicBool>,
    queued: QueuedBytes,
) {
    let waiting = ConnQueue::new();
    // System mode: what the user of this connection has in the queue (all connections of that user), set at the first byte.
    let mut user_queued: Option<QueuedBytes> = None;
    let mut parts = Some(parts);
    let mut resolve = Some(resolve);
    let mut line: Vec<u8> = Vec::new();
    let mut chunk = vec![0u8; 16 * 1024];
    'read: loop {
        let n = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        if let Some(r) = resolve.take() {
            // The first byte came: the connection may need to answer now, so the writer starts here.
            if parts.take().is_some_and(|p| !p.start()) {
                break 'read;
            }
            // The caller is read from the socket or the pipe itself, never from a message (door C).
            let asked = std::time::Instant::now();
            let who = r();
            // A slow look-up of the caller holds the first answer to that caller (and, behind one lock, to others): name it in the log.
            if asked.elapsed() >= std::time::Duration::from_millis(20) {
                let mut g = reg.lock().unwrap_or_else(|e| e.into_inner());
                g.flood.warn(&log, &format!("reading who the caller is needed {} ms for connection {id}", asked.elapsed().as_millis()));
            }
            match who {
                // System mode: a caller whose name the system could not read is refused (door item 7).
                Ok(who) if system && crate::os::caller_name_unknown(&who) => {
                    log.error("could not read the name of a caller; refused", None);
                    refuse(&out, "unknown_user");
                    forget(&reg, id);
                    return;
                }
                // System mode: every user of the PC may use the door, and the brain gives each one only that user's data (door A).
                Ok(who) if system || who.sys_id == own.sys_id => {
                    if system {
                        limit_user(&reg, &log, id, &who.sys_id);
                        let mut g = reg.lock().unwrap_or_else(|e| e.into_inner());
                        user_queued = Some(g.queued_by_user.entry(who.sys_id.clone()).or_default().clone());
                    }
                    let new = NewConn { id, out: out.clone(), closer: closer.clone(), identity: who, caller: pulse_types::model::CallerKind::OsUser, is_helper: helper.clone() };
                    if to_brain.send(Msg::Open(new)).is_err() {
                        break 'read;
                    }
                }
                Ok(_) => {
                    // User mode: only this user may use the door (door A). The system gave the door to nobody
                    // else; this is the second lock.
                    log.warning("refused a caller that is another user of this PC");
                    refuse(&out, "wrong_user");
                    forget(&reg, id);
                    return;
                }
                Err(e) => {
                    log.error("could not tell who a caller is; refused", Some(&e));
                    refuse(&out, "unknown_user");
                    forget(&reg, id);
                    return;
                }
            }
        }
        for &b in &chunk[..n] {
            if b == b'\n' {
                spoke.store(true, Ordering::SeqCst);
                let bytes = std::mem::take(&mut line);
                // The queue of the brain is bounded: when this connection or all of them have too much in it, the line is
                // answered with `busy` here and is not queued (security.
                let Some(held) = Held::take(&queued, user_queued.as_ref(), &waiting, bytes.len()) else {
                    let _ = out.try_send(line_of(&serde_json::to_value(DoorError::busy(100).response(id_of(&bytes))).unwrap_or_default()));
                    continue;
                };
                if to_brain.send(Msg::Line { conn: id, bytes, held: Some(held) }).is_err() {
                    break 'read;
                }
            } else {
                line.push(b);
                if line.len() > MAX_LINE_BYTES {
                    let _ = to_brain.send(Msg::TooLong { conn: id });
                    // The brain answers and closes the connection. Until then the rest of the line is read and thrown
                    // away, so that a client that is still writing it does not block.
                    while matches!(reader.read(&mut chunk), Ok(n) if n > 0) {}
                    // Then the brain forgets the connection (it holds the last handle that keeps the socket open).
                    break 'read;
                }
            }
        }
    }
    forget(&reg, id);
    let _ = to_brain.send(Msg::Closed { conn: id });
}

/// The `id` of a request line, for the answer that refuses it. None when the line has none or cannot be read.
fn id_of(line: &[u8]) -> Option<pulse_types::envelope::Id> {
    #[derive(serde::Deserialize)]
    struct OnlyId {
        id: Option<pulse_types::envelope::Id>,
    }
    serde_json::from_slice::<OnlyId>(line).ok().and_then(|o| o.id)
}

fn forget(reg: &Registry, id: ConnId) {
    reg.lock().unwrap_or_else(|e| e.into_inner()).open.retain(|o| o.id != id);
}

/// The index of the oldest connection of the user who has the most connections.
/// A helper connection is never the victim.
fn guard_victim(open: &VecDeque<Open>) -> Option<usize> {
    let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for o in open.iter() {
        if let Some(u) = o.owner.as_deref() {
            *counts.entry(u).or_default() += 1;
        }
    }
    let (user, _) = counts.into_iter().max_by_key(|(_, n)| *n)?;
    open.iter().position(|o| o.owner.as_deref() == Some(user) && !o.helper.load(Ordering::SeqCst))
}

/// System mode: the connection `id` belongs to `user`. If the user has more than `MAX_OPEN_PER_USER` connections, the oldest ones
/// of that user are closed (never `id` itself).
fn limit_user(reg: &Registry, log: &Logger, id: ConnId, user: &str) {
    let mut guard = reg.lock().unwrap_or_else(|e| e.into_inner());
    let Reg { open, flood, .. } = &mut *guard;
    if let Some(me) = open.iter_mut().find(|o| o.id == id) {
        me.owner = Some(user.to_string());
    }
    while open.iter().filter(|o| o.owner.as_deref() == Some(user)).count() > MAX_OPEN_PER_USER {
        let Some(i) = open.iter().position(|o| o.id != id && o.owner.as_deref() == Some(user) && !o.helper.load(Ordering::SeqCst)) else { break };
        if let Some(old) = open.remove(i) {
            flood.warn(log, "a user has too many open connections; the oldest one of that user is closed");
            old.closer.close();
        }
    }
}

/// The error for a line that is too long (door A).
pub fn too_long_error() -> DoorError {
    DoorError::new(ErrorCode::InvalidRequest)
}
