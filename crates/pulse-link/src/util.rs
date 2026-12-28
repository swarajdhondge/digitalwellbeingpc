//! Small helpers: hex, random bytes, JSON access.

use serde_json::Value;

use crate::error::{LinkError, Result};

pub fn hex(b: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        s.push(D[(x >> 4) as usize] as char);
        s.push(D[(x & 15) as usize] as char);
    }
    s
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.is_ascii() {
        return None;
    }
    (0..s.len() / 2).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()).collect()
}

pub fn unhex16(s: &str) -> Option<[u8; 16]> {
    unhex(s)?.try_into().ok()
}

pub fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    pulse_store::os_random(&mut b).map_err(|e| LinkError::Bad(format!("the system's random source failed: {e}")))?;
    Ok(b)
}

pub fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k)?.as_str()
}
pub fn i(v: &Value, k: &str) -> Option<i64> {
    v.get(k)?.as_i64()
}
pub fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k).and_then(|x| x.as_array()).map(|a| a.as_slice()).unwrap_or(&[])
}

/// The depth of a JSON value (spec/linking.md 5.2: at most 32 levels).
pub fn depth(v: &Value) -> usize {
    match v {
        Value::Array(a) => 1 + a.iter().map(depth).max().unwrap_or(0),
        Value::Object(o) => 1 + o.values().map(depth).max().unwrap_or(0),
        _ => 0,
    }
}

pub fn os_code(s: &str) -> i64 {
    match s {
        "windows" => 1,
        "macos" => 2,
        _ => 3,
    }
}
pub fn os_name(c: i64) -> &'static str {
    match c {
        1 => "windows",
        2 => "macos",
        _ => "linux",
    }
}
