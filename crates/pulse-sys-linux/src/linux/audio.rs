//! Sound through the PulseAudio protocol (`spec/system-part.md` 2.7). PipeWire (Ubuntu, Fedora and Debian) answers the same
//! protocol through `pipewire-pulse`. The `pulseaudio` crate speaks the protocol in plain Rust, so no sound library is linked
//! and no `-dev` package is needed. Nothing here plays a sound or changes a setting: it only reads the default output and the
//! list of playback streams.
//!
//! One reading opens a new connection (a reading comes every 10 s), so a restart of the sound server never leaves a dead
//! connection behind. All reads run on one worker thread, so a slow server never blocks the helper. The rules that turn the
//! facts into a sample are in `crate::sound`.

use super::queue::Shared;
use crate::sound::{InputFacts, PortKind, SinkFacts, app_from_props, sample_from_facts};
use pulse_sys::{SoundSample, SysEventKind, SysItem};
use pulseaudio::protocol::{self, Command, CommandReply, Prop, Props, Volume, port_info::PortType};
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

/// A sound server that does not answer in this time is treated as not there for this reading.
const IO_TIMEOUT: Duration = Duration::from_secs(3);

/// The default output and every playback stream, as read once.
#[derive(Debug, Clone, PartialEq)]
pub struct Detail {
    pub sink: SinkFacts,
    pub inputs: Vec<InputFacts>,
}

struct Conn {
    sock: BufReader<UnixStream>,
    version: u16,
    seq: u32,
}

impl Conn {
    fn open() -> Result<Conn, String> {
        let path = pulseaudio::socket_path_from_env()
            .ok_or_else(|| "no PulseAudio or PipeWire sound server answers for this user".to_string())?;
        let stream = UnixStream::connect(&path).map_err(|e| format!("cannot connect to the sound server at {}: {e}", path.display()))?;
        stream.set_read_timeout(Some(IO_TIMEOUT)).map_err(|e| format!("cannot set the read time limit: {e}"))?;
        stream.set_write_timeout(Some(IO_TIMEOUT)).map_err(|e| format!("cannot set the write time limit: {e}"))?;
        let mut conn = Conn { sock: BufReader::new(stream), version: protocol::MAX_VERSION, seq: 0 };
        // The cookie is optional: the PipeWire socket of the user lets the user in without it.
        let cookie = pulseaudio::cookie_path_from_env().and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
        let auth: protocol::AuthReply = conn.call(
            "the sound server login",
            &Command::Auth(protocol::AuthParams { version: protocol::MAX_VERSION, supports_shm: false, supports_memfd: false, cookie }),
        )?;
        conn.version = protocol::MAX_VERSION.min(auth.version);
        let mut props = Props::new();
        props.set(Prop::ApplicationName, c"Pulse");
        let _: protocol::SetClientNameReply = conn.call("the sound server client name", &Command::SetClientName(props))?;
        Ok(conn)
    }

    fn call<T: CommandReply>(&mut self, what: &str, command: &Command) -> Result<T, String> {
        let seq = self.seq;
        self.seq += 1;
        protocol::write_command_message(self.sock.get_mut(), seq, command, self.version).map_err(|e| format!("{what}: {e}"))?;
        protocol::read_reply_message::<T>(&mut self.sock, self.version).map(|(_, reply)| reply).map_err(|e| format!("{what}: {e}"))
    }
}

fn prop_text(props: &Props, prop: Prop) -> Option<String> {
    let bytes = props.get(prop)?;
    let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    let text = String::from_utf8_lossy(bytes).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// The loudest channel of a volume, 1.0 at the "100 %" mark of the sound server.
fn level_of(volumes: &protocol::ChannelVolume) -> Option<f32> {
    let loudest = volumes.channels().iter().map(Volume::as_u32).max()?;
    Some(loudest as f32 / Volume::NORM.as_u32() as f32)
}

fn port_kind(port: PortType) -> PortKind {
    match port {
        PortType::Speaker => PortKind::Speaker,
        PortType::Headphones => PortKind::Headphones,
        PortType::Headset => PortKind::Headset,
        _ => PortKind::Other,
    }
}

/// One reading of the sound server. `None`: the server has no output now.
pub fn read_detail() -> Result<Option<Detail>, String> {
    let mut conn = Conn::open()?;
    let server: protocol::ServerInfo = conn.call("the server info", &Command::GetServerInfo)?;
    let sinks: protocol::SinkInfoList = conn.call("the list of outputs", &Command::GetSinkInfoList)?;
    let streams: protocol::SinkInputInfoList = conn.call("the list of playback streams", &Command::GetSinkInputInfoList)?;
    // The default output; when the server names none, the first one.
    let Some(sink) = server.default_sink_name.as_ref().and_then(|n| sinks.iter().find(|s| &s.name == n)).or_else(|| sinks.first()) else {
        return Ok(None);
    };
    let facts = SinkFacts {
        description: sink.description.as_ref().unwrap_or(&sink.name).to_string_lossy().into_owned(),
        port: sink.ports.get(sink.active_port).map_or(PortKind::Other, |p| port_kind(p.port_type)),
        volume: level_of(&sink.cvolume),
        muted: sink.muted,
    };
    let inputs = streams
        .iter()
        .map(|i| InputFacts {
            app: app_from_props(
                prop_text(&i.props, Prop::ApplicationId).as_deref(),
                prop_text(&i.props, Prop::ApplicationProcessBinary).as_deref(),
                prop_text(&i.props, Prop::ApplicationName).as_deref(),
            ),
            name: i.name.to_string_lossy().into_owned(),
            on_default_sink: i.sink_index == sink.index,
            corked: i.corked,
            muted: i.muted,
            volume: level_of(&i.cvolume).unwrap_or(0.0),
        })
        .collect();
    Ok(Some(Detail { sink: facts, inputs }))
}

/// One reading as the core wants it.
pub fn read_sound() -> Result<SoundSample, String> {
    match read_detail()? {
        Some(d) => sample_from_facts(Some(d.sink), &d.inputs),
        None => sample_from_facts(None, &[]),
    }
}

/// What the system gives at start: `Err` when no sound server answers; `Ok(None)` when it has no output; else whether the
/// volume of the output can be read.
pub fn probe() -> Result<Option<bool>, String> {
    Ok(read_detail()?.map(|d| d.sink.volume.is_some()))
}

/// The thread that reads sound. `request` asks for one reading; the answer is a `Sound` event.
pub struct Worker {
    tx: Option<Sender<()>>,
    join: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start(shared: Arc<Shared>) -> Result<Worker, String> {
        let (tx, rx) = mpsc::channel::<()>();
        let join = std::thread::Builder::new()
            .name("pulse-sound".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    // Requests that piled up while a reading ran are one request.
                    while rx.try_recv().is_ok() {}
                    match read_sound() {
                        Ok(sample) => shared.push_now(SysEventKind::Sound(sample)),
                        Err(text) => shared.push_now(SysEventKind::Error { item: SysItem::SoundLevel, text }),
                    }
                }
            })
            .map_err(|e| format!("the sound thread did not start: {e}"))?;
        Ok(Worker { tx: Some(tx), join: Some(join) })
    }

    pub fn request(&self) -> bool {
        self.tx.as_ref().is_some_and(|t| t.send(()).is_ok())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}
