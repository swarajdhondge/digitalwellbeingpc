//! The PIN of family mode: the slow hash, the check, the rule of the wait after wrong tries.
//!
//! The PIN is never kept. The data file holds one text: `argon2id$v=19$m=<KiB>,t=<passes>,p=<lanes>$<salt>$<hash>` (data-format 3.5,
//! `device.family.pin`). The salt is 16 random bytes from the random source of the system, as 32 hex digits, and the hash is 32
//! bytes as 64 hex digits. The cost is read from the text, so a later release can raise it and still check an old PIN. The compare
//! takes the same time wherever the two hashes differ.
//!
//! A PIN of 6 digits has so few values that any slow hash falls to a search of the data file in seconds (spec/linking.md 11.3).
//! The hash is there so that the file does not hold the PIN in plain text, and the wait after wrong tries stops a child who tries
//! at the door. It is not a strong lock against a person who holds a copy of the file.

use argon2::{Algorithm, Argon2, Params, Version};
use pulse_types::family::{PIN_FREE_TRIES, PIN_WAIT_FIRST_SECONDS, PIN_WAIT_MAX_SECONDS};

/// The work of one hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cost {
    /// Memory in KiB.
    pub m_kib: u32,
    /// Passes over the memory.
    pub passes: u32,
    /// Lanes.
    pub lanes: u32,
}

impl Cost {
    /// The cost of a PIN that is made now: 19 MiB, 2 passes, 1 lane (the minimum that the OWASP guide names for Argon2id).
    pub const PRODUCTION: Cost = Cost { m_kib: 19 * 1024, passes: 2, lanes: 1 };
    /// A cost for tests: the same code, fast in a development build.
    pub const TEST: Cost = Cost { m_kib: 32, passes: 1, lanes: 1 };
}

/// The length of the hash in bytes.
const HASH_BYTES: usize = 32;
/// The length of a PIN: exactly 6 digits (door item 6).
pub const PIN_DIGITS: usize = 6;

/// Why a new PIN is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinFault {
    /// Not exactly 6 digits (ASCII 0 to 9).
    Length,
    /// 6 digits, but one that a child tries first (`pin_is_easy`).
    TooEasy,
}

/// Is this 6-digit PIN one of the obvious ones? A small list of shapes, not a dictionary:
/// - all the same digit (000000, 111111);
/// - a straight run up or down, 9 then 0 and 0 then 9 count as next to each other (123456, 654321, 567890);
/// - two digits repeated three times (121212, 696969);
/// - three digits repeated twice (123123, 459459);
/// - three pairs that make a straight run (112233, 665544).
fn pin_is_easy(d: &[u8]) -> bool {
    let step = |i: usize, j: usize| (10 + d[j] - d[i]) % 10;
    let run = |idx: [usize; 6]| (1..6).all(|k| step(idx[k - 1], idx[k]) == 1) || (1..6).all(|k| step(idx[k - 1], idx[k]) == 9);
    let pairs = d[0] == d[1] && d[2] == d[3] && d[4] == d[5] && ((step(0, 2) == 1 && step(2, 4) == 1) || (step(0, 2) == 9 && step(2, 4) == 9));
    run([0, 1, 2, 3, 4, 5]) || (0..4).all(|i| d[i] == d[i + 2]) || (0..3).all(|i| d[i] == d[i + 3]) || pairs
}

/// Is this a PIN that may be set? Exactly 6 digits, and not an easy one.
pub fn check_new_pin(pin: &str) -> Result<(), PinFault> {
    if pin.len() != PIN_DIGITS || !pin.bytes().all(|b| b.is_ascii_digit()) {
        return Err(PinFault::Length);
    }
    let d: Vec<u8> = pin.bytes().map(|b| b - b'0').collect();
    if pin_is_easy(&d) {
        return Err(PinFault::TooEasy);
    }
    Ok(())
}

fn argon(cost: Cost) -> Result<Argon2<'static>, String> {
    let params = Params::new(cost.m_kib, cost.passes, cost.lanes, Some(HASH_BYTES)).map_err(|e| format!("the PIN hash cost is not valid: {e}"))?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

fn hex_of(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(char::from(b"0123456789abcdef"[usize::from(b >> 4)]));
        s.push(char::from(b"0123456789abcdef"[usize::from(b & 15)]));
    }
    s
}

fn hash_with(pin: &str, salt_hex: &str, cost: Cost) -> Result<String, String> {
    let mut out = [0u8; HASH_BYTES];
    argon(cost)?.hash_password_into(pin.as_bytes(), salt_hex.as_bytes(), &mut out).map_err(|e| format!("the PIN could not be hashed: {e}"))?;
    Ok(hex_of(&out))
}

/// Make the record of a PIN, with a new salt.
pub fn hash_pin(pin: &str, cost: Cost) -> Result<String, String> {
    let salt = crate::os::random_hex(16).map_err(|e| format!("no random source: {e}"))?;
    let hash = hash_with(pin, &salt, cost)?;
    Ok(format!("argon2id$v=19$m={},t={},p={}${salt}${hash}", cost.m_kib, cost.passes, cost.lanes))
}

