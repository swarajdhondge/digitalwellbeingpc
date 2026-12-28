//! App icons: `sys.app_icon` (the helper sends the icon of an app the first time the app is in front) and `apps.icon` (a face asks
//! for it). The helper runs as the user and knows the program path, so the service never reads a program file and never learns a
//! path: it only keeps the image bytes. The brain thread does no search and no long file work: one memory lookup, and for a miss
//! one small file (an icon is at most `ICON_MAX_BYTES`) from the data folder `icons/u<user>`.
//!
//! The memory cache is capped by count and by bytes; the oldest entry goes first. The files are the copy that survives a restart,
//! so the icons of apps that are not in front after a start still show. A face gets `found: false` for an app with no icon and draws
//! the first letter.

use super::calls::{parse, to_value};
use super::*;
use crate::errors::{CallResult, DoorError};
use pulse_types::icon::{base64_decode, base64_encode, is_image, AppsIconParams, AppsIconResult, SysAppIconParams, ICON_MAX_BYTES, MIME_PNG, MIME_SVG};
use std::collections::{HashMap, VecDeque};

/// At most this many icons in memory.
const MAX_ENTRIES: usize = 512;
/// At most this many bytes of images in memory.
const MAX_BYTES: usize = 8 * 1024 * 1024;
/// The longest app key that has a file (the file name is the key in hex; longer keys stay in memory only).
const MAX_KEY_FILE: usize = 100;

#[derive(Default)]
pub(crate) struct IconCache {
    /// (user store id, app key) -> (type, image bytes)
    map: HashMap<(i64, String), (&'static str, Vec<u8>)>,
    order: VecDeque<(i64, String)>,
    bytes: usize,
}

impl IconCache {
    fn get(&self, user: i64, app: &str) -> Option<(&'static str, &[u8])> {
        self.map.get(&(user, app.to_string())).map(|(m, d)| (*m, d.as_slice()))
    }

    fn put(&mut self, user: i64, app: &str, mime: &'static str, data: Vec<u8>) {
        let key = (user, app.to_string());
        if let Some((_, old)) = self.map.remove(&key) {
            self.bytes -= old.len();
            self.order.retain(|k| k != &key);
        }
        self.bytes += data.len();
        self.map.insert(key.clone(), (mime, data));
        self.order.push_back(key);
        while self.map.len() > MAX_ENTRIES || self.bytes > MAX_BYTES {
            let Some(oldest) = self.order.pop_front() else { break };
            if let Some((_, d)) = self.map.remove(&oldest) {
                self.bytes -= d.len();
            }
        }
    }

    /// Drop every icon of one user.
    fn forget_user(&mut self, user: i64) {
        self.map.retain(|(u, _), _| *u != user);
        self.order.retain(|(u, _)| *u != user);
        self.bytes = self.map.values().map(|(_, d)| d.len()).sum();
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }
}

fn static_mime(mime: &str) -> Option<&'static str> {
    match mime {
        MIME_PNG => Some(MIME_PNG),
        MIME_SVG => Some(MIME_SVG),
        _ => None,
    }
}

fn hex(key: &str) -> Option<String> {
    (key.len() <= MAX_KEY_FILE).then(|| key.bytes().map(|b| format!("{b:02x}")).collect())
}

impl Brain {
    fn icons_dir(&self) -> PathBuf {
        self.data_dir.join("icons").join(format!("u{}", self.user.store_id))
    }

    /// `sys.app_icon`: keep the icon of an app (memory, and a file when it is new or changed).
    pub(crate) fn call_sys_app_icon(&mut self, _conn: ConnId, p: SysAppIconParams) -> CallResult {
        let mime = static_mime(&p.mime).ok_or_else(|| DoorError::bad_field("bad_value", "type"))?;
        let data = base64_decode(&p.data).ok_or_else(|| DoorError::bad_field("bad_value", "data"))?;
        if !is_image(mime, &data) {
            return Err(DoorError::bad_field("bad_value", "data"));
        }
        let user = self.user.store_id;
        let same = self.icons.get(user, p.app.as_str()).is_some_and(|(m, d)| m == mime && d == data.as_slice());
        if !same {
            self.write_icon_file(p.app.as_str(), mime, &data);
            self.icons.put(user, p.app.as_str(), mime, data);
        }
        Ok(serde_json::json!({}))
    }

