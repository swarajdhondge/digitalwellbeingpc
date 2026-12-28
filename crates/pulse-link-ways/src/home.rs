//! The home network way (spec/linking.md 13.3). One TCP port and one UDP port (the same number), only while linking
//! is on and a member or a code needs it, only on a private network, only for members of this PC.
//! This is the exception to "the service opens no door to the internet" that an earlier question approved.

use crate::net::*;
use crate::{MAX_ENVELOPE, MeetId, MemberId, Received, Rng, Way, WayError, WayName, envelope_to, random_hex};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_CONN: usize = 8;
const MAX_CONN_PER_ADDR: usize = 2;
const IDLE: Duration = Duration::from_secs(60);
const BODY_TIMEOUT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(25);

/// A private network that this PC may listen on. The system part (`network_private`, spec/system-part.md 2.13) gives
/// the list: Windows by its network category, macOS and Linux by the network that the person approved.
#[derive(Clone, Copy, Debug)]
pub struct PrivateNet {
    pub ip: IpAddr,
    /// The subnet broadcast address, for the UDP probe (IPv4).
    pub broadcast: Option<Ipv4Addr>,
}

/// The tag of a presence probe (13.3): HMAC-SHA256(`presence`, `n` and the UTC minute) cut to 16 bytes. The sync
/// core owns the secret and the HMAC.
pub trait Presence: Send + Sync {
    fn tag(&self, member: &MemberId, n: &[u8; 16], minute: u64) -> [u8; 16];
}

pub struct HomeConfig {
    pub port: u16,
    pub members: Vec<MemberId>,
    pub label: String,
    pub nets: Vec<PrivateNet>,
    pub presence: Arc<dyn Presence>,
    pub rng: Rng,
    /// Only for tests on a test machine: serve 127.0.0.1. A release build never sets it.
    pub allow_loopback: bool,
}

#[derive(Default)]
struct Shared {
    inbox: VecDeque<Received>,
    meet_any: Vec<Vec<u8>>,
    conns: HashMap<IpAddr, usize>,
    answered: HashSet<[u8; 16]>,
    answered_minute: u64,
}

struct Running {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    tcp: Vec<SocketAddr>,
    udp: Vec<SocketAddr>,
}

pub struct HomeWay {
    cfg: Arc<HomeConfig>,
    shared: Arc<Mutex<Shared>>,
    code_shown: Arc<AtomicBool>,
    run: Option<Running>,
    peers: HashMap<MemberId, SocketAddr>,
    opened: HashSet<String>,
    /// The answer of a UDP meeting probe: who found whom (the meeting id is the address of the offer).
    found: Vec<MeetId>,
}

impl HomeWay {
    pub fn new(cfg: HomeConfig) -> HomeWay {
        HomeWay {
            cfg: Arc::new(cfg),
            shared: Arc::new(Mutex::new(Shared::default())),
            code_shown: Arc::new(AtomicBool::new(false)),
            run: None,
            peers: HashMap::new(),
            opened: HashSet::new(),
            found: Vec::new(),
        }
    }

    /// Opens or closes the ports. Nothing is open unless linking is on and (a member uses this way or a code is
    /// shown). Call it whenever one of the three changes.
    pub fn apply_state(&mut self, linking_on: bool, way_in_use: bool, code_shown: bool) -> Result<(), WayError> {
        self.code_shown.store(code_shown, Ordering::SeqCst);
        if linking_on && (way_in_use || code_shown) {
            if self.run.is_none() {
                self.start()?;
            }
        } else {
            self.stop();
        }
        Ok(())
    }

    /// The ports this way listens on now (empty when off). The system test compares it with the system's list.
    pub fn listening(&self) -> Vec<(SocketAddr, &'static str)> {
        let mut v = Vec::new();
        if let Some(r) = &self.run {
            v.extend(r.tcp.iter().map(|a| (*a, "tcp")));
            v.extend(r.udp.iter().map(|a| (*a, "udp")));
        }
        v
    }

