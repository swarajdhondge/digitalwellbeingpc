//! Ed25519 signatures for the updates of the full install (Ed25519 with `ed25519-dalek`;
//! ML-DSA is a to-do for 3.1).
//!
//! The PUBLIC key is built into the service (`built_in_key`, from the build variable `PULSE_UPDATE_PUBKEY`, 64 hex digits). The PRIVATE key is a
//! 32 byte seed in a file that is never in git and never in the service; only the tool `pulse-sign` and the tests read a seed. A build with
//! no public key cannot update a full install: the update step then refuses every package.

use crate::sysupdate::{signed_message, Verifier};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

/// The length of a signature in bytes.
pub const SIGNATURE_LEN: usize = 64;

/// Checks a signature against one public key. `verify_strict` also refuses the weak public keys and the non-canonical signatures.
pub struct Ed25519Verifier {
    key: VerifyingKey,
}

impl Ed25519Verifier {
    pub fn from_public_bytes(bytes: &[u8]) -> Result<Ed25519Verifier, String> {
        let arr: [u8; 32] = bytes.try_into().map_err(|_| format!("a public key has 32 bytes, this one has {}", bytes.len()))?;
        let key = VerifyingKey::from_bytes(&arr).map_err(|e| format!("not a public key: {e}"))?;
        Ok(Ed25519Verifier { key })
    }

    pub fn from_hex(text: &str) -> Result<Ed25519Verifier, String> {
        Ed25519Verifier::from_public_bytes(&hex_decode(text.trim())?)
    }
}

impl Verifier for Ed25519Verifier {
    fn verify(&self, message: &[u8], signature: &[u8]) -> bool {
        let Ok(arr) = <[u8; SIGNATURE_LEN]>::try_from(signature) else {
            return false;
        };
        self.key.verify_strict(message, &Signature::from_bytes(&arr)).is_ok()
    }
}

/// The public key that this build trusts, from the build variable `PULSE_UPDATE_PUBKEY`. `None`: the build has no key (a development
/// build), and a full install of it cannot take an update.
pub fn built_in_key() -> Option<Result<Ed25519Verifier, String>> {
    option_env!("PULSE_UPDATE_PUBKEY").filter(|t| !t.trim().is_empty()).map(Ed25519Verifier::from_hex)
}

/// The public key (32 bytes) of a seed.
pub fn public_key(seed: &[u8; 32]) -> [u8; 32] {
    SigningKey::from_bytes(seed).verifying_key().to_bytes()
}

/// Sign a package: the signature covers the version text and the payload (`signed_message`).
pub fn sign(seed: &[u8; 32], version: &str, payload: &[u8]) -> [u8; SIGNATURE_LEN] {
    SigningKey::from_bytes(seed).sign(&signed_message(version, payload)).to_bytes()
}

pub fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn hex_decode(text: &str) -> Result<Vec<u8>, String> {
    if text.len() % 2 != 0 || !text.is_ascii() {
        return Err("a hex text has an even number of hex digits".to_string());
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).map_err(|_| format!("{:?} is not hex", &text[i..i + 2])))
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A new seed for each run: the SHA-256 of the clock, the process and a counter. For tests only; no key of a test is ever a real key.
    pub(crate) fn test_seed(label: &str) -> [u8; 32] {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let h = crate::sha256::hex_of(format!("{label}/{n}/{t}/{}", std::process::id()).as_bytes());
        hex_decode(&h).unwrap().try_into().unwrap()
    }

    #[test]
    fn a_good_signature_passes_and_every_change_fails() {
        let seed = test_seed("a");
        let v = Ed25519Verifier::from_public_bytes(&public_key(&seed)).unwrap();
        let sig = sign(&seed, "3.1.0", b"files");
        let msg = signed_message("3.1.0", b"files");
        assert!(v.verify(&msg, &sig));
        assert!(!v.verify(&signed_message("3.1.0", b"filez"), &sig), "changed payload");
        assert!(!v.verify(&signed_message("3.1.1", b"files"), &sig), "changed version");
        let mut bad = sig;
        bad[0] ^= 1;
        assert!(!v.verify(&msg, &bad), "changed signature");
        assert!(!v.verify(&msg, &sig[..63]), "short signature");
        assert!(!v.verify(&msg, &[]), "no signature");
    }

    #[test]
    fn a_signature_of_another_key_fails() {
        let (a, b) = (test_seed("a"), test_seed("b"));
        assert_ne!(a, b);
        let v = Ed25519Verifier::from_public_bytes(&public_key(&a)).unwrap();
        assert!(!v.verify(&signed_message("3.1.0", b"files"), &sign(&b, "3.1.0", b"files")));
    }

    #[test]
    fn the_hex_key_text_is_read_and_a_bad_one_is_refused() {
        let seed = test_seed("h");
        let hex = hex_of(&public_key(&seed));
        assert!(Ed25519Verifier::from_hex(&format!("{hex}\n")).is_ok());
        assert!(Ed25519Verifier::from_hex(&hex[..62]).is_err());
        assert!(Ed25519Verifier::from_hex("zz").is_err());
        assert!(Ed25519Verifier::from_hex("").is_err());
    }

    /// The release script `tools/release/sign` signs with `openssl`, not with `pulse-sign`. Ed25519 is deterministic (RFC 8032), so the
    /// two must make the same bytes. This vector was made by the openssl steps of the script (seed 00 01.. 1f, version `3.1.0`,
    /// payload `release payload`); the updater must accept it.
    #[test]
    fn the_signature_of_the_release_script_is_the_signature_of_this_code() {
        let seed: [u8; 32] = std::array::from_fn(|i| i as u8);
        assert_eq!(hex_of(&public_key(&seed)), "03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8");
        let by_script = hex_decode(
            "91ccde32fa46a5b10ec9d4228cdcb0fc988a1864e2fb03c84d12b4d8ebeb4ecccd825d138b90b6f57d33efc800b03db85bbc22f0e856af92c50b656d7969330e",
        )
        .unwrap();
        assert_eq!(sign(&seed, "3.1.0", b"release payload").to_vec(), by_script);
        let v = Ed25519Verifier::from_public_bytes(&public_key(&seed)).unwrap();
        assert!(v.verify(&signed_message("3.1.0", b"release payload"), &by_script));
    }
}
