//! The local web address of developer mode (`spec/door.md` E.7 and E.9 `axum`).
//!
//! A small HTTP server for scripts in any language. It is off by default. It runs only while developer mode is on and the person
//! switched the web address on, and it is part of the service: one thread with its own small runtime. This is the one
//! exception to "the service opens no port": the maintainer decided it.
//!
//! What it does, in this order, for each request. Each check that fails ends the request, and nothing reaches the brain:
//! 1. The `Host` header must be `127.0.0.1:<port>` or `localhost:<port>` (403: DNS rebinding).
//! 2. An `Origin` header, if there is one, must be the same address (403: a web page of another site cannot read).
//! 3. The method must be POST on `/` (405 or 404). No CORS header is ever sent.
//! 4. `Authorization: Bearer <key>`: a missing, wrong or revoked key, or developer mode off, is 401. The key file is read again for
//!    each request, so a revoked key stops at once.
//! 5. The body is one JSON-RPC request, at most 64 KiB (400 or 413).
//! 6. The call must be a read: the class `read` and the three session calls `door.describe`, `status.get`, `capabilities.get`,
//!    and its callers must list `read_key`. Everything else is 405. `developer.set` and `keys.*` are never passed, `hello` is made
//!    here and `events.subscribe` is not served (door E.9).
//!
//! The brain then runs the call as the caller kind `read_key` and the client kind `tool`: a second lock of the same rules.
//! The listening address is `127.0.0.1` only: `start` refuses any other address, and a test reads it.
//! Like the forwarder it writes nothing from a request into a log (door G): only a fixed word and the status code.

use crate::devkeys::DevKeys;
use crate::errors::DoorError;
use crate::log::Logger;
use crate::msg::{ConnId, Msg, NewConn};
use crate::os::Identity;
use crate::transport::Closer;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::Response;
use axum::Router;
use pulse_types::model::CallerKind;
use pulse_types::registry::{find_call, is_developer_call};
use pulse_types::session::CallClass;
use pulse_types::EVENT_BUFFER;
use serde_json::{json, Value};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// The port when the person picks none: from the range that no system program uses by default.
pub const DEFAULT_PORT: u16 = 47821;
/// The largest request body.
const MAX_BODY: usize = 64 * 1024;
/// How long the brain may take for one call.
const CALL_WAIT: Duration = Duration::from_secs(30);
/// The connection numbers of the bridge start high, so they never meet the numbers that the door gives.
const CONN_BASE: u64 = 1 << 62;

struct NoClose;
impl Closer for NoClose {
    fn close(&self) {}
}

/// What the bridge needs from the service.
pub struct BridgeCtx {
    pub data_dir: std::path::PathBuf,
    pub to_brain: Sender<Msg>,
    /// The person of the service (user mode). The bridge connection is this person without admin rights.
    pub identity: Identity,
    pub log: Arc<Logger>,
}

struct Shared {
    ctx: BridgeCtx,
    port: u16,
    next_conn: AtomicU64,
}

/// A running bridge. `stop` (or a drop) closes the address.
pub struct Bridge {
    port: u16,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Bridge {
    /// Open `127.0.0.1:<port>`. The address is bound here, before the thread starts, so a port in use is an error at once.
    pub fn start(ctx: BridgeCtx, port: u16) -> Result<Bridge, String> {
        let std_listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)).map_err(|e| format!("cannot listen on 127.0.0.1:{port}: {e}"))?;
        let local = std_listener.local_addr().map_err(|e| format!("cannot read the listening address: {e}"))?;
        // The one rule of the card: never any address but the loopback one.
        if local.ip() != IpAddr::V4(Ipv4Addr::LOCALHOST) {
            return Err(format!("refused: the web address would listen on {}", local.ip()));
        }
        std_listener.set_nonblocking(true).map_err(|e| format!("cannot set the listener: {e}"))?;
        let port = local.port();
        let shared = Arc::new(Shared { ctx, port, next_conn: AtomicU64::new(CONN_BASE) });
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let log = shared.ctx.log.clone();
        let thread = std::thread::Builder::new()
            .name("pulse-bridge".to_string())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(rt) => rt,
                    Err(e) => {
                        log.error("the local web address could not start its runtime", Some(&e));
                        return;
                    }
                };
                rt.block_on(async move {
                    let listener = match tokio::net::TcpListener::from_std(std_listener) {
                        Ok(l) => l,
                        Err(e) => {
                            log.error("the local web address could not use its listener", Some(&e));
                            return;
                        }
                    };
                    let app = Router::new().fallback(handle).with_state(shared);
                    tokio::select! {
                        r = std::future::IntoFuture::into_future(axum::serve(listener, app)) => {
                            if let Err(e) = r {
                                log.error("the local web address stopped with a fault", Some(&e));
                            }
                        }
                        _ = stop_rx => {}
                    }
                });
                // A call that waits for the brain on a thread of its own must not hold the end.
                rt.shutdown_background();
            })
            .map_err(|e| format!("cannot start the thread of the local web address: {e}"))?;
        Ok(Bridge { port, stop: Some(stop_tx), thread: Some(thread) })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// The address as the person types it.
    pub fn address(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    /// Close the address. The listener is gone when this returns.
    pub fn stop(mut self) {
        self.close();
    }

    fn close(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.close();
    }
}

