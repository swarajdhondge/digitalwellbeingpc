//! The forwarder against a scripted service. The service is a Unix socket in this process that writes down
//! every line it gets. The tests prove what the card says: a call that is not on the list of the page never reaches the
//! door, the forwarder makes `hello` itself with the client kind of the page, and the events come as one stream.
//! (Windows runs the same proof in the real web view: the test script.)
#![cfg(unix)]

use pulse_shell::forwarder::{DoorState, Forwarder, Page, Sink};
use pulse_shell::window_state::WindowState;
use pulse_types::registry::{CALLS, forwarder_allows};
use pulse_types::session::{CallClass, Topic};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

static COUNTER: AtomicU32 = AtomicU32::new(0);

fn socket_path(tag: &str) -> PathBuf {
    // A short path: a socket path is at most 104 bytes on macOS.
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    std::env::temp_dir().join(format!("ps-{}-{tag}{n}.sock", std::process::id()))
}

/// What the scripted service has seen.
#[derive(Default)]
struct Seen {
    /// Every call name, in order, with the client kind of a `hello`.
    methods: Vec<String>,
    hello_clients: Vec<String>,
    subscribed: Vec<Vec<String>>,
    window_state: String,
    connections: Vec<Arc<Mutex<UnixStream>>>,
}

struct Service {
    path: PathBuf,
    seen: Arc<Mutex<Seen>>,
}

impl Service {
    fn start(tag: &str) -> Service {
        let path = socket_path(tag);
        let _ = std::fs::remove_file(&path);
        let seen = Arc::new(Mutex::new(Seen::default()));
        let listener = UnixListener::bind(&path).expect("bind");
        let s2 = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { break };
                let s3 = s2.clone();
                s2.lock().unwrap().connections.push(Arc::new(Mutex::new(stream.try_clone().unwrap())));
                std::thread::spawn(move || serve(stream, s3));
            }
        });
        Service { path, seen }
    }

    fn address(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    fn methods(&self) -> Vec<String> {
        self.seen.lock().unwrap().methods.clone()
    }

    /// Send an event to every connection.
    fn push(&self, method: &str, params: Value) {
        let line = format!("{}\n", json!({ "jsonrpc": "2.0", "method": method, "params": params }));
        for c in &self.seen.lock().unwrap().connections {
            let _ = c.lock().unwrap().write_all(line.as_bytes());
        }
    }

    /// Close every connection, as a service that stops does.
    fn drop_connections(&self) {
        for c in self.seen.lock().unwrap().connections.drain(..) {
            let _ = c.lock().unwrap().shutdown(std::net::Shutdown::Both);
        }
    }
}

fn serve(stream: UnixStream, seen: Arc<Mutex<Seen>>) {
    let mut writer = stream.try_clone().unwrap();
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        let v: Value = serde_json::from_str(&line).unwrap();
        let method = v["method"].as_str().unwrap().to_string();
        let id = v["id"].clone();
        let params = v["params"].clone();
        let result = {
            let mut s = seen.lock().unwrap();
            s.methods.push(method.clone());
            match method.as_str() {
                "hello" => {
                    s.hello_clients.push(params["client"].as_str().unwrap_or("").to_string());
                    json!({ "door_version": 1, "service_version": "3.0.0", "run_mode": "user",
                            "caller": { "kind": "os_user", "user": "u", "admin": false } })
                }
                "events.subscribe" => {
                    let topics: Vec<String> = params["topics"].as_array().unwrap().iter().map(|t| t.as_str().unwrap().to_string()).collect();
                    s.subscribed.push(topics);
                    json!({ "topics": params["topics"] })
                }
                "settings.get" => json!({ "theme": "dark", "window_state": s.window_state }),
                "settings.set" => {
                    if let Some(w) = params["window_state"].as_str() {
                        s.window_state = w.to_string();
                    }
                    json!({ "window_state": s.window_state })
                }
                _ => json!({}),
            }
        };
        let answer = format!("{}\n", json!({ "jsonrpc": "2.0", "id": id, "result": result }));
        if writer.write_all(answer.as_bytes()).is_err() {
            break;
        }
    }
}

#[derive(Default)]
struct Record {
    events: Mutex<Vec<(Page, String, Value)>>,
    states: Mutex<Vec<(Page, DoorState)>>,
}

impl Sink for Record {
    fn event(&self, page: Page, method: &str, params: &Value) {
        self.events.lock().unwrap().push((page, method.to_string(), params.clone()));
    }
    fn state(&self, page: Page, state: DoorState) {
        self.states.lock().unwrap().push((page, state));
    }
}

