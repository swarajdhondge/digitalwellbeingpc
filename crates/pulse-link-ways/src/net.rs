//! The small rules of the home network way that need no socket: what a private address is, the frame, and the probe
//! datagrams (spec/linking.md 13.3).

use crate::{MAX_BLOB, MemberId};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// The default port: not given out by IANA (checked against the registry list of 2026: the range 49152 to 65535 is
/// the dynamic range and never given out; this one is picked in it and is fixed for the life of 3.0). The person can
/// change it.
pub const DEFAULT_PORT: u16 = 51827;

pub const KIND_ENVELOPE: u8 = 1;
pub const KIND_MEET: u8 = 2;

/// A private address: RFC 1918, link-local, unique local (fc00::/7), link-local v6. Never a public address.
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_private() || a.is_link_local(),
        IpAddr::V6(a) => is_ula(a) || is_link_local_v6(a),
    }
}

fn is_ula(a: Ipv6Addr) -> bool {
    (a.segments()[0] & 0xfe00) == 0xfc00
}
fn is_link_local_v6(a: Ipv6Addr) -> bool {
    (a.segments()[0] & 0xffc0) == 0xfe80
}

/// The private address a peer must have to be served: same rule, v4-mapped v6 included.
pub fn peer_ok(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V6(a) => match a.to_ipv4_mapped() {
            Some(v4) => is_private(IpAddr::V4(v4)),
            None => is_private(ip),
        },
        _ => is_private(ip),
    }
}

/// A frame is 4 bytes of length (big-endian), then one kind byte, then the body. The length counts the kind byte.
pub fn write_frame(w: &mut impl Write, kind: u8, body: &[u8]) -> io::Result<()> {
    if body.len() + 1 > MAX_BLOB + 1 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "frame too big"));
    }
    let mut buf = Vec::with_capacity(5 + body.len());
    buf.extend_from_slice(&((body.len() + 1) as u32).to_be_bytes());
    buf.push(kind);
    buf.extend_from_slice(body);
    w.write_all(&buf)?;
    w.flush()
}

/// Reads one frame. A length of 0 or above the cap is an error (the caller closes the connection).
pub fn read_frame(r: &mut impl Read) -> io::Result<(u8, Vec<u8>)> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let n = u32::from_be_bytes(len) as usize;
    if n == 0 || n > MAX_BLOB + 1 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "bad frame length"));
    }
    let mut kind = [0u8; 1];
    r.read_exact(&mut kind)?;
    let mut body = vec![0u8; n - 1];
    r.read_exact(&mut body)?;
    Ok((kind[0], body))
}

/// The probe for one member: `n` (16 random bytes) and a tag of 16 bytes (spec 13.3). The tag is made by the sync
/// core from the member's `presence` secret; this crate only compares it.
pub const PROBE_LEN: usize = 32;
pub const PROBE_MAGIC_MEET: &[u8; 4] = b"PLQ1";
pub const REPLY_MAGIC_MEET: &[u8; 4] = b"PLR1";
pub const REPLY_MAGIC_PRESENCE: &[u8; 4] = b"PLP1";

pub fn presence_reply(member: &MemberId, port: u16) -> Vec<u8> {
    let mut v = REPLY_MAGIC_PRESENCE.to_vec();
    v.extend_from_slice(member);
    v.extend_from_slice(&port.to_be_bytes());
    v
}

pub fn meet_reply(port: u16, label: &str) -> Vec<u8> {
    let mut v = REPLY_MAGIC_MEET.to_vec();
    v.extend_from_slice(&port.to_be_bytes());
    let l = label.as_bytes();
    v.extend_from_slice(&l[..l.len().min(64)]);
    v
}

/// The subnet broadcast address of an IPv4 address and its prefix length.
pub fn broadcast_of(ip: Ipv4Addr, prefix: u8) -> Ipv4Addr {
    let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - prefix.min(32)) };
    Ipv4Addr::from(u32::from(ip) | !mask)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_means_private() {
        for ok in ["10.1.2.3", "172.16.0.1", "172.31.255.1", "192.168.1.5", "169.254.3.3", "fd00::1", "fe80::1"] {
            assert!(is_private(ok.parse().unwrap()), "{ok}");
        }
        for no in ["8.8.8.8", "172.32.0.1", "100.64.0.1", "1.1.1.1", "2001:db8::1", "0.0.0.0", "::"] {
            assert!(!is_private(no.parse().unwrap()), "{no}");
        }
        assert!(peer_ok("::ffff:192.168.1.5".parse().unwrap()));
        assert!(!peer_ok("::ffff:8.8.8.8".parse().unwrap()));
    }

    #[test]
    fn frames_round_trip_and_refuse_bad_lengths() {
        let mut v = Vec::new();
        write_frame(&mut v, KIND_ENVELOPE, b"abc").unwrap();
        assert_eq!(read_frame(&mut &v[..]).unwrap(), (KIND_ENVELOPE, b"abc".to_vec()));
        assert!(read_frame(&mut &[0u8, 0, 0, 0][..]).is_err());
        let big = ((MAX_BLOB + 2) as u32).to_be_bytes();
        assert!(read_frame(&mut &big[..]).is_err());
        assert!(read_frame(&mut &[0u8, 0, 0, 9, 1, 2][..]).is_err(), "cut frame");
    }

    #[test]
    fn broadcast() {
        assert_eq!(broadcast_of("192.168.1.20".parse().unwrap(), 24), "192.168.1.255".parse::<Ipv4Addr>().unwrap());
        assert_eq!(broadcast_of("10.0.5.9".parse().unwrap(), 16), "10.0.255.255".parse::<Ipv4Addr>().unwrap());
    }
}
