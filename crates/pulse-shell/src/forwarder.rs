//! The forwarder (`spec/door.md` section E.7): the only way from a web page to the door. A page cannot open a
//! pipe or a socket, so every call of a page comes here.
//!
//! - Two lists. The main screen (client kind `screen`) may use the calls of the classes session, read, change, confirm
//!   and events. A dashboard in the locked box (client kind `dashboard`) may use session, read and events. The lists are
//!   not written here: they are `pulse_types::registry::forwarder_allows` and `dashboard_may_subscribe`. A call that is
//!   not on the list of the page is dropped here and never reaches the door.
//! - The forwarder makes `hello` itself and sets the client kind. A page cannot choose it: a `hello` of a page gets the
//!   answer of the forwarder's own `hello`.
//! - The door events come as one stream for each page, to the [`Sink`].
//! - The content of a call, of an answer or of an event is never written to a log (door section G). A fault says only
//!   the call name and the error name.
//! - The service never waits for the shell: the shell is an ordinary client. If it does not read, the service
//!   drops it (door E.5, "A slow subscriber").

use pulse_door_client::{PipeReader, PipeWriter};
use pulse_types::DOOR_VERSION;
use pulse_types::registry::{ForwarderProfile, dashboard_may_subscribe, forwarder_allows};
use pulse_types::session::Topic;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::Duration;

/// The version that `hello` says (as the `pulse` command and the service).
pub const CLIENT_VERSION: &str = "3.0.0";
/// The longest wait for the answer of one call of a page.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the handshake (`hello` and `events.subscribe`) may take.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the shell waits before it asks again for a service that is not there.
const RETRY_EVERY: Duration = Duration::from_secs(1);

/// The kind of page that a call comes from. The window label decides it (Rust knows the label; a page cannot change it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    /// The main screen (window label `main`).
    Main,
    /// A dashboard in the locked box (window label `box`).
    Box,
}

impl Page {
    pub fn from_label(label: &str) -> Option<Page> {
        match label {
            "main" => Some(Page::Main),
            "box" => Some(Page::Box),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Page::Main => "main",
            Page::Box => "box",
        }
    }

    pub fn profile(self) -> ForwarderProfile {
        match self {
            Page::Main => ForwarderProfile::MainScreen,
            Page::Box => ForwarderProfile::Dashboard,
        }
    }

    /// The client kind of `hello` (door section C).
    pub fn client_kind(self) -> &'static str {
        match self {
            Page::Main => "screen",
            Page::Box => "dashboard",
        }
    }

    /// The topics that this page may have (door E.7: the box has all but six).
    pub fn topics(self) -> Vec<Topic> {
        match self {
            Page::Main => Topic::ALL.to_vec(),
            Page::Box => Topic::ALL.iter().copied().filter(|t| dashboard_may_subscribe(*t)).collect(),
        }
    }
}

/// Is the service there?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DoorState {
    Running,
    NotRunning,
}

impl DoorState {
    pub fn word(self) -> &'static str {
        match self {
            DoorState::Running => "running",
            DoorState::NotRunning => "not_running",
        }
    }
}

/// A call that did not give a result. A page reads `name` (a door error name, or one of the three of the forwarder:
/// `not_allowed`, `not_running`, `io`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CallFailure {
    pub name: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl CallFailure {
    pub fn new(name: &str, message: &str) -> CallFailure {
        CallFailure { name: name.to_string(), message: message.to_string(), data: None }
    }

    /// The call is not on the list of this page.
    pub fn dropped(page: Page) -> CallFailure {
        CallFailure::new("not_allowed", &format!("This call is not on the list of the {} page. It was not sent.", page.label()))
    }

    /// The call came from a window that is not a page of the shell.
    pub fn unknown_window() -> CallFailure {
        CallFailure::new("not_allowed", "This window may not make calls. The call was not sent.")
    }

    pub fn not_running() -> CallFailure {
        CallFailure::new("not_running", "Pulse is not running.")
    }

    pub fn io(message: &str) -> CallFailure {
        CallFailure::new("io", message)
    }

    /// The `error` object of an answer of the door.
    fn from_door(error: &Value) -> CallFailure {
        CallFailure {
            name: error.get("name").and_then(Value::as_str).unwrap_or("unknown").to_string(),
            message: error.get("message").and_then(Value::as_str).unwrap_or("").to_string(),
            data: error.get("data").cloned(),
        }
    }
}