fn forwarder(address: String) -> (Arc<Forwarder>, Arc<Record>) {
    let record = Arc::new(Record::default());
    (Forwarder::new(address, record.clone()), record)
}

fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while Instant::now() < end {
        if ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("waited 5 s for: {what}");
}

#[test]
fn the_forwarder_says_hello_with_the_client_kind_of_the_page() {
    let svc = Service::start("hello");
    let (fw, _) = forwarder(svc.address());
    fw.call(Page::Main, "status.get", None).unwrap();
    fw.call(Page::Box, "status.get", None).unwrap();
    assert_eq!(svc.seen.lock().unwrap().hello_clients, ["screen", "dashboard"]);
}

#[test]
fn a_page_cannot_choose_its_client_kind() {
    let svc = Service::start("kind");
    let (fw, _) = forwarder(svc.address());
    // The page says "tray". It gets the answer of the forwarder's own hello, and nothing more is sent to the door.
    let answer = fw.call(Page::Main, "hello", Some(json!({ "door_version": 1, "client": "tray", "client_version": "9" }))).unwrap();
    assert_eq!(answer["caller"]["kind"], "os_user");
    fw.call(Page::Main, "hello", Some(json!({ "client": "cli" }))).unwrap();
    assert_eq!(svc.seen.lock().unwrap().hello_clients, ["screen"], "one hello, made by the forwarder");
    assert_eq!(svc.methods(), ["hello", "events.subscribe"]);
}

#[test]
fn the_box_drops_every_call_that_is_not_a_read_call() {
    let svc = Service::start("box");
    let (fw, _) = forwarder(svc.address());
    let mut tried = 0;
    for call in CALLS {
        if matches!(call.class, CallClass::Change | CallClass::Confirm | CallClass::Admin | CallClass::Helper) {
            let err = fw.call(Page::Box, call.name, Some(json!({}))).unwrap_err();
            assert_eq!(err.name, "not_allowed", "{}", call.name);
            tried += 1;
        }
    }
    assert!(tried > 20, "the door has many change calls (tried {tried})");
    assert_eq!(fw.call(Page::Box, "files.read", None).unwrap_err().name, "not_allowed");
    // The service saw only the hello and the subscription of the box (made when the first call needed the door; a
    // dropped call does not even open the door), and the forwarder counted every drop.
    assert_eq!(svc.methods(), Vec::<String>::new(), "a dropped call never reaches the door, and opens no connection");
    assert_eq!(fw.dropped_calls(), tried + 1);
    // A read call passes, and the door then has only the handshake and that call.
    fw.call(Page::Box, "usage.today", None).unwrap();
    assert_eq!(svc.methods(), ["hello", "events.subscribe", "usage.today"]);
}

#[test]
fn the_main_screen_list_is_the_list_of_the_registry() {
    let svc = Service::start("main");
    let (fw, _) = forwarder(svc.address());
    for call in CALLS {
        let params = if call.name == "events.subscribe" { json!({ "topics": [] }) } else { json!({}) };
        let result = fw.call(Page::Main, call.name, Some(params));
        let allowed = forwarder_allows(pulse_types::registry::ForwarderProfile::MainScreen, call.name);
        match (&result, allowed) {
            (Ok(_), true) => {}
            (Err(e), false) => assert_eq!(e.name, "not_allowed", "{}", call.name),
            _ => panic!("{}: allowed {allowed}, result {result:?}", call.name),
        }
        // The calls of the helper and the admin calls are never on the main list.
        if matches!(call.class, CallClass::Helper | CallClass::Admin) {
            assert!(!allowed, "{}", call.name);
        }
    }
    // A change call of the main screen goes through.
    assert!(svc.methods().contains(&"settings.set".to_string()));
    assert!(!svc.methods().contains(&"service.stop".to_string()));
    assert!(!svc.methods().iter().any(|m| m.starts_with("sys.") || m == "helper.hello"));
}

#[test]
fn the_box_may_not_subscribe_to_the_events_of_the_main_screen() {
    let svc = Service::start("topics");
    let (fw, _) = forwarder(svc.address());
    // The main screen connects first, so its subscription is the first the service sees.
    fw.call(Page::Main, "status.get", None).unwrap();
    let err = fw.call(Page::Box, "events.subscribe", Some(json!({ "topics": ["confirm.requested"] }))).unwrap_err();
    assert_eq!(err.name, "not_allowed");
    assert!(fw.call(Page::Box, "events.subscribe", Some(json!({ "topics": ["usage.changed"] }))).is_ok());
    let subscribed = svc.seen.lock().unwrap().subscribed.clone();
    // The main screen subscribed to every topic, the box to every topic but seven (door E.7).
    assert_eq!(subscribed[0].len(), Topic::ALL.len());
    assert_eq!(subscribed[1].len(), Topic::ALL.len() - 7);
    for forbidden in ["confirm.requested", "confirm.closed", "import.progress", "service.stopping", "helper.missing", "helper.back", "link.changed"] {
        assert!(!subscribed[1].iter().any(|t| t == forbidden), "{forbidden}");
        assert!(subscribed[0].iter().any(|t| t == forbidden), "{forbidden}");
    }
}

