//! The service when the key file is lost (data-format 2.6): the data file exists, both key files are missing or wrong, and
//! Pulse cannot open anything. The service does not exit. It keeps the door and answers the few calls that need no data, so
//! that the screen can say it plainly: `status.get` gives `state` `key_lost`. Every call that needs data answers
//! `data_not_ready`. Nothing is tracked and nothing is written; the data folder is not changed.
//!
//! What the person can do next (a backup, a new file from the old folder, an empty start) is the product text of stage 2 or 5.

use crate::clock::Clock;
use crate::conn::line_of;
use crate::errors::DoorError;
use crate::msg::{ConnId, Ctl, Msg};
use pulse_types::envelope::{Id, Response};
use pulse_types::error::ErrorCode;
use pulse_types::model::{CallerInfo, CallerKind, RunMode, Stamp};
use pulse_types::session::{HelloResult, ServiceState, StatusResult, StopResult};
use pulse_types::DOOR_VERSION;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::Arc;

/// What the service knows without its data file.
pub struct KeyLost {
    pub service_version: String,
    pub run_mode: RunMode,
    pub data_dir: PathBuf,
    pub clock: Arc<dyn Clock>,
    pub offset_min: i32,
}

impl KeyLost {
    fn now(&self) -> Stamp {
        Stamp { utc_ms: self.clock.utc_ms(), offset_min: self.offset_min }
    }

    /// The loop of the thread of the service: it ends at `Ctl::Stop` or `service.stop`.
    pub fn run(self, rx: Receiver<Msg>) {
        let started_at = self.now();
        let mut conns: BTreeMap<ConnId, (SyncSender<Vec<u8>>, bool)> = BTreeMap::new();
        while let Ok(msg) = rx.recv() {
            match msg {
                Msg::Open(c) => {
                    conns.insert(c.id, (c.out, false));
                }
                Msg::Closed { conn } => {
                    conns.remove(&conn);
                }
                Msg::TooLong { conn } => {
                    if let Some((out, _)) = conns.remove(&conn) {
                        let _ = out.try_send(line_of(&serde_json::to_value(DoorError::new(ErrorCode::InvalidRequest).response(None)).unwrap_or(Value::Null)));
                        let _ = out.try_send(Vec::new());
                    }
                }
                Msg::Line { conn, bytes, .. } => {
                    let Some((out, said_hello)) = conns.get_mut(&conn) else { continue };
                    let (reply, stop) = self.answer(&bytes, said_hello, &started_at);
                    if let Some(v) = reply {
                        let _ = out.try_send(line_of(&v));
                    }
                    if stop {
                        break;
                    }
                }
                Msg::Ctl(Ctl::Sync(tx)) => {
                    let _ = tx.send(());
                }
                Msg::Ctl(Ctl::Stop(tx)) => {
                    let _ = tx.send(());
                    break;
                }
                // A helper token, a command, a job: nothing exists to serve them. The reply sender is dropped, so the asker
                // sees that no answer comes.
                Msg::Ctl(_) | Msg::Job(_) => {}
                // Anything else that main adds (an update check, and so on) has nothing to serve here.
                #[allow(unreachable_patterns)]
                _ => {}
            }
        }
    }

    /// The answer to one line, and whether the service stops after it.
    fn answer(&self, bytes: &[u8], said_hello: &mut bool, started_at: &Stamp) -> (Option<Value>, bool) {
        let error = |id: Option<Id>, code: ErrorCode| (Some(serde_json::to_value(DoorError::new(code).response(id)).unwrap_or(Value::Null)), false);
        let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(bytes) else { return error(None, ErrorCode::ParseError) };
        let id: Option<Id> = obj.get("id").and_then(|v| serde_json::from_value(v.clone()).ok());
        let method = obj.get("method").and_then(Value::as_str).unwrap_or("");
        let Some(id) = id else { return (None, false) };
        let ok = |id: Id, result: Value| Some(serde_json::to_value(Response { jsonrpc: pulse_types::envelope::JsonRpc, id, result }).unwrap_or(Value::Null));
        match method {
            "hello" => {
                *said_hello = true;
                let result = HelloResult {
                    door_version: DOOR_VERSION,
                    service_version: self.service_version.clone(),
                    run_mode: self.run_mode,
                    // No Pulse user exists without the data file (`user` is null, door E.1).
                    caller: CallerInfo { kind: CallerKind::OsUser, user: None, admin: false },
                };
                (ok(id, serde_json::to_value(result).unwrap_or(Value::Null)), false)
            }
            _ if !*said_hello => error(Some(id), ErrorCode::HelloRequired),
            "status.get" => {
                let result = StatusResult {
                    state: ServiceState::KeyLost,
                    service_version: self.service_version.clone(),
                    door_version: DOOR_VERSION,
                    run_mode: self.run_mode,
                    data_folder: self.data_dir.display().to_string(),
                    started_at: started_at.clone(),
                    last_saved: None,
                    trackers: Vec::new(),
                    helpers: Vec::new(),
                    family: None,
                    tracking: None,
                };
                (ok(id, serde_json::to_value(result).unwrap_or(Value::Null)), false)
            }
            // The shell asks for its stream with the topics of its page; no event ever comes.
            "events.subscribe" => {
                let topics = obj.get("params").and_then(|p| p.get("topics")).cloned().unwrap_or_else(|| json!([]));
                (ok(id, json!({ "topics": topics })), false)
            }
            "service.stop" => (ok(id, serde_json::to_value(StopResult { saved_at: self.now() }).unwrap_or(Value::Null)), true),
            _ => error(Some(id), ErrorCode::DataNotReady),
        }
    }
}
