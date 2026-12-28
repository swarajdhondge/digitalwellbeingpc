//! The helper side of the door (`spec/door.md` section E.6): how the calls of the helper are written, and how a line
//! from the service is read. No I/O here.

use pulse_sys::{FrontApp, SessionKind, SoundSample};
use pulse_types::envelope::{Id, JsonRpc, Notification, Request};
use pulse_types::helper::*;
use pulse_types::model::{ClientKind, Stamp};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// One line to send: the JSON of a request and a line feed.
pub fn request_line<P: Serialize>(id: i64, method: &str, params: &P) -> String {
    let req = Request { jsonrpc: JsonRpc, id: Id::Num(id), method: method.to_string(), params };
    let mut line = serde_json::to_string(&req).expect("a door request always serialises");
    line.push('\n');
    line
}

pub fn hello_params(version: &str) -> pulse_types::session::HelloParams {
    pulse_types::session::HelloParams {
        door_version: pulse_types::DOOR_VERSION,
        client: ClientKind::Helper,
        client_version: version.to_string(),
    }
}

/// What the service sent: an answer to one of our calls, or a command.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Answer { id: i64, error: Option<AnswerError> },
    Command(Command),
    /// A notification that the helper does not use (for example `helper.missing`), or a line that is no message.
    Ignored(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerError {
    pub code: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    WatchIdle(DoWatchIdle),
    OsFocusWatch(DoOsFocusWatch),
    SiteWatch(DoSiteWatch),
    Poll(DoPoll),
    ShowAlert(DoShowAlert),
    ClearAlert(DoClearAlert),
    PlaySound(DoPlaySound),
    MinimizeApp(DoMinimizeApp),
    CloseApp(DoCloseApp),
    TrayState(DoTrayState),
    ScreenAction(DoScreenAction),
}

impl Command {
    /// The number that the service gave this command. `do.poll` has one too (it gets no `sys.command_result`).
    pub fn command_id(&self) -> u64 {
        match self {
            Command::WatchIdle(c) => c.command_id,
            Command::OsFocusWatch(c) => c.command_id,
            Command::SiteWatch(c) => c.command_id,
            Command::Poll(c) => c.command_id,
            Command::ShowAlert(c) => c.command_id,
            Command::ClearAlert(c) => c.command_id,
            Command::PlaySound(c) => c.command_id,
            Command::MinimizeApp(c) => c.command_id,
            Command::CloseApp(c) => c.command_id,
            Command::TrayState(c) => c.command_id,
            Command::ScreenAction(c) => c.command_id,
        }
    }
}

fn params_of<T: DeserializeOwned>(v: &Value) -> Result<T, String> {
    serde_json::from_value(v.get("params").cloned().unwrap_or(Value::Null)).map_err(|e| e.to_string())
}

/// Read one line from the service. A line that is not JSON gives `Err` (the caller logs it, without the line:
/// a command may hold an app name, and the door never logs those).
pub fn parse_incoming(line: &str) -> Result<Incoming, String> {
    let v: Value = serde_json::from_str(line).map_err(|e| format!("the service sent a line that is not JSON: {e}"))?;
    if let Some(method) = v.get("method").and_then(Value::as_str) {
        let command = match method {
            "do.watch_idle" => Command::WatchIdle(params_of(&v)?),
            "do.os_focus_watch" => Command::OsFocusWatch(params_of(&v)?),
            "do.site_watch" => Command::SiteWatch(params_of(&v)?),
            "do.poll" => Command::Poll(params_of(&v)?),
            "do.show_alert" => Command::ShowAlert(params_of(&v)?),
            "do.clear_alert" => Command::ClearAlert(params_of(&v)?),
            "do.play_sound" => Command::PlaySound(params_of(&v)?),
            "do.minimize_app" => Command::MinimizeApp(params_of(&v)?),
            "do.close_app" => Command::CloseApp(params_of(&v)?),
            "do.tray_state" => Command::TrayState(params_of(&v)?),
            "do.screen_action" => Command::ScreenAction(params_of(&v)?),
            other => return Ok(Incoming::Ignored(other.to_string())),
        };
        return Ok(Incoming::Command(command));
    }
    if let Some(id) = v.get("id").and_then(Value::as_i64) {
        let error = v.get("error").map(|e| AnswerError {
            code: e.get("code").and_then(Value::as_i64).unwrap_or(0),
            name: e.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
        });
        return Ok(Incoming::Answer { id, error });
    }
    Ok(Incoming::Ignored(String::new()))
}

// ---- the calls of the helper -----------------------------------------------------------------------------------

pub fn front_report(front: &FrontApp) -> Option<FrontAppReport> {
    match front {
        FrontApp::Nothing => None,
        FrontApp::App { app, name, fullscreen, path } => {
            Some(FrontAppReport { app: app.clone(), name: name.clone(), path: path.clone(), fullscreen: *fullscreen })
        }
    }
}

pub fn session_params(kind: &SessionKind, at: Stamp, mono_ms: u64) -> SysSessionParams {
    let (event, delta) = match kind {
        SessionKind::Locked => (SessionEvent::Lock, None),
        SessionKind::Unlocked => (SessionEvent::Unlock, None),
        SessionKind::GoingToSleep => (SessionEvent::Sleep, None),
        SessionKind::WokeUp => (SessionEvent::Wake, None),
        SessionKind::SigningOut => (SessionEvent::SignOut, None),
        SessionKind::ClockChanged { delta_ms } => (SessionEvent::ClockChange, *delta_ms),
        SessionKind::TimeZoneChanged => (SessionEvent::ZoneChange, None),
        SessionKind::RemoteConnected => (SessionEvent::RemoteConnect, None),
        SessionKind::RemoteDisconnected => (SessionEvent::RemoteDisconnect, None),
    };
    SysSessionParams { event, at, mono_ms, clock_delta_ms: delta }
}

pub fn sound_params(s: &SoundSample, at: Stamp, mono_ms: u64) -> SysSoundParams {
    SysSoundParams {
        level: s.level,
        playing: s.playing,
        device_name: s.device_name.clone(),
        device_kind: s.device_kind,
        playing_apps: s.playing_apps.clone(),
        at,
        mono_ms,
    }
}

pub fn notification_line<P: Serialize>(method: &str, params: &P) -> String {
    let n = Notification { jsonrpc: JsonRpc, method: method.to_string(), params };
    let mut line = serde_json::to_string(&n).expect("a notification always serialises");
    line.push('\n');
    line
}