#[test]
fn the_events_come_as_one_stream_for_each_page() {
    let svc = Service::start("events");
    let (fw, record) = forwarder(svc.address());
    fw.call(Page::Main, "status.get", None).unwrap();
    svc.push("usage.changed", json!({ "day": "2026-12-14" }));
    wait_until("the event", || !record.events.lock().unwrap().is_empty());
    let events = record.events.lock().unwrap().clone();
    assert_eq!(events, vec![(Page::Main, "usage.changed".to_string(), json!({ "day": "2026-12-14" }))]);
}

#[test]
fn without_the_service_a_call_says_not_running_at_once_and_the_state_follows_the_service() {
    let path = socket_path("down");
    let (fw, record) = forwarder(path.to_string_lossy().into_owned());
    fw.start();
    fw.attach(Page::Main);
    let started = Instant::now();
    let err = fw.call(Page::Main, "status.get", None).unwrap_err();
    assert_eq!(err.name, "not_running");
    assert!(started.elapsed() < Duration::from_millis(500), "{:?}", started.elapsed());
    assert_eq!(fw.state(Page::Main), (DoorState::NotRunning, true));
    wait_until("the first state", || !record.states.lock().unwrap().is_empty());
    assert_eq!(record.states.lock().unwrap()[0], (Page::Main, DoorState::NotRunning));

    // The service starts: the supervisor connects by itself and the page learns it.
    let listener_path = path.clone();
    let svc = Service { path: listener_path, seen: Arc::new(Mutex::new(Seen::default())) };
    let listener = UnixListener::bind(&svc.path).unwrap();
    let seen = svc.seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { break };
            let s3 = seen.clone();
            seen.lock().unwrap().connections.push(Arc::new(Mutex::new(stream.try_clone().unwrap())));
            std::thread::spawn(move || serve(stream, s3));
        }
    });
    wait_until("the state running", || fw.state(Page::Main).0 == DoorState::Running);
    assert_eq!(record.states.lock().unwrap().last().unwrap(), &(Page::Main, DoorState::Running));

    // The service stops: its socket is gone and its connections close, so the state goes back and stays.
    std::fs::remove_file(&path).unwrap();
    svc.drop_connections();
    wait_until("the state not running", || fw.state(Page::Main).0 == DoorState::NotRunning);
    wait_until("the event of the state", || record.states.lock().unwrap().last().map(|s| s.1) == Some(DoorState::NotRunning));
    fw.stop();
}

#[test]
fn after_the_service_closes_the_door_the_next_call_connects_again() {
    let svc = Service::start("gone");
    let (fw, _) = forwarder(svc.address());
    fw.call(Page::Main, "status.get", None).unwrap();
    svc.drop_connections();
    wait_until("the link ends", || fw.state(Page::Main).0 == DoorState::NotRunning);
    // The scripted service still accepts, so the next call opens a new connection and says hello again.
    fw.call(Page::Main, "status.get", None).unwrap();
    assert_eq!(svc.seen.lock().unwrap().hello_clients, ["screen", "screen"]);
    assert_eq!(fw.state(Page::Main).0, DoorState::Running);
}

/// Rows 199 and 200 through the door: the shell saves the state with `settings.set` and reads it with `settings.get`.
#[test]
fn the_window_state_goes_through_settings_set_and_settings_get() {
    let svc = Service::start("state");
    let (fw, _) = forwarder(svc.address());
    let state = WindowState { left: 30, top: 40, width: 1000, height: 700, maximized: true };
    fw.call(Page::Main, "settings.set", Some(json!({ "window_state": state.to_text() }))).unwrap();
    let got = fw.call(Page::Main, "settings.get", None).unwrap();
    assert_eq!(WindowState::from_text(got["window_state"].as_str().unwrap()), Some(state));
}

#[test]
fn a_parameter_that_is_not_an_object_is_refused_here() {
    let svc = Service::start("params");
    let (fw, _) = forwarder(svc.address());
    let err = fw.call(Page::Main, "settings.set", Some(json!([1, 2]))).unwrap_err();
    assert_eq!(err.name, "bad_params");
    assert_eq!(svc.methods(), Vec::<String>::new());
}
