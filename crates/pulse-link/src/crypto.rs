//! The locked message (spec/linking.md section 5), suite 1: HPKE Base mode (RFC 9180) with DHKEM(X25519, HKDF-SHA256),
//! HKDF-SHA256 and ChaCha20-Poly1305, and an Ed25519 signature (RFC 8032). Suite 2 (X-Wing) is not built: see
//! the project notes
//!
//! Layout of the envelope (5.1): `PLK1`, version 1, suite, `to` (16), `enc_len` (2), `enc`, then the HPKE ciphertext.
//! The whole envelope is 1, 2, 4... 1024 KiB long. The plaintext is `signed_len`, the signed part, the 64 byte
//! signature, and zero bytes as padding (5.2).

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hpke::aead::ChaCha20Poly1305;
use hpke::kdf::HkdfSha256;
use hpke::kem::X25519HkdfSha256;
use hpke::{Deserializable, Kem as KemTrait, OpModeR, OpModeS, Serializable, setup_receiver, setup_sender};

use crate::error::{LinkError, Result};

type Kem = X25519HkdfSha256;
type Aead = ChaCha20Poly1305;
type Kdf = HkdfSha256;

pub const SUITE_1: u8 = 1;
/// The largest envelope (spec/linking.md 5.1).
pub const ENVELOPE_MAX: usize = 1_048_576;
const ENV_MIN: usize = 1024;
const HEADER: usize = 24;
const ENC_LEN: usize = 32;
const TAG: usize = 16;
const INFO: &[u8] = b"pulse-link-v1 envelope";
const SIG_TEXT: &[u8] = b"pulse-link-v1 sig";

pub const KIND_BUNDLE: u8 = 1;
pub const KIND_ACK: u8 = 2;
pub const KIND_RESYNC_REQUEST: u8 = 4;
pub const KIND_CONTROL: u8 = 5;
/// A link event (spec/linking.md 6.1 and 6.6): `removed`, `roster`, `server_map`. See `events.rs`.
pub const KIND_EVENT: u8 = 6;
/// Kind 7 is `part` (a split message, not built). A note between two PCs of one person that is not state: the dashboards of
/// (spec/linking.md section 7.1). It had the number 6 before the events were built; nothing was released with it.
pub const KIND_NOTE: u8 = 8;

/// A fresh key pair for receiving: (secret 32 bytes, public 32 bytes).
pub fn new_kem_keys() -> Result<(Vec<u8>, Vec<u8>)> {
    let ikm: [u8; 32] = crate::util::random()?;
    let (sk, pk) = Kem::derive_keypair(&ikm);
    Ok((sk.to_bytes().to_vec(), pk.to_bytes().to_vec()))
}

/// A fresh signing key: (secret 32 bytes, public 32 bytes).
pub fn new_sign_keys() -> Result<(Vec<u8>, Vec<u8>)> {
    let seed: [u8; 32] = crate::util::random()?;
    let sk = SigningKey::from_bytes(&seed);
    Ok((seed.to_vec(), sk.verifying_key().to_bytes().to_vec()))
}

/// The parts of a message after it was opened (section 5.2), before the sender is known to be good.
#[derive(Debug, Clone, PartialEq)]
pub struct Inner {
    pub from: [u8; 16],
    pub to: [u8; 16],
    pub msg_id: [u8; 16],
    pub sent_ms: i64,
    pub kind: u8,
    pub body: Vec<u8>,
}

/// An envelope opened, not yet checked against the sender's key.
pub struct Opened {
    pub inner: Inner,
    signed: Vec<u8>,
    sig: [u8; 64],
    enc: Vec<u8>,
    suite: u8,
}

/// Why an envelope was refused. Only the kind of fault is logged (5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Format,
    Suite,
    NotForMe,
    Lock,
    Padding,
    Inner,
    Signature,
}

fn signed_part(i: &Inner) -> Vec<u8> {
    let mut v = Vec::with_capacity(62 + i.body.len());
    v.push(1);
    v.extend_from_slice(&i.from);
    v.extend_from_slice(&i.to);
    v.extend_from_slice(&i.msg_id);
    v.extend_from_slice(&i.sent_ms.to_be_bytes());
    v.push(i.kind);
    v.extend_from_slice(&(i.body.len() as u32).to_be_bytes());
    v.extend_from_slice(&i.body);
    v
}

fn sig_input(suite: u8, enc: &[u8], signed: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(SIG_TEXT.len() + 1 + enc.len() + signed.len());
    v.extend_from_slice(SIG_TEXT);
    v.push(suite);
    v.extend_from_slice(enc);
    v.extend_from_slice(signed);
    v
}