/// Can a script pass this call? The class `read` and the three session calls that tell about the service. The callers of the call
/// must list `read_key`, and nothing of developer mode ever passes.
pub fn passes(method: &str) -> bool {
    let Some(spec) = find_call(method) else { return false };
    if is_developer_call(method) || !spec.callers.contains(&CallerKind::ReadKey) {
        return false;
    }
    spec.class == CallClass::Read || matches!(method, "door.describe" | "status.get" | "capabilities.get")
}

fn answer(status: StatusCode, body: String) -> Response {
    let mut r = Response::new(Body::from(body));
    *r.status_mut() = status;
    r.headers_mut().insert(header::CONTENT_TYPE, header::HeaderValue::from_static("application/json"));
    r.headers_mut().insert(header::CACHE_CONTROL, header::HeaderValue::from_static("no-store"));
    r
}

/// A refusal of the bridge itself, in the form of the door's errors.
fn refuse(status: StatusCode, reason: &str) -> Response {
    let e = DoorError::not_allowed(reason);
    answer(status, serde_json::to_string(&e.response(None)).unwrap_or_else(|_| "{}".to_string()))
}

fn header_text<'a>(h: &'a HeaderMap, name: header::HeaderName) -> Option<&'a str> {
    h.get(name).and_then(|v| v.to_str().ok())
}

/// The `Host` and the `Origin` checks. Each text is compared in lower case.
fn same_address(host: Option<&str>, origin: Option<&str>, port: u16) -> Result<(), &'static str> {
    let ok_host = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    match host {
        Some(h) if ok_host.iter().any(|a| a.eq_ignore_ascii_case(h)) => {}
        _ => return Err("host"),
    }
    if let Some(o) = origin {
        let ok_origin = [format!("http://127.0.0.1:{port}"), format!("http://localhost:{port}")];
        if !ok_origin.iter().any(|a| a.eq_ignore_ascii_case(o)) {
            return Err("origin");
        }
    }
    Ok(())
}

fn bearer(h: &HeaderMap) -> Option<&str> {
    let v = header_text(h, header::AUTHORIZATION)?;
    let (scheme, key) = v.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && !key.trim().is_empty()).then(|| key.trim())
}

async fn handle(State(sh): State<Arc<Shared>>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    if let Err(why) = same_address(header_text(&parts.headers, header::HOST), header_text(&parts.headers, header::ORIGIN), sh.port) {
        sh.ctx.log.warning(&format!("the local web address refused a request: {why}"));
        return refuse(StatusCode::FORBIDDEN, why);
    }
    if parts.uri.path() != "/" {
        return refuse(StatusCode::NOT_FOUND, "path");
    }
    if parts.method != Method::POST {
        let mut r = refuse(StatusCode::METHOD_NOT_ALLOWED, "method");
        r.headers_mut().insert(header::ALLOW, header::HeaderValue::from_static("POST"));
        return r;
    }
    // The key file is read for each request: a revoked key, or developer mode switched off, stops at once.
    let Some(key) = bearer(&parts.headers) else { return refuse(StatusCode::UNAUTHORIZED, "key") };
    let keys = match DevKeys::load(&sh.ctx.data_dir) {
        Ok(k) => k,
        Err(e) => {
            sh.ctx.log.error(&format!("the local web address could not read the keys: {e}"), None);
            return refuse(StatusCode::UNAUTHORIZED, "key");
        }
    };
    if !keys.verify(key) {
        return refuse(StatusCode::UNAUTHORIZED, "key");
    }
    let bytes = match axum::body::to_bytes(body, MAX_BODY).await {
        Ok(b) => b,
        Err(_) => return refuse(StatusCode::PAYLOAD_TOO_LARGE, "body"),
    };
    let request: Value = match serde_json::from_slice(&bytes) {
        Ok(v) => v,
        Err(_) => return answer(StatusCode::BAD_REQUEST, serde_json::to_string(&DoorError::new(pulse_types::error::ErrorCode::ParseError).response(None)).unwrap_or_default()),
    };
    let method = request.get("method").and_then(Value::as_str).unwrap_or("").to_string();
    let has_id = matches!(request.get("id"), Some(Value::Number(_) | Value::String(_)));
    if !request.is_object() || request.get("jsonrpc").and_then(Value::as_str) != Some("2.0") || method.is_empty() || !has_id {
        return answer(StatusCode::BAD_REQUEST, serde_json::to_string(&DoorError::new(pulse_types::error::ErrorCode::InvalidRequest).response(None)).unwrap_or_default());
    }
    if !passes(&method) {
        sh.ctx.log.info(&format!("the local web address refused a call that is not a read ({})", if find_call(&method).is_some() { method.as_str() } else { "unknown" }));
        return refuse(StatusCode::METHOD_NOT_ALLOWED, "read_only");
    }
    let shared = sh.clone();
    match tokio::task::spawn_blocking(move || call_brain(&shared, &request)).await {
        Ok(Ok(line)) => answer(StatusCode::OK, line),
        Ok(Err(status)) => refuse(status, "service"),
        Err(_) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "service"),
    }
}