    pub fn set_members(&mut self, members: Vec<MemberId>) {
        // The config is shared with the threads, so a change restarts them if they run.
        let was = self.run.is_some();
        self.stop();
        let c = &self.cfg;
        self.cfg = Arc::new(HomeConfig {
            port: c.port,
            members,
            label: c.label.clone(),
            nets: c.nets.clone(),
            presence: c.presence.clone(),
            rng: c.rng,
            allow_loopback: c.allow_loopback,
        });
        if was {
            if let Err(e) = self.start() {
                eprintln!("pulse-link-ways: cannot listen again after a member change: {e}");
            }
        }
    }

    /// The last address of a member (the sync core keeps it and gives it back here).
    pub fn set_peer(&mut self, m: MemberId, addr: SocketAddr) {
        self.peers.insert(m, addr);
    }

    pub fn peer(&self, m: &MemberId) -> Option<SocketAddr> {
        self.peers.get(m).copied()
    }

    fn usable(&self) -> Vec<PrivateNet> {
        self.cfg
            .nets
            .iter()
            .copied()
            .filter(|n| is_private(n.ip) || (self.cfg.allow_loopback && n.ip.is_loopback()))
            .collect()
    }

    fn start(&mut self) -> Result<(), WayError> {
        let nets = self.usable();
        if nets.is_empty() {
            return Err(WayError::NoPrivateNetwork);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let mut threads = Vec::new();
        let (mut tcp, mut udp) = (Vec::new(), Vec::new());
        for n in nets {
            let l = TcpListener::bind(SocketAddr::new(n.ip, self.cfg.port))?;
            l.set_nonblocking(true)?;
            tcp.push(l.local_addr()?);
            let port = l.local_addr()?.port();
            threads.push(accept_loop(l, self.cfg.clone(), self.shared.clone(), self.code_shown.clone(), stop.clone()));
            // UDP: on macOS and Linux a socket bound to a unicast address does not get broadcast, so those bind the
            // subnet broadcast address. Windows gets broadcast on the unicast bind. If that fails, use the unicast one.
            let want = match (cfg!(windows), n.broadcast) {
                (false, Some(b)) if n.ip.is_ipv4() => SocketAddr::new(IpAddr::V4(b), port),
                _ => SocketAddr::new(n.ip, port),
            };
            let sock = UdpSocket::bind(want).or_else(|_| UdpSocket::bind(SocketAddr::new(n.ip, port)))?;
            // A long read timeout, not the short POLL: a datagram that arrives while a timed read ends can be lost on Windows
            // (measured on a test machine: the first probe of a test was lost in 1 of 5 runs while the read ended every 25 ms).
            // `stop` wakes the read with a datagram of its own; the timeout only covers a wake that did not arrive.
            sock.set_read_timeout(Some(Duration::from_secs(2)))?;
            udp.push(sock.local_addr()?);
            threads.push(probe_loop(sock, port, self.cfg.clone(), self.shared.clone(), self.code_shown.clone(), stop.clone()));
        }
        self.run = Some(Running { stop, threads, tcp, udp });
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some(r) = self.run.take() {
            r.stop.store(true, Ordering::SeqCst);
            for a in &r.udp {
                wake_udp(*a);
            }
            for t in r.threads {
                if t.join().is_err() {
                    eprintln!("pulse-link-ways: a listener thread ended with a panic");
                }
            }
        }
    }

    fn connect(&self, to: &MemberId) -> Result<TcpStream, WayError> {
        let addr = self.peers.get(to).ok_or_else(|| WayError::Unreachable("no address for this member".into()))?;
        if !peer_ok(addr.ip()) && !(self.cfg.allow_loopback && addr.ip().is_loopback()) {
            return Err(WayError::Unreachable("the address is not on a private network".into()));
        }
        let s = TcpStream::connect_timeout(addr, Duration::from_secs(3)).map_err(|e| WayError::Unreachable(e.to_string()))?;
        s.set_write_timeout(Some(Duration::from_secs(10)))?;
        Ok(s)
    }

    /// Finds a member again after its address changed (13.3): one UDP broadcast probe on the same port. Returns the
    /// address from which the member answered. Needs the broadcast address of each private network.
    pub fn find_member(&mut self, member: &MemberId, timeout: Duration) -> Result<Option<SocketAddr>, WayError> {
        let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        sock.set_broadcast(true)?;
        let mut n = [0u8; 16];
        (self.cfg.rng)(&mut n);
        let tag = self.cfg.presence.tag(member, &n, minute());
        let mut probe = Vec::from(n);
        probe.extend_from_slice(&tag);
        self.broadcast(&sock, &probe);
        let end = std::time::Instant::now() + timeout;
        let mut buf = [0u8; 128];
        loop {
            // One read for the time that is left (not a short read again and again: see `start`).
            let left = end.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break;
            }
            sock.set_read_timeout(Some(left))?;
            let Ok((len, from)) = sock.recv_from(&mut buf) else { continue };
            if len == 22 && &buf[0..4] == REPLY_MAGIC_PRESENCE && buf[4..20] == member[..] && peer_ok(from.ip()) || (self.cfg.allow_loopback && from.ip().is_loopback() && len == 22 && &buf[0..4] == REPLY_MAGIC_PRESENCE && buf[4..20] == member[..]) {
                let port = u16::from_be_bytes([buf[20], buf[21]]);
                let a = SocketAddr::new(from.ip(), port);
                self.peers.insert(*member, a);
                return Ok(Some(a));
            }
        }
        Ok(None)
    }