/// Sign, then lock for one member (5.1 to 5.3).
pub fn seal(sign_sk: &[u8], to_kem_pk: &[u8], inner: &Inner) -> Result<Vec<u8>> {
    let signed = signed_part(inner);
    let unpadded = 4 + signed.len() + 64;
    let mut size = ENV_MIN;
    while size - HEADER - ENC_LEN - TAG < unpadded {
        size *= 2;
        if size > ENVELOPE_MAX {
            return Err(LinkError::TooBig(unpadded + HEADER + ENC_LEN + TAG));
        }
    }
    let pk = <Kem as KemTrait>::PublicKey::from_bytes(to_kem_pk).map_err(|_| LinkError::Crypto("recipient public key"))?;
    let (enc, mut ctx) =
        setup_sender::<Aead, Kdf, Kem>(&OpModeS::Base, &pk, INFO).map_err(|_| LinkError::Crypto("set up the lock"))?;
    let enc_bytes = enc.to_bytes().to_vec();
    if enc_bytes.len() != ENC_LEN {
        return Err(LinkError::Crypto("encapsulated key length"));
    }
    let seed: [u8; 32] = sign_sk.try_into().map_err(|_| LinkError::Crypto("signing key length"))?;
    let sig = SigningKey::from_bytes(&seed).sign(&sig_input(SUITE_1, &enc_bytes, &signed)).to_bytes();

    let mut plain = Vec::with_capacity(size - HEADER - ENC_LEN - TAG);
    plain.extend_from_slice(&(signed.len() as u32).to_be_bytes());
    plain.extend_from_slice(&signed);
    plain.extend_from_slice(&sig);
    plain.resize(size - HEADER - ENC_LEN - TAG, 0);

    let mut env = Vec::with_capacity(size);
    env.extend_from_slice(b"PLK1");
    env.push(1);
    env.push(SUITE_1);
    env.extend_from_slice(&inner.to);
    env.extend_from_slice(&(ENC_LEN as u16).to_be_bytes());
    env.extend_from_slice(&enc_bytes);
    let ct = ctx.seal(&plain, &env).map_err(|_| LinkError::Crypto("lock the message"))?;
    env.extend_from_slice(&ct);
    debug_assert_eq!(env.len(), size);
    Ok(env)
}

/// The recipient named in the envelope header, if it looks like one (the tests route by it).
#[cfg(test)]
pub fn envelope_to(env: &[u8]) -> Option<[u8; 16]> {
    if env.len() < HEADER || &env[0..4] != b"PLK1" {
        return None;
    }
    env[6..22].try_into().ok()
}

/// Open an envelope for `my_member` with `my_kem_sk`: header checks, the HPKE open, the padding check, the parse of
/// the signed part. The signature is checked by `Opened::verify` once the sender's key is known.
pub fn open(my_member: &[u8; 16], my_kem_sk: &[u8], env: &[u8]) -> std::result::Result<Opened, Fault> {
    if env.len() < ENV_MIN || env.len() > ENVELOPE_MAX || !env.len().is_power_of_two() || &env[0..4] != b"PLK1" || env[4] != 1 {
        return Err(Fault::Format);
    }
    if env[5] != SUITE_1 {
        return Err(Fault::Suite);
    }
    if env[6..22] != my_member[..] {
        return Err(Fault::NotForMe);
    }
    let enc_len = u16::from_be_bytes([env[22], env[23]]) as usize;
    if enc_len != ENC_LEN || env.len() < HEADER + enc_len + TAG {
        return Err(Fault::Format);
    }
    let enc_bytes = &env[HEADER..HEADER + enc_len];
    let sk = <Kem as KemTrait>::PrivateKey::from_bytes(my_kem_sk).map_err(|_| Fault::Lock)?;
    let enc = <Kem as KemTrait>::EncappedKey::from_bytes(enc_bytes).map_err(|_| Fault::Lock)?;
    let mut ctx = setup_receiver::<Aead, Kdf, Kem>(&OpModeR::Base, &sk, &enc, INFO).map_err(|_| Fault::Lock)?;
    let plain = ctx.open(&env[HEADER + enc_len..], &env[..HEADER + enc_len]).map_err(|_| Fault::Lock)?;

    if plain.len() < 4 {
        return Err(Fault::Inner);
    }
    let signed_len = u32::from_be_bytes([plain[0], plain[1], plain[2], plain[3]]) as usize;
    let end = 4usize.checked_add(signed_len).and_then(|x| x.checked_add(64)).ok_or(Fault::Inner)?;
    if end > plain.len() {
        return Err(Fault::Inner);
    }
    if plain[end..].iter().any(|b| *b != 0) {
        return Err(Fault::Padding);
    }
    let signed = plain[4..4 + signed_len].to_vec();
    let sig: [u8; 64] = plain[4 + signed_len..end].try_into().map_err(|_| Fault::Inner)?;
    if signed.len() < 1 + 16 * 3 + 8 + 1 + 4 || signed[0] != 1 {
        return Err(Fault::Inner);
    }
    let from: [u8; 16] = signed[1..17].try_into().map_err(|_| Fault::Inner)?;
    let to: [u8; 16] = signed[17..33].try_into().map_err(|_| Fault::Inner)?;
    let msg_id: [u8; 16] = signed[33..49].try_into().map_err(|_| Fault::Inner)?;
    let sent_ms = i64::from_be_bytes(signed[49..57].try_into().map_err(|_| Fault::Inner)?);
    let kind = signed[57];
    let body_len = u32::from_be_bytes(signed[58..62].try_into().map_err(|_| Fault::Inner)?) as usize;
    if to != *my_member || signed.len() != 62 + body_len {
        return Err(Fault::Inner);
    }
    let body = signed[62..].to_vec();
    Ok(Opened { inner: Inner { from, to, msg_id, sent_ms, kind, body }, signed, sig, enc: enc_bytes.to_vec(), suite: SUITE_1 })
}

impl Opened {
    /// Check the sender's signature (5.3) with its stored public key.
    pub fn verify(&self, sender_sign_pk: &[u8]) -> std::result::Result<(), Fault> {
        let pk: [u8; 32] = sender_sign_pk.try_into().map_err(|_| Fault::Signature)?;
        let vk = VerifyingKey::from_bytes(&pk).map_err(|_| Fault::Signature)?;
        let sig = Signature::from_bytes(&self.sig);
        vk.verify_strict(&sig_input(self.suite, &self.enc, &self.signed), &sig).map_err(|_| Fault::Signature)
    }
}