/// One call through the brain on a connection of its own: `hello` as client kind `tool`, then the call, then the end.
fn call_brain(sh: &Shared, request: &Value) -> Result<String, StatusCode> {
    let conn: ConnId = sh.next_conn.fetch_add(1, Ordering::SeqCst);
    let (out, rx) = sync_channel::<Vec<u8>>(EVENT_BUFFER);
    let mut who = sh.ctx.identity.clone();
    who.admin = false;
    who.pid = None;
    who.audit_token = None;
    who.impersonation = None;
    let to_brain = &sh.ctx.to_brain;
    if to_brain.send(Msg::Open(NewConn { id: conn, out, closer: Arc::new(NoClose), identity: who, caller: CallerKind::ReadKey, is_helper: Arc::new(std::sync::atomic::AtomicBool::new(false)) })).is_err() {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    }
    struct End<'a>(&'a Sender<Msg>, ConnId);
    impl Drop for End<'_> {
        fn drop(&mut self) {
            let _ = self.0.send(Msg::Closed { conn: self.1 });
        }
    }
    let _end = End(to_brain, conn);
    let send = |v: &Value| to_brain.send(Msg::Line { conn, bytes: serde_json::to_vec(v).unwrap_or_default(), held: None }).map_err(|_| StatusCode::SERVICE_UNAVAILABLE);
    let hello = json!({ "jsonrpc": "2.0", "id": "bridge-hello", "method": "hello", "params": { "door_version": pulse_types::DOOR_VERSION, "client": "tool", "client_version": "bridge" } });
    send(&hello)?;
    let said = rx.recv_timeout(CALL_WAIT).map_err(|_| StatusCode::GATEWAY_TIMEOUT)?;
    if serde_json::from_slice::<Value>(&said).ok().is_none_or(|v| v.get("result").is_none()) {
        return Err(StatusCode::BAD_GATEWAY);
    }
    send(request)?;
    let got = rx.recv_timeout(CALL_WAIT).map_err(|_| StatusCode::GATEWAY_TIMEOUT)?;
    String::from_utf8(got).map(|s| s.trim_end().to_string()).map_err(|_| StatusCode::BAD_GATEWAY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_and_origin_must_be_the_address_itself() {
        assert!(same_address(Some("127.0.0.1:5000"), None, 5000).is_ok());
        assert!(same_address(Some("LOCALHOST:5000"), Some("http://localhost:5000"), 5000).is_ok());
        assert_eq!(same_address(None, None, 5000), Err("host"));
        assert_eq!(same_address(Some("evil.example:5000"), None, 5000), Err("host"));
        assert_eq!(same_address(Some("127.0.0.1:5001"), None, 5000), Err("host"));
        assert_eq!(same_address(Some("127.0.0.1"), None, 5000), Err("host"));
        assert_eq!(same_address(Some("127.0.0.1:5000"), Some("http://evil.example"), 5000), Err("origin"));
        assert_eq!(same_address(Some("127.0.0.1:5000"), Some("null"), 5000), Err("origin"));
    }

    #[test]
    fn only_reads_pass() {
        for ok in ["usage.today", "usage.range", "rules.get", "settings.get", "door.describe", "status.get", "capabilities.get", "alias.list"] {
            assert!(passes(ok), "{ok}");
        }
        for no in ["hello", "events.subscribe", "goal.set", "limit.put", "developer.set", "keys.create", "keys.list", "keys.revoke", "link.start", "service.stop", "confirm.answer", "nope"] {
            assert!(!passes(no), "{no}");
        }
    }

    #[test]
    fn a_bearer_key_is_read_from_the_header() {
        let mut h = HeaderMap::new();
        assert_eq!(bearer(&h), None);
        h.insert(header::AUTHORIZATION, header::HeaderValue::from_static("Bearer pulse_rk_abc"));
        assert_eq!(bearer(&h), Some("pulse_rk_abc"));
        h.insert(header::AUTHORIZATION, header::HeaderValue::from_static("Basic abc"));
        assert_eq!(bearer(&h), None);
        h.insert(header::AUTHORIZATION, header::HeaderValue::from_static("Bearer "));
        assert_eq!(bearer(&h), None);
    }
}
