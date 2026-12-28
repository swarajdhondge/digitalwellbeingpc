//! The ways (carriers) of spec/linking.md section 13: a folder, and the home network. Each way is a small part
//! behind the one trait `Way`. A way moves opaque envelopes and knows nothing of what they mean. The only thing it
//! reads is the envelope header (magic and `to`, spec/linking.md 5.1), to drop what is not for a member of this PC.
//! SSH is a recipe on the help page, not code (13.4). The server way is `server`: it calls the sync server through `pulse-http`.

pub mod folder;
pub mod home;
pub mod net;
pub mod server;

use std::fmt;

/// The id of a member: 16 random bytes (spec/linking.md 2).
pub type MemberId = [u8; 16];
/// The random source of the system. The caller gives it (the service has one); this crate has none of its own.
pub type Rng = fn(&mut [u8]);

/// An envelope is at most 1 MiB (spec/linking.md 5.1, L1).
pub const MAX_ENVELOPE: usize = 1024 * 1024;
/// A meeting blob is at most 64 bytes more than that (13.3).
pub const MAX_BLOB: usize = MAX_ENVELOPE + 64;
const ENV_HEADER: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WayName {
    Folder,
    HomeNetwork,
    Server,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MeetId(pub String);

/// An envelope that came in for a member of this PC. `token` is private to the way: it is what `done` needs.
#[derive(Clone, Debug)]
pub struct Received {
    pub to: MemberId,
    pub env: Vec<u8>,
    pub token: String,
}

#[derive(Debug)]
pub enum WayError {
    /// The way is off (linking off, or no member and no code uses it): nothing is open.
    Off,
    /// The other side cannot be reached now; try the next way.
    Unreachable(String),
    TooBig,
    /// The bytes are not an envelope of this PC's members.
    NotAnEnvelope,
    /// No private network is available to listen on.
    NoPrivateNetwork,
    Io(String),
}

impl fmt::Display for WayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WayError::Off => write!(f, "the way is off"),
            WayError::Unreachable(s) => write!(f, "the other PC cannot be reached: {s}"),
            WayError::TooBig => write!(f, "the envelope is too big"),
            WayError::NotAnEnvelope => write!(f, "these bytes are not an envelope"),
            WayError::NoPrivateNetwork => write!(f, "no private network to listen on"),
            WayError::Io(s) => write!(f, "io error: {s}"),
        }
    }
}

impl std::error::Error for WayError {}

impl From<std::io::Error> for WayError {
    fn from(e: std::io::Error) -> Self {
        WayError::Io(e.to_string())
    }
}

/// The one interface of a way (spec/linking.md 13.1).
pub trait Way {
    fn name(&self) -> WayName;
    /// Fast enough for `live` notes and `control`.
    fn live(&self) -> bool;
    fn send(&mut self, to: MemberId, env: &[u8]) -> Result<(), WayError>;
    /// Envelopes for members of this PC.
    fn take(&mut self) -> Result<Vec<Received>, WayError>;
    /// After apply and commit: delete the file or forget the frame.
    fn done(&mut self, r: &Received) -> Result<(), WayError>;
    /// The envelope could not be opened. After 3 tries the way moves it aside (13.2).
    fn failed(&mut self, r: &Received) -> Result<(), WayError>;
    fn meet_open(&mut self) -> Result<MeetId, WayError>;
    fn meet_find(&mut self) -> Result<Vec<MeetId>, WayError>;
    fn meet_send(&mut self, m: &MeetId, blob: &[u8]) -> Result<(), WayError>;
    fn meet_take(&mut self, m: &MeetId) -> Result<Vec<Vec<u8>>, WayError>;
    fn meet_close(&mut self, m: &MeetId);
}

/// The recipient of an envelope, read from its header. `None` when the bytes are not an envelope (spec 5.1).
pub fn envelope_to(env: &[u8]) -> Option<MemberId> {
    if env.len() < ENV_HEADER || env.len() > MAX_ENVELOPE || &env[0..4] != b"PLK1" {
        return None;
    }
    let mut to = [0u8; 16];
    to.copy_from_slice(&env[6..22]);
    Some(to)
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn random_hex(rng: Rng, bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    rng(&mut b);
    hex(&b)
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::sync::atomic::{AtomicU64, Ordering};
    static C: AtomicU64 = AtomicU64::new(1);
    /// A test random source: unique, not secret.
    pub fn rng(buf: &mut [u8]) {
        let mut x = C.fetch_add(1, Ordering::SeqCst).wrapping_mul(0x9E3779B97F4A7C15) ^ 0xD1B54A32D192ED03;
        for b in buf.iter_mut() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = (x >> 24) as u8;
        }
    }
    pub fn env(to: [u8; 16], size: usize, fill: u8) -> Vec<u8> {
        let mut e = vec![fill; size];
        e[0..4].copy_from_slice(b"PLK1");
        e[6..22].copy_from_slice(&to);
        e
    }
    pub fn tmpdir(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("pulse-link-ways-{}-{}-{}", name, std::process::id(), C.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(&p).unwrap();
        p
    }
}