    fn broadcast(&self, sock: &UdpSocket, data: &[u8]) {
        for n in self.usable() {
            let target = match n.broadcast {
                Some(b) => b,
                None if n.ip.is_loopback() => Ipv4Addr::LOCALHOST,
                None => continue,
            };
            let target = if n.ip.is_loopback() { Ipv4Addr::LOCALHOST } else { target };
            if let Err(e) = sock.send_to(data, (target, self.cfg.port)) {
                eprintln!("pulse-link-ways: probe to {target} failed: {e}");
            }
        }
    }
}

impl Drop for HomeWay {
    fn drop(&mut self) {
        self.stop();
    }
}

fn minute() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() / 60).unwrap_or(0)
}

fn accept_loop(l: TcpListener, cfg: Arc<HomeConfig>, sh: Arc<Mutex<Shared>>, code: Arc<AtomicBool>, stop: Arc<AtomicBool>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            match l.accept() {
                Ok((s, from)) => {
                    let ip = from.ip();
                    if !(peer_ok(ip) || (cfg.allow_loopback && ip.is_loopback())) {
                        continue; // not a private address: closed at once
                    }
                    {
                        let mut g = sh.lock().unwrap_or_else(|p| p.into_inner());
                        let total: usize = g.conns.values().sum();
                        let mine = g.conns.entry(ip).or_insert(0);
                        if total >= MAX_CONN || *mine >= MAX_CONN_PER_ADDR {
                            continue;
                        }
                        *mine += 1;
                    }
                    let (cfg, sh2, code, stop) = (cfg.clone(), sh.clone(), code.clone(), stop.clone());
                    std::thread::spawn(move || {
                        serve(s, &cfg, &sh2, &code, &stop);
                        let mut g = sh2.lock().unwrap_or_else(|p| p.into_inner());
                        if let Some(c) = g.conns.get_mut(&ip) {
                            *c = c.saturating_sub(1);
                        }
                    });
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(POLL),
                Err(e) => {
                    eprintln!("pulse-link-ways: accept failed: {e}");
                    std::thread::sleep(POLL);
                }
            }
        }
    })
}

