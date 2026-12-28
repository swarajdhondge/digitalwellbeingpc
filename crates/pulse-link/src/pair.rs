//! Pairing with a code (spec/linking.md 4.2): HPKE in PSK mode, the 8 characters of the code as the pre-shared key.
//!
//! No SPAKE2 and no new library. This file holds the pure steps: the code, the blobs and the locks.
//! It never reads a way and never writes the data file; the service does that (`pulse-service`, `brain/pairing.rs`).
//! A wrong code makes `open_first` or `open_second` fail. The caller then writes nothing and kills the code.
//!
//! Layout of a blob: `PLP1`, one byte for the kind, then
//! - `O` the offer: the public key of A's meeting (32 bytes), then A's label and system as UTF-8 (at most 64 bytes);
//! - `1` the first blob, B to A, and `2` the second blob, A to B: `enc` (32 bytes) and the HPKE ciphertext;
//! - `X` the refusal: nothing more. It is not locked: a relay can forge it, and then a pairing fails, which a relay can do anyway.

use hpke::aead::ChaCha20Poly1305;
use hpke::kdf::HkdfSha256;
use hpke::kem::X25519HkdfSha256;
use hpke::{Deserializable, Kem as KemTrait, OpModeR, OpModeS, PskBundle, Serializable, setup_receiver, setup_sender};

use crate::error::{LinkError, Result};

type Kem = X25519HkdfSha256;
type Aead = ChaCha20Poly1305;
type Kdf = HkdfSha256;

/// The 31 characters of a code: letters and digits, no look-alikes (no 0, O, 1, I, L) (spec/linking.md 4.1).
pub const ALPHABET: &[u8; 31] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
pub const CODE_LETTERS: usize = 8;
/// A code works for 10 minutes (4.1).
pub const CODE_LIFETIME_MS: i64 = 10 * 60 * 1000;

pub const KIND_OFFER: u8 = b'O';
pub const KIND_FIRST: u8 = b'1';
pub const KIND_SECOND: u8 = b'2';
pub const KIND_REFUSED: u8 = b'X';

const MAGIC: &[u8; 4] = b"PLP1";
const HEADER: usize = 5;
const ENC_LEN: usize = 32;
const PSK_TAIL: &[u8; 25] = b"pulse-link-v1 pairing key";
const INFO: &[u8] = b"pulse-link-v1 pair";
/// The longest label and system text of an offer.
const OFFER_TEXT_MAX: usize = 64;

/// A new code as the person sees it: `K7QX-2M9D`. The characters come from the system's random source. A byte is used only when it
/// is below 248 (8 times 31), so that each character has the same chance.
pub fn new_code() -> Result<String> {
    let mut letters = String::with_capacity(CODE_LETTERS + 1);
    while letters.len() < CODE_LETTERS {
        let b: [u8; 16] = crate::util::random()?;
        for x in b {
            if x < 248 && letters.len() < CODE_LETTERS {
                letters.push(ALPHABET[(x % 31) as usize] as char);
            }
        }
    }
    Ok(show_code(&letters))
}

/// `K7QX2M9D` as `K7QX-2M9D`.
pub fn show_code(clean: &str) -> String {
    format!("{}-{}", &clean[..4], &clean[4..])
}

/// What a person typed as the 8 characters in capitals, or None when it is not a code. Spaces and one dash are ignored; the case is not.
pub fn clean_code(typed: &str) -> Option<String> {
    let letters: String = typed.chars().filter(|c| *c != '-' && !c.is_whitespace()).map(|c| c.to_ascii_uppercase()).collect();
    (letters.len() == CODE_LETTERS && letters.bytes().all(|b| ALPHABET.contains(&b))).then_some(letters)
}

/// The key pair of one meeting: (secret, public).
pub fn new_meeting_keys() -> Result<(Vec<u8>, Vec<u8>)> {
    crate::crypto::new_kem_keys()
}

fn psk_of(clean_code: &str) -> Vec<u8> {
    let mut v = clean_code.as_bytes().to_vec();
    v.extend_from_slice(&PSK_TAIL[..24]);
    v
}

fn info_of(meeting: &str) -> Vec<u8> {
    let mut v = INFO.to_vec();
    v.extend_from_slice(meeting.as_bytes());
    v
}