    /// Best effort: a failed write is logged and the icon stays in memory.
    fn write_icon_file(&self, app: &str, mime: &str, data: &[u8]) {
        let Some(name) = hex(app) else { return };
        let dir = self.icons_dir();
        let ext = if mime == MIME_SVG { "svg" } else { "png" };
        let result = std::fs::create_dir_all(&dir).and_then(|()| {
            // The other type of the same app must not stay behind.
            let other = dir.join(format!("{name}.{}", if ext == "svg" { "png" } else { "svg" }));
            match std::fs::remove_file(&other) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            std::fs::write(dir.join(format!("{name}.{ext}")), data)
        });
        if let Err(e) = result {
            self.log.error("icons: could not keep an icon file", Some(&e));
        }
    }

    fn read_icon_file(&self, app: &str) -> Option<(&'static str, Vec<u8>)> {
        let name = hex(app)?;
        let dir = self.icons_dir();
        for (ext, mime) in [("png", MIME_PNG), ("svg", MIME_SVG)] {
            let path = dir.join(format!("{name}.{ext}"));
            match std::fs::metadata(&path) {
                Ok(m) if m.is_file() && m.len() > 0 && m.len() <= ICON_MAX_BYTES as u64 => match std::fs::read(&path) {
                    Ok(d) if is_image(mime, &d) => return Some((mime, d)),
                    Ok(_) => {}
                    Err(e) => self.log.error("icons: could not read an icon file", Some(&e)),
                },
                _ => {}
            }
        }
        None
    }

    /// `data.delete_all`: the icons show which apps are installed, so they go with the data: the memory cache of this user and
    /// the folder `icons/u<user>`. A failure is logged; the icons are only a copy and come back when an app is in front.
    pub(crate) fn forget_icons(&mut self) {
        self.icons.forget_user(self.user.store_id);
        match std::fs::remove_dir_all(self.icons_dir()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => self.log.error("icons: could not delete the icon files", Some(&e)),
            _ => {}
        }
    }

    /// `apps.icon`.
    pub(crate) fn apps_icon_call(&mut self, params: Value) -> CallResult {
        let p: AppsIconParams = parse(params)?;
        let user = self.user.store_id;
        if self.icons.get(user, p.app.as_str()).is_none() {
            if let Some((mime, data)) = self.read_icon_file(p.app.as_str()) {
                self.icons.put(user, p.app.as_str(), mime, data);
            }
        }
        let found = self.icons.get(user, p.app.as_str());
        to_value(&AppsIconResult {
            app: p.app.clone(),
            found: found.is_some(),
            mime: found.map(|(m, _)| m.to_string()),
            data: found.map(|(_, d)| base64_encode(d)),
            size: found.map(|(_, d)| d.len() as u32),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_drops_the_oldest_over_its_caps() {
        let mut c = IconCache::default();
        for i in 0..(MAX_ENTRIES + 10) {
            c.put(1, &format!("app{i}"), MIME_PNG, vec![1; 10]);
        }
        assert_eq!(c.len(), MAX_ENTRIES);
        assert!(c.get(1, "app0").is_none());
        assert!(c.get(1, &format!("app{}", MAX_ENTRIES + 9)).is_some());
        // The same app again replaces the entry and keeps the byte count right.
        c.put(1, "app20", MIME_PNG, vec![2; 30]);
        c.put(1, "app20", MIME_PNG, vec![3; 20]);
        assert_eq!(c.bytes, (MAX_ENTRIES - 1) * 10 + 20);
        // The cap on bytes.
        let mut big = IconCache::default();
        for i in 0..100 {
            big.put(1, &format!("b{i}"), MIME_PNG, vec![0; ICON_MAX_BYTES]);
        }
        assert!(big.bytes <= MAX_BYTES);
        // Two users do not share an entry.
        assert!(c.get(2, "app20").is_none());
    }

    #[test]
    fn forgetting_a_user_drops_only_that_user() {
        let mut c = IconCache::default();
        c.put(1, "code", MIME_PNG, vec![1; 10]);
        c.put(2, "code", MIME_PNG, vec![1; 7]);
        c.forget_user(1);
        assert!(c.get(1, "code").is_none());
        assert!(c.get(2, "code").is_some());
        assert_eq!((c.len(), c.bytes), (1, 7));
    }

    #[test]
    fn a_file_name_is_the_key_in_hex() {
        assert_eq!(hex("code").as_deref(), Some("636f6465"));
        assert!(hex(&"x".repeat(MAX_KEY_FILE + 1)).is_none());
    }
}