/// Read the cost, the salt and the hash out of a record. `None`: the text is not a record of this release.
fn parse(record: &str) -> Option<(Cost, &str, &str)> {
    let mut it = record.split('$');
    let (alg, version, params, salt, hash) = (it.next()?, it.next()?, it.next()?, it.next()?, it.next()?);
    if it.next().is_some() || alg != "argon2id" || version != "v=19" || salt.len() != 32 || hash.len() != HASH_BYTES * 2 {
        return None;
    }
    let mut cost = Cost { m_kib: 0, passes: 0, lanes: 0 };
    let mut seen = 0;
    for part in params.split(',') {
        let (k, v) = part.split_once('=')?;
        let n: u32 = v.parse().ok()?;
        match k {
            "m" => cost.m_kib = n,
            "t" => cost.passes = n,
            "p" => cost.lanes = n,
            _ => return None,
        }
        seen += 1;
    }
    (seen == 3).then_some((cost, salt, hash))
}

/// Does this PIN match the record? `Err`: the record is damaged. An error is not "wrong": the caller must not count it as a wrong try.
pub fn verify_pin(pin: &str, record: &str) -> Result<bool, String> {
    let (cost, salt, want) = parse(record).ok_or_else(|| "the PIN record is not valid".to_string())?;
    let got = hash_with(pin, salt, cost)?;
    Ok(crate::ids::same_secret(&got, want))
}

/// The wait after `wrong` wrong tries in a row, in milliseconds: none before the fifth, then 1 minute, doubling each time, at
/// most 1 hour (spec/door.md E.7, `pin.open`).
pub fn wait_after_ms(wrong: u32) -> u64 {
    if wrong < PIN_FREE_TRIES {
        return 0;
    }
    let doublings = (wrong - PIN_FREE_TRIES).min(16);
    (u64::from(PIN_WAIT_FIRST_SECONDS) << doublings).min(u64::from(PIN_WAIT_MAX_SECONDS)) * 1000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_is_exactly_six_digits_and_not_an_easy_one() {
        for ok in ["482916", "135790", "000001", "123457", "121213", "112234", "908172"] {
            assert_eq!(check_new_pin(ok), Ok(()), "{ok}");
        }
        for bad in ["", "1234", "48291", "4829165", "48291a", "48 291", "٤٨٢٩١٦", "48-291"] {
            assert_eq!(check_new_pin(bad), Err(PinFault::Length), "{bad}");
        }
        for easy in [
            "000000", "111111", "999999", "123456", "234567", "345678", "456789", "567890", "012345", "654321", "987654", "109876", "543210", "121212",
            "696969", "123123", "459459", "112233", "223344", "665544", "998877", "001122",
        ] {
            assert_eq!(check_new_pin(easy), Err(PinFault::TooEasy), "{easy}");
        }
    }

    #[test]
    fn the_record_holds_a_salt_and_a_hash_and_never_the_pin() {
        let a = hash_pin("4821", Cost::TEST).expect("hash");
        let b = hash_pin("4821", Cost::TEST).expect("hash");
        // A hex salt or hash can hold the digits of the PIN by chance, so check the shape: five fields, a salt of 32 hex digits
        // and a hash of 64 hex digits, and no field that is the PIN itself.
        let fields: Vec<&str> = a.split('$').collect();
        assert_eq!(fields.len(), 5, "{a}");
        assert!(fields[3].len() == 32 && fields[3].bytes().all(|b| b.is_ascii_hexdigit()), "{a}");
        assert!(fields[4].len() == 64 && fields[4].bytes().all(|b| b.is_ascii_hexdigit()), "{a}");
        assert!(fields.iter().all(|f| *f != "4821"), "{a}");
        assert_ne!(a, b, "two records of one PIN differ by their salt");
        assert!(a.starts_with("argon2id$v=19$m=32,t=1,p=1$"), "{a}");
        assert!(verify_pin("4821", &a).expect("verify"));
        assert!(verify_pin("4821", &b).expect("verify"));
        assert!(!verify_pin("4822", &a).expect("verify"));
        assert!(!verify_pin("", &a).expect("verify"));
    }

    #[test]
    fn the_cost_is_read_from_the_record() {
        // A record made at one cost is checked at that cost, whatever the cost of today is.
        let cheap = hash_pin("123456", Cost { m_kib: 16, passes: 2, lanes: 1 }).expect("hash");
        assert!(verify_pin("123456", &cheap).expect("verify"));
        assert!(cheap.contains("m=16,t=2,p=1"));
    }

    #[test]
    fn a_damaged_record_is_an_error_and_not_a_wrong_pin() {
        for bad in ["", "plain", "argon2id$v=19$m=32,t=1,p=1$short$00", "argon2d$v=19$m=32,t=1,p=1$00000000000000000000000000000000$00", "a$b$c$d$e$f"] {
            assert!(verify_pin("1234", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_wait_starts_at_the_fifth_wrong_try_and_doubles_up_to_an_hour() {
        let secs = |n| wait_after_ms(n) / 1000;
        assert!((0..5).all(|n| secs(n) == 0), "no wait before the fifth wrong try");
        assert_eq!(secs(5), 60);
        assert_eq!(secs(6), 120);
        assert_eq!(secs(7), 240);
        assert_eq!(secs(11), 3_600);
        assert_eq!(secs(1_000), 3_600);
    }
}
