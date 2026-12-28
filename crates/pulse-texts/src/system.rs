//! The display language of the system, for a user who left the language setting empty ("follow the system").

/// A language tag such as `de-DE`, or an empty text when the system does not say.
pub fn system_language() -> String {
    #[cfg(windows)]
    {
        windows_language()
    }
    #[cfg(not(windows))]
    {
        // The first of these that is set decides, as the C library does. "C" and "POSIX" mean no language.
        for name in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Some(v) = std::env::var(name).ok().filter(|v| !v.is_empty()) {
                // "de_DE.UTF-8@euro" -> "de-DE"
                let tag = v.split(['.', '@']).next().unwrap_or("");
                if tag == "C" || tag == "POSIX" {
                    return String::new();
                }
                return tag.replace('_', "-");
            }
        }
        String::new()
    }
}

#[cfg(windows)]
fn windows_language() -> String {
    use windows_sys::Win32::Globalization::{GetUserDefaultUILanguage, LCIDToLocaleName, LOCALE_ALLOW_NEUTRAL_NAMES};
    let mut buffer = [0u16; 85];
    // SAFETY: the buffer is 85 UTF-16 units (LOCALE_NAME_MAX_LENGTH) and the call gets its length.
    let len = unsafe { LCIDToLocaleName(u32::from(GetUserDefaultUILanguage()), buffer.as_mut_ptr(), buffer.len() as i32, LOCALE_ALLOW_NEUTRAL_NAMES) };
    if len <= 1 { String::new() } else { String::from_utf16_lossy(&buffer[..len as usize - 1]) }
}
