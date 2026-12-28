//! App icons (the door's `apps.icon` and the helper's `sys.app_icon`). The picture travels as base64 text in the JSON line.
//! No paths ever leave the helper: only the image bytes and their type.

use crate::model::*;

/// The longest image that the service keeps for one app, in bytes (after the base64 is read). A 48 by 48 icon is under 10 kB.
pub const ICON_MAX_BYTES: usize = 131_072;
pub const MIME_PNG: &str = "image/png";
pub const MIME_SVG: &str = "image/svg+xml";

// apps.icon
req_struct! { pub struct AppsIconParams { app: AppKey ; } }
params_struct! {
    /// The icon of one app. `found` is false when Pulse has no icon for it: then the other fields are null and a face draws
    /// the first letter of the name.
    pub struct AppsIconResult {
        pub app: AppKey,
        pub found: bool,
        /// `image/png` or `image/svg+xml`.
        #[serde(rename = "type")]
        pub mime: Option<String>,
        /// The image bytes as base64 text.
        pub data: Option<String>,
        /// The length of the image in bytes.
        pub size: Option<u32>,
    }
}

/// sys.app_icon: the helper sends the icon of an app the first time that app is in front (once for each app and helper run).
/// Written by hand because the field `type` needs a rename, which `req_struct!` does not take.
#[derive(Debug, Clone, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
#[cfg_attr(feature = "strict", serde(deny_unknown_fields))]
pub struct SysAppIconParams {
    pub app: AppKey,
    #[serde(rename = "type")]
    pub mime: String,
    pub data: String,
    pub mono_ms: u64,
}

/// Is this a picture that the door keeps: a PNG, or an SVG that starts with a tag?
pub fn is_image(mime: &str, bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() > ICON_MAX_BYTES {
        return false;
    }
    match mime {
        MIME_PNG => bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
        MIME_SVG => {
            let text = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).to_string();
            text.trim_start_matches('\u{feff}').trim_start().starts_with('<') && text.contains("<svg")
        }
        _ => false,
    }
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

/// Standard base64 with padding. `None` for any other text.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if bytes.len() % 4 != 0 {
        return None;
    }
    let groups = bytes.len() / 4;
    let mut out = Vec::with_capacity(groups * 3);
    for (i, chunk) in bytes.chunks(4).enumerate() {
        let pad = chunk.iter().rev().take_while(|c| **c == b'=').count();
        if pad > 2 || (pad > 0 && i != groups - 1) {
            return None;
        }
        let mut n: u32 = 0;
        for (j, c) in chunk.iter().enumerate() {
            let v = if j >= 4 - pad { 0 } else { B64.iter().position(|b| b == c)? as u32 };
            n = (n << 6) | v;
        }
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips() {
        for (raw, text) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg==")] {
            assert_eq!(base64_encode(raw.as_bytes()), text);
            assert_eq!(base64_decode(text).as_deref(), Some(raw.as_bytes()));
        }
        assert!(base64_decode("Zm9").is_none());
        assert!(base64_decode("Zm=v").is_none());
        assert!(base64_decode("Zm9v!A==").is_none());
    }

    #[test]
    fn only_png_and_svg_pass() {
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0];
        assert!(is_image(MIME_PNG, &png));
        assert!(!is_image(MIME_PNG, b"GIF89a"));
        assert!(is_image(MIME_SVG, b"<?xml version=\"1.0\"?><svg xmlns=\"x\"/>"));
        assert!(!is_image(MIME_SVG, b"hello <svg"));
        assert!(!is_image("image/jpeg", &png));
        assert!(!is_image(MIME_PNG, &[]));
        assert!(!is_image(MIME_PNG, &vec![0x89; ICON_MAX_BYTES + 1]));
    }
}