/// The first check of the forwarder: is this call on the list of this page? Nothing is sent when it is not.
pub fn check(page: Page, method: &str) -> Result<(), CallFailure> {
    if forwarder_allows(page.profile(), method) { Ok(()) } else { Err(CallFailure::dropped(page)) }
}

/// Where the events and the state go (the Tauri windows, or a test).
pub trait Sink: Send + Sync {
    /// A door event for this page.
    fn event(&self, page: Page, method: &str, params: &Value);
    /// The service appeared or went away.
    fn state(&self, page: Page, state: DoorState);
}

type Pending = Arc<Mutex<HashMap<i64, Sender<Result<Value, CallFailure>>>>>;

/// One connection to the door, after `hello` and `events.subscribe`.
struct Link {
    writer: Mutex<PipeWriter>,
    pending: Pending,
    next_id: AtomicI64,
    alive: Arc<AtomicBool>,
    hello: Value,
    #[cfg(feature = "selftest")]
    sent: Mutex<Vec<String>>,
}

impl Link {
    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, CallFailure> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = channel();
        self.pending.lock().expect("pending lock").insert(id, tx);
        let line = format!("{}\n", json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        #[cfg(feature = "selftest")]
        self.sent.lock().expect("sent lock").push(method.to_string());
        let sent = self.writer.lock().expect("writer lock").send(&line);
        if let Err(e) = sent {
            self.pending.lock().expect("pending lock").remove(&id);
            self.alive.store(false, Ordering::SeqCst);
            return Err(CallFailure::io(&format!("the message could not be sent: {}", e.kind())));
        }
        match rx.recv_timeout(timeout) {
            Ok(result) => result,
            Err(_) => {
                self.pending.lock().expect("pending lock").remove(&id);
                Err(CallFailure::io("Pulse did not answer in time"))
            }
        }
    }
}