/// One connection: frames until the peer is idle for 60 s, sends junk, or the way stops.
fn serve(mut s: TcpStream, cfg: &HomeConfig, sh: &Mutex<Shared>, code: &AtomicBool, stop: &AtomicBool) {
    if s.set_read_timeout(Some(POLL)).is_err() {
        return;
    }
    let mut idle_since = std::time::Instant::now();
    loop {
        if stop.load(Ordering::SeqCst) || idle_since.elapsed() > IDLE {
            return;
        }
        // wait for the first byte of a frame with a short timeout, so that stop is seen
        let mut first = [0u8; 1];
        match s.peek(&mut first) {
            Ok(0) => return,
            Ok(_) => {}
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => continue,
            Err(_) => return,
        }
        if s.set_read_timeout(Some(BODY_TIMEOUT)).is_err() {
            return;
        }
        let frame = read_frame(&mut s);
        if s.set_read_timeout(Some(POLL)).is_err() {
            return;
        }
        let Ok((kind, body)) = frame else { return };
        idle_since = std::time::Instant::now();
        match kind {
            KIND_ENVELOPE => {
                let Some(to) = envelope_to(&body) else { return };
                if !cfg.members.contains(&to) {
                    return; // not for a member of this PC: drop, and close
                }
                let token = random_hex(cfg.rng, 8);
                sh.lock().unwrap_or_else(|p| p.into_inner()).inbox.push_back(Received { to, env: body, token });
            }
            KIND_MEET => {
                if !code.load(Ordering::SeqCst) {
                    return; // a meeting blob is taken only while a code is shown
                }
                let mut g = sh.lock().unwrap_or_else(|p| p.into_inner());
                if g.meet_any.len() >= 16 {
                    return;
                }
                g.meet_any.push(body);
            }
            _ => return,
        }
    }
}

/// Wakes the thread that waits in `recv_from` on the socket at `addr`: one datagram that no probe looks like.
fn wake_udp(addr: SocketAddr) {
    let local = if addr.is_ipv4() { SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0)) } else { SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, 0)) };
    match UdpSocket::bind(local).and_then(|s| {
        s.set_broadcast(true)?;
        s.send_to(&[0u8], addr)
    }) {
        Ok(_) => {}
        Err(e) => eprintln!("pulse-link-ways: cannot wake the probe thread at {addr}: {e}"),
    }
}

fn probe_loop(sock: UdpSocket, port: u16, cfg: Arc<HomeConfig>, sh: Arc<Mutex<Shared>>, code: Arc<AtomicBool>, stop: Arc<AtomicBool>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buf = [0u8; 256];
        while !stop.load(Ordering::SeqCst) {
            let Ok((len, from)) = sock.recv_from(&mut buf) else { continue };
            if !(peer_ok(from.ip()) || (cfg.allow_loopback && from.ip().is_loopback())) {
                continue;
            }
            let d = &buf[..len];
            if len == 4 && d == PROBE_MAGIC_MEET {
                if code.load(Ordering::SeqCst) {
                    if let Err(e) = sock.send_to(&meet_reply(port, &cfg.label), from) {
                        eprintln!("pulse-link-ways: cannot answer a meeting probe: {e}");
                    }
                }
            } else if len == PROBE_LEN {
                let mut n = [0u8; 16];
                n.copy_from_slice(&d[..16]);
                let now = minute();
                for m in &cfg.members {
                    for min in [now, now.saturating_sub(1)] {
                        if cfg.presence.tag(m, &n, min)[..] == d[16..32] {
                            let mut g = sh.lock().unwrap_or_else(|p| p.into_inner());
                            if g.answered_minute != now {
                                g.answered.clear();
                                g.answered_minute = now;
                            }
                            if g.answered.insert(n) {
                                drop(g);
                                if let Err(e) = sock.send_to(&presence_reply(m, port), from) {
                                    eprintln!("pulse-link-ways: cannot answer a presence probe: {e}");
                                }
                            }
                        }
                    }
                }
            }
        }
    })
}

impl Way for HomeWay {
    fn name(&self) -> WayName {
        WayName::HomeNetwork
    }
    fn live(&self) -> bool {
        true
    }

    fn send(&mut self, to: MemberId, env: &[u8]) -> Result<(), WayError> {
        if self.run.is_none() {
            return Err(WayError::Off);
        }
        if env.len() > MAX_ENVELOPE {
            return Err(WayError::TooBig);
        }
        if envelope_to(env) != Some(to) {
            return Err(WayError::NotAnEnvelope);
        }
        let mut s = self.connect(&to)?;
        write_frame(&mut s, KIND_ENVELOPE, env).map_err(|e| WayError::Unreachable(e.to_string()))
    }