/// The kind byte of a blob, when it is a pairing blob at all.
pub fn blob_kind(blob: &[u8]) -> Option<u8> {
    (blob.len() >= HEADER && &blob[..4] == MAGIC).then(|| blob[4])
}

/// A's offer: its meeting key and a label (spec 4.2 step 1).
pub fn offer_blob(meeting_pk: &[u8], label: &str, os: &str) -> Vec<u8> {
    let mut text = format!("{label}, {os}");
    while text.len() > OFFER_TEXT_MAX {
        text.pop();
    }
    let mut v = MAGIC.to_vec();
    v.push(KIND_OFFER);
    v.extend_from_slice(meeting_pk);
    v.extend_from_slice(text.as_bytes());
    v
}

/// The meeting key of an offer, and its text ("PC 1, windows"). None for anything that is not a good offer.
pub fn parse_offer(blob: &[u8]) -> Option<(Vec<u8>, String)> {
    if blob_kind(blob) != Some(KIND_OFFER) || blob.len() < HEADER + ENC_LEN || blob.len() > HEADER + ENC_LEN + OFFER_TEXT_MAX {
        return None;
    }
    let text = String::from_utf8(blob[HEADER + ENC_LEN..].to_vec()).ok()?;
    Some((blob[HEADER..HEADER + ENC_LEN].to_vec(), text))
}

/// The refusal that A writes when the first blob does not open.
pub fn refusal_blob() -> Vec<u8> {
    let mut v = MAGIC.to_vec();
    v.push(KIND_REFUSED);
    v
}

fn seal(kind: u8, clean_code: &str, meeting: &str, to_pk: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
    let psk = psk_of(clean_code);
    let bundle = PskBundle::new(&psk, INFO).map_err(|_| LinkError::Crypto("the pairing key"))?;
    let pk = <Kem as KemTrait>::PublicKey::from_bytes(to_pk).map_err(|_| LinkError::Crypto("recipient public key"))?;
    let (enc, mut ctx) =
        setup_sender::<Aead, Kdf, Kem>(&OpModeS::<Kem>::Psk(bundle), &pk, &info_of(meeting)).map_err(|_| LinkError::Crypto("set up the pairing lock"))?;
    let enc_bytes = enc.to_bytes().to_vec();
    if enc_bytes.len() != ENC_LEN {
        return Err(LinkError::Crypto("encapsulated key length"));
    }
    let mut out = MAGIC.to_vec();
    out.push(kind);
    out.extend_from_slice(&enc_bytes);
    let ct = ctx.seal(plain, &out).map_err(|_| LinkError::Crypto("lock the pairing blob"))?;
    out.extend_from_slice(&ct);
    Ok(out)
}

fn open(kind: u8, clean_code: &str, meeting: &str, my_sk: &[u8], blob: &[u8]) -> Option<Vec<u8>> {
    if blob_kind(blob) != Some(kind) || blob.len() < HEADER + ENC_LEN + 16 || blob.len() > crate::crypto::ENVELOPE_MAX {
        return None;
    }
    let psk = psk_of(clean_code);
    let bundle = PskBundle::new(&psk, INFO).ok()?;
    let sk = <Kem as KemTrait>::PrivateKey::from_bytes(my_sk).ok()?;
    let enc = <Kem as KemTrait>::EncappedKey::from_bytes(&blob[HEADER..HEADER + ENC_LEN]).ok()?;
    let mut ctx = setup_receiver::<Aead, Kdf, Kem>(&OpModeR::<Kem>::Psk(bundle), &sk, &enc, &info_of(meeting)).ok()?;
    ctx.open(&blob[HEADER + ENC_LEN..], &blob[..HEADER + ENC_LEN]).ok()
}

/// B locks its card for A (4.2 step 2). `meeting_pk` is the key of A's offer.
pub fn seal_first(clean_code: &str, meeting: &str, meeting_pk: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
    seal(KIND_FIRST, clean_code, meeting, meeting_pk, plain)
}

/// A opens the first blob with its meeting secret (4.2 step 3). None: the code is wrong or the blob was changed. It is A's one try.
pub fn open_first(clean_code: &str, meeting: &str, meeting_sk: &[u8], blob: &[u8]) -> Option<Vec<u8>> {
    open(KIND_FIRST, clean_code, meeting, meeting_sk, blob)
}

