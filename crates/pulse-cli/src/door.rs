//! The command line as a client of the door. A [`Backend`] gives the commands what they need from the world: where the
//! data folder is, a connection to the service (checked: the server must run as this user), and a way to start the
//! service. The real one is [`RealBackend`]; the tests bring a fake.

use pulse_door_client::{PipeReader, PipeWriter};
use pulse_types::DOOR_VERSION;
use serde_json::{Value, json};
use std::io;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// The version that `pulse version` and `hello` give: the version of the installed package, else `3.0.0` (a development
/// build). The service reads the same file (`pulse_update::version::app_version`), so the two always agree.
pub fn version() -> String {
    pulse_update::version::app_version()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectError {
    /// Nothing answers on the door of this user: Pulse is not running.
    NotRunning,
    /// Something answers, but it is not the Pulse service of this user (door A: a client checks the server).
    Refused(String),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallError {
    /// The door answered with an error: its stable `name` and its plain `message`.
    Door { name: String, message: String },
    /// The door held a change for a person (`needs_confirm`, door E.4). It is not a fault: nothing changed yet. An `mcp`
    /// client gets this for every change call.
    NeedsConfirm { confirm_id: String, summary: String, expires_at: Value, message: String },
    /// The connection broke or the answer was not a message of the door.
    Io(String),
}

impl CallError {
    pub fn is(&self, name: &str) -> bool {
        matches!(self, CallError::Door { name: n, .. } if n == name)
    }

    pub fn text(&self) -> String {
        match self {
            CallError::Door { message, .. } | CallError::NeedsConfirm { message, .. } => message.clone(),
            CallError::Io(s) => s.clone(),
        }
    }
}

/// A connection that has said `hello`.
pub trait Door {
    /// One call. The result is the `result` object of the answer.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, CallError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchError {
    /// The service program is not next to this tool.
    NotFound,
    Failed(String),
}

/// A service that was just started.
pub trait Launched {
    /// Some words when the service ended with a fault before the door answered.
    fn failed(&mut self) -> Option<String>;
}

pub trait Backend {
    /// The data folder of this user (where `status` says the data is, also when Pulse is not running).
    fn data_dir(&self) -> Result<PathBuf, String>;
    /// Open the door and say `hello`. Never starts anything.
    fn connect(&self) -> Result<Box<dyn Door>, ConnectError>;
    /// Start the service, detached. Only `pulse start` calls this.
    fn launch_service(&self) -> Result<Box<dyn Launched>, LaunchError>;
    /// The language setting (`settings.get`, `language`) that the last `connect` read; empty means "follow the system".
    /// `None` when no connection read it.
    fn language_setting(&self) -> Option<String> {
        None
    }
    /// One line that a person types in a terminal, for `pulse confirm` (door E.4: the `cli` confirms only with typed
    /// text). `None` when standard input is not a terminal: a pipe or a script never confirms. The tests bring a script.
    fn typed_answer(&self) -> Option<String> {
        None
    }
    /// The language of the system, a tag such as `de-DE`, or empty. The tests give none, so they run in English.
    fn system_language(&self) -> String {
        String::new()
    }
}

/// One connection of the real door.
pub struct Session {
    reader: PipeReader,
    writer: PipeWriter,
    next_id: i64,
}

impl Door for Session {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, CallError> {
        let id = self.next_id;
        self.next_id += 1;
        let line = format!("{}\n", json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        self.writer.send(&line).map_err(|e| CallError::Io(format!("the message could not be sent: {e}")))?;
        loop {
            let line = match self.reader.read_line() {
                Ok(Some(l)) => l,
                Ok(None) => return Err(CallError::Io("Pulse closed the connection".to_string())),
                Err(e) => return Err(CallError::Io(format!("the answer could not be read: {e}"))),
            };
            let value: Value = serde_json::from_str(&line).map_err(|e| CallError::Io(format!("the answer is not JSON: {e}")))?;
            // Events are notifications (no id): skip them. Only the answer to this call matters.
            if value.get("id").and_then(Value::as_i64) != Some(id) {
                continue;
            }
            if let Some(err) = value.get("error") {
                let name = err.get("name").and_then(Value::as_str).unwrap_or("unknown").to_string();
                let message = err.get("message").and_then(Value::as_str).unwrap_or("").to_string();
                if name == "needs_confirm" {
                    let data = &err["data"];
                    let text = |k: &str| data.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                    return Err(CallError::NeedsConfirm {
                        confirm_id: text("confirm_id"),
                        summary: text("summary"),
                        expires_at: data.get("expires_at").cloned().unwrap_or(Value::Null),
                        message,
                    });
                }
                return Err(CallError::Door { name, message });
            }
            return value.get("result").cloned().ok_or_else(|| CallError::Io("the answer has no result".to_string()));
        }
    }
}

/// Make a session on an open connection and say `hello` (door B).
/// `client` is the client kind (door B). With a `read_timeout`, a read that waits longer than it fails, so a service
/// that hangs cannot hold the caller for ever.
pub fn hello(pipe: &pulse_door_client::Pipe, client: &str, read_timeout: Option<Duration>) -> Result<Session, ConnectError> {
    let io_err = |e: io::Error| ConnectError::Failed(e.to_string());
    let mut reader = pipe.reader().map_err(io_err)?;
    reader.set_read_timeout(read_timeout).map_err(io_err)?;
    let mut session = Session { reader, writer: pipe.writer().map_err(io_err)?, next_id: 1 };
    session
        .call("hello", json!({ "door_version": DOOR_VERSION, "client": client, "client_version": version() }))
        .map_err(|e| ConnectError::Failed(format!("the service did not accept hello: {}", e.text())))?;
    Ok(session)
}

/// The longest wait for the service in one read of an MCP tool call. A debug build reads
/// `PULSE_MCP_READ_TIMEOUT_MS` instead, so a test need not wait 30 s.
pub const MCP_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// The world, for real. `client` is the client kind that `hello` says; `read_timeout` limits each read.
pub struct RealBackend {
    client: &'static str,
    read_timeout: Option<Duration>,
    /// The language setting that the last `connect` read (the command line only).
    language: std::sync::Mutex<Option<String>>,
}

impl RealBackend {
    /// The command line: client kind `cli`, no read limit (`main` has a limit for the whole command).
    pub fn cli() -> RealBackend {
        RealBackend { client: "cli", read_timeout: None, language: std::sync::Mutex::new(None) }
    }

    /// `pulse mcp`: client kind `mcp`, so the door holds every change call for a confirm (door E.4).
    pub fn mcp() -> RealBackend {
        let mut limit = MCP_READ_TIMEOUT;
        if cfg!(debug_assertions) {
            if let Some(ms) = std::env::var("PULSE_MCP_READ_TIMEOUT_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
                limit = Duration::from_millis(ms);
            }
        }
        RealBackend { client: "mcp", read_timeout: Some(limit), language: std::sync::Mutex::new(None) }
    }

    fn address(&self) -> Result<String, String> {
        #[cfg(windows)]
        {
            pulse_door_client::user_pipe_name().map_err(|e| format!("the name of the door could not be made: {e}"))
        }
        #[cfg(unix)]
        {
            Ok(self.data_dir()?.join("pulse3.sock").to_string_lossy().into_owned())
        }
    }
}

impl Backend for RealBackend {
    /// The same rule as the service (`config::data_dir_for_user`): the development switch `PULSE_DATA_DIR` is read in a
    /// development build only.
    fn data_dir(&self) -> Result<PathBuf, String> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        if cfg!(debug_assertions) {
            if let Some(p) = var("PULSE_DATA_DIR") {
                return Ok(PathBuf::from(p));
            }
        }
        let need = |name: &str| var(name).ok_or_else(|| format!("the environment variable {name} is not set"));
        if cfg!(windows) {
            Ok(PathBuf::from(need("LOCALAPPDATA")?).join("Pulse3"))
        } else if cfg!(target_os = "macos") {
            Ok(PathBuf::from(need("HOME")?).join("Library").join("Application Support").join("Pulse"))
        } else {
            match var("XDG_DATA_HOME") {
                Some(x) => Ok(PathBuf::from(x).join("pulse")),
                None => Ok(PathBuf::from(need("HOME")?).join(".local").join("share").join("pulse")),
            }
        }
    }

    fn connect(&self) -> Result<Box<dyn Door>, ConnectError> {
        let address = self.address().map_err(ConnectError::Failed)?;
        match pulse_door_client::connect_any(&address, Duration::ZERO) {
            Ok(pipe) => {
                let mut session = hello(&pipe, self.client, self.read_timeout)?;
                if self.client == "cli" {
                    // The words of the command follow the language setting (checklist row 268). A service that does
                    // not answer this call leaves the system language in force: the command still works.
                    let setting = session.call("settings.get", json!({})).ok().and_then(|v| v["language"].as_str().map(str::to_string));
                    *self.language.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = setting;
                }
                Ok(Box::new(session))
            }
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => Err(ConnectError::NotRunning),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Err(ConnectError::Refused(e.to_string())),
            Err(e) => Err(ConnectError::Failed(e.to_string())),
        }
    }

    fn language_setting(&self) -> Option<String> {
        self.language.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    fn system_language(&self) -> String {
        pulse_texts::system_language()
    }

    fn typed_answer(&self) -> Option<String> {
        use std::io::IsTerminal;
        let stdin = io::stdin();
        if !stdin.is_terminal() {
            return None;
        }
        let mut line = String::new();
        match stdin.read_line(&mut line) {
            Ok(n) if n > 0 => Some(line.trim().to_string()),
            _ => None,
        }
    }

    fn launch_service(&self) -> Result<Box<dyn Launched>, LaunchError> {
        let exe = std::env::current_exe().map_err(|e| LaunchError::Failed(e.to_string()))?;
        let name = if cfg!(windows) { "pulse-service.exe" } else { "pulse-service" };
        let program = exe.parent().map(|d| d.join(name)).filter(|p| p.is_file()).ok_or(LaunchError::NotFound)?;
        // No handle of this console goes to the service: an inherited output pipe stays open while the service runs, so
        // `x=$(pulse start)` would never return (the same lesson as 2.x).
        let mut command = Command::new(program);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Its own process group: a Ctrl+C in this terminal does not stop it.
            command.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // DETACHED_PROCESS | CREATE_NO_WINDOW
            command.creation_flags(0x0000_0008 | 0x0800_0000);
            // `Stdio::null` is not enough: CreateProcess still passes every inheritable handle, the caller's pipe too.
            pulse_update::detach::no_inherit_std_handles();
        }
        let child = command.spawn().map_err(|e| LaunchError::Failed(e.to_string()))?;
        Ok(Box::new(Started(child)))
    }
}

struct Started(Child);

impl Launched for Started {
    fn failed(&mut self) -> Option<String> {
        match self.0.try_wait() {
            // Exit code 3: another service of this user answers on the door (a race). That is not a fault.
            Ok(Some(status)) if status.code() != Some(3) => Some(match status.code() {
                Some(code) => format!("the service ended with code {code}; its log has the reason"),
                None => "the service ended; its log has the reason".to_string(),
            }),
            _ => None,
        }
    }
}
