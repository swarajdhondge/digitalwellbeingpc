//! Developer mode and the read keys (door E.7).
//!
//! One small file in the data folder holds the mode and the keys. A key is shown once, when it is made. The file keeps only
//! its SHA-256 (the key is 256 random bits, so a plain hash is enough: there is nothing to guess). The local web address of
//! the card (the bridge) asks `DevKeys::verify` for each request; it is not built yet (it waits for the).

use pulse_types::developer::KeyInfo;
use pulse_types::model::Stamp;
use pulse_update::sha256::hex_of;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The file name in the data folder.
pub const FILE_NAME: &str = "developer.json";
/// The most keys at one time.
pub const MAX_KEYS: usize = 10;
/// The longest label, in characters.
pub const MAX_LABEL_CHARS: usize = 60;
/// The text that starts every key, so a person and a secret scanner can see what it is.
const KEY_PREFIX: &str = "pulse_rk_";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct KeyRecord {
    id: String,
    label: String,
    /// SHA-256 of the key, as 64 hex digits.
    hash: String,
    created_utc_ms: i64,
    created_offset_min: i32,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct FileData {
    #[serde(default)]
    developer: bool,
    #[serde(default)]
    keys: Vec<KeyRecord>,
    /// The local web address (door E.9): the person switched it on. It runs only while developer mode is on too.
    #[serde(default)]
    bridge: bool,
    /// The port of the local web address; 0 means the default (`crate::bridge::DEFAULT_PORT`).
    #[serde(default)]
    bridge_port: u16,
}

/// Why a key could not be made.
#[derive(Debug, PartialEq, Eq)]
pub enum MakeError {
    TooMany,
    BadLabel,
}

pub struct DevKeys {
    path: PathBuf,
    data: FileData,
}

impl DevKeys {
    /// Read the file. No file means developer mode off and no keys. A file that cannot be read gives an error: the caller
    /// logs it and starts with the safe state (off, no keys).
    pub fn load(data_dir: &Path) -> Result<DevKeys, String> {
        let path = data_dir.join(FILE_NAME);
        let data = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("{FILE_NAME} is not valid: {e}"))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => FileData::default(),
            Err(e) => return Err(format!("{FILE_NAME} could not be read: {e}")),
        };
        Ok(DevKeys { path, data })
    }

    /// The safe state, with the file path for later writes.
    pub fn off(data_dir: &Path) -> DevKeys {
        DevKeys { path: data_dir.join(FILE_NAME), data: FileData::default() }
    }

    pub fn developer(&self) -> bool {
        self.data.developer
    }

    /// The person switched the local web address on (it runs only with developer mode on).
    pub fn bridge_on(&self) -> bool {
        self.data.bridge
    }

    pub fn bridge_port(&self) -> u16 {
        if self.data.bridge_port == 0 { crate::bridge::DEFAULT_PORT } else { self.data.bridge_port }
    }

    /// Switch the local web address on or off, or pick its port; a `None` leaves that part as it is.
    pub fn set_bridge(&mut self, on: Option<bool>, port: Option<u16>) -> Result<(), String> {
        let (b, p) = (self.data.bridge, self.data.bridge_port);
        if let Some(on) = on {
            self.data.bridge = on;
        }
        if let Some(port) = port {
            self.data.bridge_port = port;
        }
        self.save().inspect_err(|_| {
            self.data.bridge = b;
            self.data.bridge_port = p;
        })
    }

    /// Write the file, whole, through a temporary file (a crash leaves the old file or the new one).
    fn save(&self) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(&self.data).map_err(|e| e.to_string())?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, &text).map_err(|e| format!("could not write {FILE_NAME}: {e}"))?;
        restrict(&tmp);
        std::fs::rename(&tmp, &self.path).map_err(|e| format!("could not replace {FILE_NAME}: {e}"))
    }

    pub fn set_developer(&mut self, on: bool) -> Result<(), String> {
        let before = self.data.developer;
        self.data.developer = on;
        self.save().inspect_err(|_| self.data.developer = before)
    }

    /// Make a key. Returns the record's id and the key itself; the key is not kept.
    pub fn create(&mut self, label: &str, at: Stamp) -> Result<Result<(String, String), MakeError>, String> {
        let label = label.trim();
        if label.is_empty() || label.chars().count() > MAX_LABEL_CHARS || label.chars().any(char::is_control) {
            return Ok(Err(MakeError::BadLabel));
        }
        if self.data.keys.len() >= MAX_KEYS {
            return Ok(Err(MakeError::TooMany));
        }
        let key = format!("{KEY_PREFIX}{}", crate::os::random_hex(32).map_err(|e| format!("no random source: {e}"))?);
        let id = crate::os::random_hex(4).map_err(|e| format!("no random source: {e}"))?;
        self.data.keys.push(KeyRecord {
            id: id.clone(),
            label: label.to_string(),
            hash: hex_of(key.as_bytes()),
            created_utc_ms: at.utc_ms,
            created_offset_min: at.offset_min,
        });
        if let Err(e) = self.save() {
            self.data.keys.pop();
            return Err(e);
        }
        Ok(Ok((id, key)))
    }

    pub fn list(&self) -> Vec<KeyInfo> {
        self.data
            .keys
            .iter()
            .map(|k| KeyInfo {
                id: k.id.clone(),
                label: k.label.clone(),
                created_at: Stamp { utc_ms: k.created_utc_ms, offset_min: k.created_offset_min },
            })
            .collect()
    }

    /// Remove a key. Returns false when no key has the id.
    pub fn revoke(&mut self, id: &str) -> Result<bool, String> {
        let Some(at) = self.data.keys.iter().position(|k| k.id == id) else { return Ok(false) };
        let gone = self.data.keys.remove(at);
        if let Err(e) = self.save() {
            self.data.keys.insert(at, gone);
            return Err(e);
        }
        Ok(true)
    }

    /// Does this key work now? A key works only while developer mode is on and the key is not revoked. The compare takes the
    /// same time wherever the hashes differ.
    pub fn verify(&self, key: &str) -> bool {
        if !self.data.developer {
            return false;
        }
        let hash = hex_of(key.as_bytes());
        let mut found = false;
        for k in &self.data.keys {
            found |= crate::ids::same_secret(&k.hash, &hash);
        }
        found
    }
}