/// Read until the answer to `id`; notifications before it are skipped (nothing is subscribed yet).
fn handshake_call(reader: &mut PipeReader, writer: &mut PipeWriter, id: i64, method: &str, params: Value) -> Result<Value, CallFailure> {
    let line = format!("{}\n", json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
    writer.send(&line).map_err(|e| CallFailure::io(&format!("the message could not be sent: {}", e.kind())))?;
    loop {
        let line = match reader.read_line() {
            Ok(Some(l)) => l,
            Ok(None) => return Err(CallFailure::io("Pulse closed the connection")),
            Err(e) => return Err(CallFailure::io(&format!("the answer could not be read: {}", e.kind()))),
        };
        let Ok(value) = serde_json::from_str::<Value>(&line) else { return Err(CallFailure::io("the answer is not JSON")) };
        if value.get("id").and_then(Value::as_i64) != Some(id) {
            continue;
        }
        if let Some(error) = value.get("error") {
            return Err(CallFailure::from_door(error));
        }
        return value.get("result").cloned().ok_or_else(|| CallFailure::io("the answer has no result"));
    }
}

/// What the supervisor and the links share.
struct Inner {
    links: HashMap<Page, Arc<Link>>,
    attached: HashSet<Page>,
    last_state: HashMap<Page, DoorState>,
    stopped: bool,
}

pub struct Forwarder {
    me: Weak<Forwarder>,
    address: String,
    sink: Arc<dyn Sink>,
    inner: Mutex<Inner>,
    wake: Condvar,
    /// One connect at a time.
    connecting: Mutex<()>,
    dropped: AtomicU64,
}

impl Forwarder {
    /// `address` is [`crate::config::door_address`]. Nothing connects until a page is attached or calls.
    pub fn new(address: String, sink: Arc<dyn Sink>) -> Arc<Forwarder> {
        Arc::new_cyclic(|me| Forwarder {
            me: me.clone(),
            address,
            sink,
            inner: Mutex::new(Inner { links: HashMap::new(), attached: HashSet::new(), last_state: HashMap::new(), stopped: false }),
            wake: Condvar::new(),
            connecting: Mutex::new(()),
            dropped: AtomicU64::new(0),
        })
    }

    /// Start the thread that connects the attached pages and connects again when the service comes back. It sleeps while
    /// every attached page has a live connection.
    pub fn start(self: &Arc<Self>) {
        let me = self.clone();
        std::thread::spawn(move || me.supervise());
    }

    pub fn stop(&self) {
        self.inner.lock().expect("inner lock").stopped = true;
        self.wake.notify_all();
    }

    /// A window of this page exists: keep a connection for it.
    pub fn attach(&self, page: Page) {
        self.inner.lock().expect("inner lock").attached.insert(page);
        self.wake.notify_all();
    }

    /// The last window of this page is gone.
    pub fn detach(&self, page: Page) {
        let mut inner = self.inner.lock().expect("inner lock");
        inner.attached.remove(&page);
        inner.links.remove(&page);
        inner.last_state.remove(&page);
    }

    /// The state that a page sees now, and whether the shell has tried the door already (`false`: the answer is only the
    /// start value, an event will follow).
    pub fn state(&self, page: Page) -> (DoorState, bool) {
        let inner = self.inner.lock().expect("inner lock");
        let tried = inner.last_state.contains_key(&page);
        match inner.links.get(&page) {
            Some(link) if link.is_alive() => (DoorState::Running, tried),
            _ => (DoorState::NotRunning, tried),
        }
    }

    /// How many calls of pages were dropped (not on the list). Only a count.
    pub fn dropped_calls(&self) -> u64 {
        self.dropped.load(Ordering::SeqCst)
    }

    /// The names of the calls that were sent to the door for this page (the self-test reports them; names only).
    #[cfg(feature = "selftest")]
    pub fn sent_methods(&self, page: Page) -> Vec<String> {
        let inner = self.inner.lock().expect("inner lock");
        inner.links.get(&page).map(|l| l.sent.lock().expect("sent lock").clone()).unwrap_or_default()
    }

    /// One call of a page. The page, not the call, decides the list.
    pub fn call(&self, page: Page, method: &str, params: Option<Value>) -> Result<Value, CallFailure> {
        self.call_with_timeout(page, method, params, CALL_TIMEOUT)
    }

    pub fn call_with_timeout(&self, page: Page, method: &str, params: Option<Value>, timeout: Duration) -> Result<Value, CallFailure> {
        if let Err(refusal) = check(page, method) {
            self.dropped.fetch_add(1, Ordering::SeqCst);
            return Err(refusal);
        }
        let params = match params {
            None | Some(Value::Null) => json!({}),
            Some(p @ Value::Object(_)) => p,
            Some(_) => return Err(CallFailure::new("bad_params", "The parameters of a call are an object.")),
        };
        // The forwarder made `hello` and the subscription itself. A page gets their answers, and cannot say another client.
        if method == "hello" || method == "events.subscribe" {
            if method == "hello" {
                return Ok(self.link(page)?.hello.clone());
            }
            // The topics are checked first: a topic that is not on the list of the page is dropped (`not_allowed`) also when the
            // service is not running; only a good list needs the service (found by the box self-test, case A, 2026-12-14).
            let answer = self.page_subscribe(page, &params)?;
            self.link(page)?;
            return Ok(answer);
        }
        let link = self.link(page)?;
        let result = link.call(method, params, timeout);
        if !link.is_alive() {
            self.link_ended(page, &link.alive);
        }
        result
    }

    fn page_subscribe(&self, page: Page, params: &Value) -> Result<Value, CallFailure> {
        let Some(wanted) = params.get("topics").and_then(Value::as_array) else {
            return Err(CallFailure::new("bad_params", "The parameter topics is a list."));
        };
        let mut topics = Vec::new();
        for word in wanted {
            let topic: Topic = serde_json::from_value(word.clone()).unwrap_or(Topic::Unknown);
            if topic == Topic::Unknown {
                return Err(CallFailure::new("bad_params", "A topic of this list does not exist."));
            }
            if !page.topics().contains(&topic) {
                self.dropped.fetch_add(1, Ordering::SeqCst);
                return Err(CallFailure::dropped(page));
            }
            topics.push(topic);
        }
        // The forwarder keeps the one subscription of all the topics of the page (made with its own `hello`). A page may
        // ask for fewer topics; the list that comes back is the list that it asked for, and it filters the stream itself.
        Ok(json!({ "topics": topics }))
    }

    /// The live link of a page, made now when there is none.
    fn link(&self, page: Page) -> Result<Arc<Link>, CallFailure> {
        if let Some(link) = self.inner.lock().expect("inner lock").links.get(&page) {
            if link.is_alive() {
                return Ok(link.clone());
            }
        }
        self.connect_page(page)
    }

    fn connect_page(&self, page: Page) -> Result<Arc<Link>, CallFailure> {
        let _one = self.connecting.lock().expect("connecting lock");
        // Another thread may have connected while this one waited.
        if let Some(link) = self.inner.lock().expect("inner lock").links.get(&page) {
            if link.is_alive() {
                return Ok(link.clone());
            }
        }
        match self.open(page) {
            Ok(link) => {
                let mut inner = self.inner.lock().expect("inner lock");
                if inner.stopped {
                    return Err(CallFailure::not_running());
                }
                inner.links.insert(page, link.clone());
                drop(inner);
                self.set_state(page, DoorState::Running);
                Ok(link)
            }
            Err(failure) => {
                self.inner.lock().expect("inner lock").links.remove(&page);
                self.set_state(page, DoorState::NotRunning);
                Err(failure)
            }
        }
    }

    fn open(&self, page: Page) -> Result<Arc<Link>, CallFailure> {
        let pipe = match pulse_door_client::connect_any(&self.address, Duration::ZERO) {
            Ok(p) => p,
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => return Err(CallFailure::not_running()),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                return Err(CallFailure::new("refused", "The program on the door is not the Pulse service of this user."));
            }
            Err(e) => return Err(CallFailure::io(&format!("the door could not be opened: {}", e.kind()))),
        };
        let io_fail = |e: io::Error| CallFailure::io(&format!("the door could not be used: {}", e.kind()));
        let mut reader = pipe.reader().map_err(io_fail)?;
        let mut writer = pipe.writer().map_err(io_fail)?;
        reader.set_read_timeout(Some(HANDSHAKE_TIMEOUT)).map_err(io_fail)?;
        let hello = handshake_call(
            &mut reader,
            &mut writer,
            1,
            "hello",
            json!({ "door_version": DOOR_VERSION, "client": page.client_kind(), "client_version": CLIENT_VERSION }),
        )?;
        handshake_call(&mut reader, &mut writer, 2, "events.subscribe", json!({ "topics": page.topics() }))?;
        reader.set_read_timeout(None).map_err(io_fail)?;
        let alive = Arc::new(AtomicBool::new(true));
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let link = Arc::new(Link {
            writer: Mutex::new(writer),
            pending: pending.clone(),
            next_id: AtomicI64::new(3),
            alive: alive.clone(),
            hello,
            #[cfg(feature = "selftest")]
            sent: Mutex::new(vec!["hello".to_string(), "events.subscribe".to_string()]),
        });
        let sink = self.sink.clone();
        let me = self.me.clone();
        std::thread::spawn(move || read_loop(reader, page, sink, ReaderEnd { alive, pending }, me));
        Ok(link)
    }

    /// A connection ended. If it is still the link of the page, the page has no link and the service is "not running".
    fn link_ended(&self, page: Page, alive: &Arc<AtomicBool>) {
        let removed = {
            let mut inner = self.inner.lock().expect("inner lock");
            if inner.links.get(&page).is_some_and(|l| Arc::ptr_eq(&l.alive, alive)) {
                inner.links.remove(&page);
                true
            } else {
                false
            }
        };
        if removed {
            self.set_state(page, DoorState::NotRunning);
        }
        // The lock was taken after `alive` became false, so the supervisor is either not yet checking or already waiting.
        drop(self.inner.lock().expect("inner lock"));
        self.wake.notify_all();
    }

    fn set_state(&self, page: Page, state: DoorState) {
        let changed = {
            let mut inner = self.inner.lock().expect("inner lock");
            inner.last_state.insert(page, state) != Some(state)
        };
        if changed {
            self.sink.state(page, state);
        }
    }

    fn supervise(self: Arc<Self>) {
        loop {
            let (attached, stopped) = {
                let inner = self.inner.lock().expect("inner lock");
                (inner.attached.iter().copied().collect::<Vec<_>>(), inner.stopped)
            };
            if stopped {
                return;
            }
            for page in attached {
                let live = self.inner.lock().expect("inner lock").links.get(&page).is_some_and(|l| l.is_alive());
                if !live {
                    // The state is set by the connect; a refused or missing service gives `NotRunning` at once.
                    let _ = self.connect_page(page);
                }
            }
            let inner = self.inner.lock().expect("inner lock");
            if inner.stopped {
                return;
            }
            let all_live = inner.attached.iter().all(|p| inner.links.get(p).is_some_and(|l| l.is_alive()));
            if all_live {
                // Nothing to do until a link closes (the reader thread wakes this) or a page is attached.
                let _guard = self.wake.wait(inner).expect("wake wait");
            } else {
                let _guard = self.wake.wait_timeout(inner, RETRY_EVERY).expect("wake wait");
            }
        }
    }
}