/// A locks its card for B, to the `kem_pk` of the card that B sent (4.2 step 4).
pub fn seal_second(clean_code: &str, meeting: &str, b_kem_pk: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
    seal(KIND_SECOND, clean_code, meeting, b_kem_pk, plain)
}

/// B opens the second blob with its member secret (4.2 step 5).
pub fn open_second(clean_code: &str, meeting: &str, b_kem_sk: &[u8], blob: &[u8]) -> Option<Vec<u8>> {
    open(KIND_SECOND, clean_code, meeting, b_kem_sk, blob)
}

/// This member's secret key for the lock of the second blob.
pub fn my_kem_secret(store: &pulse_store::Store, user_uuid: &[u8; 16]) -> Result<Vec<u8>> {
    Ok(crate::member::self_keys(store.conn(), user_uuid)?.kem_sk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_eight_good_characters() {
        for _ in 0..50 {
            let c = new_code().expect("code");
            assert_eq!(c.len(), 9);
            assert_eq!(&c[4..5], "-");
            assert_eq!(clean_code(&c).expect("clean").len(), 8);
        }
        assert_eq!(clean_code("kqtm rxcf").as_deref(), Some("KQTMRXCF"));
        assert_eq!(clean_code("KQTM-RXC"), None, "seven letters");
        assert_eq!(clean_code("k7qx 2m9d").as_deref(), Some("K7QX2M9D"), "digits are part of a code");
        assert_eq!(clean_code("KQTM-RXCO"), None, "O is not a character of codes");
        assert_eq!(clean_code("KQTM-RXC1"), None, "1 is not a character of codes");
        assert_eq!(clean_code("KQTM-RXC0"), None, "0 is not a character of codes");
        assert_eq!(ALPHABET.len(), 31);
        assert!(ALPHABET.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()));
    }

    #[test]
    fn the_right_code_opens_both_blobs_and_a_wrong_code_opens_none() {
        let (a_sk, a_pk) = new_meeting_keys().expect("keys");
        let (b_sk, b_pk) = new_meeting_keys().expect("keys");
        let first = seal_first("KQTMRXCF", "m1", &a_pk, b"card of B").expect("seal");
        assert_eq!(open_first("KQTMRXCF", "m1", &a_sk, &first).as_deref(), Some(&b"card of B"[..]));
        assert_eq!(open_first("KQTMRXCG", "m1", &a_sk, &first), None, "one letter wrong");
        assert_eq!(open_first("KQTMRXCF", "m2", &a_sk, &first), None, "another meeting");
        let (other_sk, _) = new_meeting_keys().expect("keys");
        assert_eq!(open_first("KQTMRXCF", "m1", &other_sk, &first), None, "another meeting key");
        let mut bent = first.clone();
        let last = bent.len() - 1;
        bent[last] ^= 1;
        assert_eq!(open_first("KQTMRXCF", "m1", &a_sk, &bent), None, "a changed byte");
        let mut bent = first.clone();
        bent[HEADER + 3] ^= 1;
        assert_eq!(open_first("KQTMRXCF", "m1", &a_sk, &bent), None, "a changed enc");
        assert_eq!(open_second("KQTMRXCF", "m1", &a_sk, &first), None, "a first blob is not a second blob");
        let second = seal_second("KQTMRXCF", "m1", &b_pk, b"card of A").expect("seal");
        assert_eq!(open_second("KQTMRXCF", "m1", &b_sk, &second).as_deref(), Some(&b"card of A"[..]));
        assert_eq!(open_second("AAAAAAAA", "m1", &b_sk, &second), None);
    }

    #[test]
    fn an_offer_round_trips_and_junk_is_not_an_offer() {
        let (_, pk) = new_meeting_keys().expect("keys");
        let o = offer_blob(&pk, "PC 1", "windows");
        let (got, text) = parse_offer(&o).expect("offer");
        assert_eq!(got, pk);
        assert_eq!(text, "PC 1, windows");
        assert_eq!(parse_offer(&o[..10]), None);
        assert_eq!(parse_offer(b"hello"), None);
        assert_eq!(blob_kind(&refusal_blob()), Some(KIND_REFUSED));
        let long = offer_blob(&pk, &"x".repeat(500), "linux");
        assert!(parse_offer(&long).is_some(), "a long label is cut, not refused");
    }
}