    fn take(&mut self) -> Result<Vec<Received>, WayError> {
        let mut g = self.shared.lock().unwrap_or_else(|p| p.into_inner());
        Ok(g.inbox.drain(..).collect())
    }

    fn done(&mut self, _r: &Received) -> Result<(), WayError> {
        Ok(()) // the frame left the queue when it was taken
    }

    fn failed(&mut self, _r: &Received) -> Result<(), WayError> {
        Ok(()) // a frame that cannot be opened is dropped; the sender repeats after the resend time
    }

    fn meet_open(&mut self) -> Result<MeetId, WayError> {
        let id = random_hex(self.cfg.rng, 16);
        self.opened.insert(id.clone());
        Ok(MeetId(id))
    }

    /// Sends one UDP probe and lists the PCs that answer. The id of a meeting is `ip:port` of the answering PC.
    fn meet_find(&mut self) -> Result<Vec<MeetId>, WayError> {
        let sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        sock.set_broadcast(true)?;
        self.broadcast(&sock, PROBE_MAGIC_MEET);
        let end = std::time::Instant::now() + Duration::from_millis(1500);
        let mut buf = [0u8; 128];
        self.found.clear();
        loop {
            let left = end.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                break;
            }
            sock.set_read_timeout(Some(left))?;
            let Ok((len, from)) = sock.recv_from(&mut buf) else { continue };
            if len >= 6 && &buf[0..4] == REPLY_MAGIC_MEET && (peer_ok(from.ip()) || (self.cfg.allow_loopback && from.ip().is_loopback())) {
                let port = u16::from_be_bytes([buf[4], buf[5]]);
                let label = String::from_utf8_lossy(&buf[6..len]).into_owned();
                let id = MeetId(format!("{}:{}", SocketAddr::new(from.ip(), port), label));
                if !self.found.contains(&id) {
                    self.found.push(id);
                }
            }
        }
        Ok(self.found.clone())
    }

    /// B sends to the PC named by the meeting id (the address). A sends to nobody: it only answers on the connection
    /// of B, so `meet_send` on a meeting that this PC opened is refused.
    fn meet_send(&mut self, m: &MeetId, blob: &[u8]) -> Result<(), WayError> {
        if self.opened.contains(&m.0) {
            return Err(WayError::Unreachable("the opener of a meeting does not connect out; the other PC finds it".into()));
        }
        let addr_text = m.0.split(' ').next().unwrap_or(&m.0);
        let addr: SocketAddr = addr_text.split(':').take(2).collect::<Vec<_>>().join(":").parse().map_err(|_| WayError::Unreachable("bad meeting address".into()))?;
        if !peer_ok(addr.ip()) && !(self.cfg.allow_loopback && addr.ip().is_loopback()) {
            return Err(WayError::Unreachable("the address is not on a private network".into()));
        }
        if blob.len() > crate::MAX_BLOB {
            return Err(WayError::TooBig);
        }
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).map_err(|e| WayError::Unreachable(e.to_string()))?;
        s.set_write_timeout(Some(Duration::from_secs(10)))?;
        write_frame(&mut s, KIND_MEET, blob).map_err(|e| WayError::Unreachable(e.to_string()))
    }

    fn meet_take(&mut self, _m: &MeetId) -> Result<Vec<Vec<u8>>, WayError> {
        let mut g = self.shared.lock().unwrap_or_else(|p| p.into_inner());
        Ok(std::mem::take(&mut g.meet_any))
    }

    fn meet_close(&mut self, m: &MeetId) {
        self.opened.remove(&m.0);
        self.shared.lock().unwrap_or_else(|p| p.into_inner()).meet_any.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use std::net::TcpStream;

    const A: MemberId = [1; 16];
    const B: MemberId = [2; 16];

    struct P;
    impl Presence for P {
        fn tag(&self, m: &MemberId, n: &[u8; 16], minute: u64) -> [u8; 16] {
            let mut t = [0u8; 16];
            for i in 0..16 {
                t[i] = m[i] ^ n[i] ^ (minute as u8).wrapping_add(i as u8);
            }
            t
        }
    }

    fn way(port: u16, members: Vec<MemberId>) -> HomeWay {
        HomeWay::new(HomeConfig {
            port,
            members,
            label: "PC 1, Linux".into(),
            nets: vec![PrivateNet { ip: IpAddr::V4(Ipv4Addr::LOCALHOST), broadcast: None }],
            presence: Arc::new(P),
            rng,
            allow_loopback: true,
        })
    }

    /// A free port that no other test of this process got before. Windows hands a just-freed port out again at once, so two
    /// parallel tests could share one and the "port is closed" checks of one saw the listener of the other.
    /// The way binds the same port for TCP and for UDP on 127.0.0.1, so the port is proven for both. Windows keeps excluded
    /// port ranges per protocol (Hyper-V, WinNAT; they change on restart) and answers a bind in one with os error 10013.
    fn free_port() -> u16 {
        static GIVEN: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());
        loop {
            let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            if UdpSocket::bind(("127.0.0.1", port)).is_err() {
                continue;
            }
            let mut given = GIVEN.lock().unwrap_or_else(|p| p.into_inner());
            if !given.contains(&port) {
                given.push(port);
                return port;
            }
        }
    }

    fn wait_take(w: &mut HomeWay, n: usize) -> Vec<Received> {
        let mut out = Vec::new();
        for _ in 0..200 {
            out.extend(w.take().unwrap());
            if out.len() >= n {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        out
    }

    #[test]
    fn no_port_with_linking_off_one_pair_with_it_on() {
        let port = free_port();
        let mut w = way(port, vec![B]);
        w.apply_state(false, true, true).unwrap();
        assert!(w.listening().is_empty());
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
        w.apply_state(true, false, false).unwrap();
        assert!(w.listening().is_empty(), "linking on but no member uses this way and no code is shown");
        w.apply_state(true, true, false).unwrap();
        let l = w.listening();
        assert_eq!(l.len(), 2);
        assert!(l.iter().all(|(a, _)| a.port() == port && a.ip().is_loopback()));
        assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());
        w.apply_state(false, true, true).unwrap();
        assert!(w.listening().is_empty());
        std::thread::sleep(Duration::from_millis(100));
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err(), "the port is closed again");
    }

    #[test]
    fn a_public_net_is_never_used() {
        let mut w = HomeWay::new(HomeConfig {
            port: free_port(),
            members: vec![A],
            label: String::new(),
            nets: vec![PrivateNet { ip: "8.8.8.8".parse().unwrap(), broadcast: None }],
            presence: Arc::new(P),
            rng,
            allow_loopback: false,
        });
        assert!(matches!(w.apply_state(true, true, false), Err(WayError::NoPrivateNetwork)));
        assert!(w.listening().is_empty());
    }

    #[test]
    fn envelopes_cross_and_strangers_are_dropped() {
        let (pa, pb) = (free_port(), free_port());
        let mut a = way(pa, vec![A]);
        let mut b = way(pb, vec![B]);
        a.apply_state(true, true, false).unwrap();
        b.apply_state(true, true, false).unwrap();
        a.set_peer(B, SocketAddr::new(Ipv4Addr::LOCALHOST.into(), pb));
        let e = env(B, 4096, 9);
        a.send(B, &e).unwrap();
        let got = wait_take(&mut b, 1);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].env, e);
        // a frame for a member that is not on B is dropped and the connection closed
        let mut s = TcpStream::connect(("127.0.0.1", pb)).unwrap();
        write_frame(&mut s, KIND_ENVELOPE, &env(A, 1024, 1)).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(b.take().unwrap().is_empty());
        // junk, a bad kind, and a meeting blob with no code shown
        for (k, body) in [(KIND_ENVELOPE, b"junk".to_vec()), (9, vec![1]), (KIND_MEET, vec![1, 2])] {
            let mut s = TcpStream::connect(("127.0.0.1", pb)).unwrap();
            write_frame(&mut s, k, &body).unwrap();
        }
        std::thread::sleep(Duration::from_millis(200));
        assert!(b.take().unwrap().is_empty());
        assert!(b.meet_take(&MeetId(String::new())).unwrap().is_empty());
        // a huge length is refused without reading it
        let mut s = TcpStream::connect(("127.0.0.1", pb)).unwrap();
        use std::io::Write;
        s.write_all(&u32::MAX.to_be_bytes()).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        // the sender with linking off cannot send at all
        a.apply_state(false, true, false).unwrap();
        assert!(matches!(a.send(B, &e), Err(WayError::Off)));
    }

    #[test]
    fn connection_caps_per_address() {
        let port = free_port();
        let mut w = way(port, vec![B]);
        w.apply_state(true, true, false).unwrap();
        let held: Vec<TcpStream> = (0..2).map(|_| TcpStream::connect(("127.0.0.1", port)).unwrap()).collect();
        std::thread::sleep(Duration::from_millis(150));
        let mut third = TcpStream::connect(("127.0.0.1", port)).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        use std::io::Read;
        third.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut b = [0u8; 1];
        assert!(matches!(third.read(&mut b), Ok(0) | Err(_)), "the third connection from one address is closed");
        drop(held);
    }

    #[test]
    fn meeting_needs_a_shown_code_and_the_probe_finds_it() {
        let port = free_port();
        let mut a = way(port, vec![A]);
        let mut b = way(free_port(), vec![B]);
        b.cfg = Arc::new(HomeConfig { port, ..clone_cfg(&b.cfg) });
        a.apply_state(true, false, true).unwrap();
        let m = a.meet_open().unwrap();
        let found = b.meet_find().unwrap();
        assert_eq!(found.len(), 1);
        assert!(found[0].0.ends_with("PC 1, Linux"));
        b.meet_send(&found[0], b"share-b").unwrap();
        assert_eq!(wait_meet(&mut a, &m), vec![b"share-b".to_vec()]);
        a.meet_close(&m);
        a.apply_state(true, false, false).unwrap();
        assert!(a.listening().is_empty());
    }

    fn wait_meet(w: &mut HomeWay, m: &MeetId) -> Vec<Vec<u8>> {
        for _ in 0..200 {
            let v = w.meet_take(m).unwrap();
            if !v.is_empty() {
                return v;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        Vec::new()
    }

    fn clone_cfg(c: &HomeConfig) -> HomeConfig {
        HomeConfig { port: c.port, members: c.members.clone(), label: c.label.clone(), nets: c.nets.clone(), presence: c.presence.clone(), rng: c.rng, allow_loopback: c.allow_loopback }
    }

    #[test]
    fn presence_probe_finds_only_the_right_member_and_answers_each_n_once() {
        let port = free_port();
        let mut a = way(port, vec![A]);
        a.apply_state(true, true, false).unwrap();
        let mut b = way(free_port(), vec![B]);
        b.cfg = Arc::new(HomeConfig { port, ..clone_cfg(&b.cfg) });
        let got = b.find_member(&A, Duration::from_secs(2)).unwrap();
        assert_eq!(got, Some(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port)));
        assert_eq!(b.find_member(&[7; 16], Duration::from_millis(400)).unwrap(), None, "a stranger's member is not answered");
        // replay of the same probe gets no second answer
        let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        // The first answer may wait for a busy machine (the whole workspace tests at once); only the replay needs a short window.
        sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let n = [5u8; 16];
        let mut probe = n.to_vec();
        probe.extend_from_slice(&P.tag(&A, &n, minute()));
        let mut buf = [0u8; 64];
        sock.send_to(&probe, ("127.0.0.1", port)).unwrap();
        sock.recv_from(&mut buf).expect("the first probe of a nonce is answered");
        sock.set_read_timeout(Some(Duration::from_millis(400))).unwrap();
        sock.send_to(&probe, ("127.0.0.1", port)).unwrap();
        assert!(sock.recv_from(&mut buf).is_err(), "no answer to a replay");
    }
}