/// Only the owner may read the file (the hashes are not secret, but nobody else needs them).
#[cfg(unix)]
fn restrict(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
}

#[cfg(not(unix))]
fn restrict(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn at() -> Stamp {
        Stamp { utc_ms: 1_797_000_000_000, offset_min: 330 }
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pulse-devkeys-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).expect("dir");
        d
    }

    #[test]
    fn a_key_is_shown_once_and_only_its_hash_is_kept() {
        let d = dir("hash");
        let mut k = DevKeys::load(&d).expect("load");
        let (id, key) = k.create("script", at()).expect("save").expect("made");
        assert!(key.starts_with(KEY_PREFIX));
        let text = std::fs::read_to_string(d.join(FILE_NAME)).expect("file");
        assert!(!text.contains(&key), "the file holds the key");
        assert!(text.contains(&hex_of(key.as_bytes())));
        assert_eq!(k.list()[0].id, id);
        // A new load reads the same keys, and the key works only with developer mode on.
        let mut again = DevKeys::load(&d).expect("load");
        assert!(!again.verify(&key));
        again.set_developer(true).expect("save");
        assert!(DevKeys::load(&d).expect("load").verify(&key));
        assert!(!again.verify("pulse_rk_wrong"));
        assert!(again.revoke(&id).expect("save"));
        assert!(!DevKeys::load(&d).expect("load").verify(&key));
        assert!(!again.revoke(&id).expect("save"));
    }

    #[test]
    fn the_label_and_the_count_are_checked() {
        let d = dir("limits");
        let mut k = DevKeys::off(&d);
        assert_eq!(k.create("  ", at()).expect("ok"), Err(MakeError::BadLabel));
        assert_eq!(k.create(&"x".repeat(MAX_LABEL_CHARS + 1), at()).expect("ok"), Err(MakeError::BadLabel));
        for i in 0..MAX_KEYS {
            assert!(k.create(&format!("k{i}"), at()).expect("ok").is_ok());
        }
        assert_eq!(k.create("one more", at()).expect("ok"), Err(MakeError::TooMany));
    }

    #[test]
    fn a_broken_file_is_an_error() {
        let d = dir("broken");
        std::fs::write(d.join(FILE_NAME), b"{ nope").expect("write");
        assert!(DevKeys::load(&d).is_err());
    }
}