/// What the reader thread changes when its connection ends.
struct ReaderEnd {
    alive: Arc<AtomicBool>,
    pending: Pending,
}

fn read_loop(mut reader: PipeReader, page: Page, sink: Arc<dyn Sink>, end: ReaderEnd, forwarder: Weak<Forwarder>) {
    loop {
        let line = match reader.read_line() {
            Ok(Some(l)) => l,
            Ok(None) | Err(_) => break,
        };
        let Ok(value) = serde_json::from_str::<Value>(&line) else { continue };
        if let Some(id) = value.get("id").and_then(Value::as_i64) {
            let waiter = end.pending.lock().expect("pending lock").remove(&id);
            if let Some(tx) = waiter {
                let result = match value.get("error") {
                    Some(error) => Err(CallFailure::from_door(error)),
                    None => value.get("result").cloned().ok_or_else(|| CallFailure::io("the answer has no result")),
                };
                let _ = tx.send(result);
            }
        } else if let Some(method) = value.get("method").and_then(Value::as_str) {
            let params = value.get("params").cloned().unwrap_or(Value::Null);
            sink.event(page, method, &params);
        }
    }
    end.alive.store(false, Ordering::SeqCst);
    let waiting: Vec<_> = end.pending.lock().expect("pending lock").drain().collect();
    for (_, tx) in waiting {
        let _ = tx.send(Err(CallFailure::io("Pulse closed the connection")));
    }
    if let Some(f) = forwarder.upgrade() {
        f.link_ended(page, &end.alive);
    }
}
