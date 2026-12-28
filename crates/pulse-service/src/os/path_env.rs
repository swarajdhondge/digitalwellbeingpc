//! The user's PATH in the registry: `HKCU\Environment`, value `Path`. The text logic is `crate::path_entry`;
//! this file reads the value, keeps its type and its `%VARIABLES%`, writes it back only when the text changed, and tells
//! Windows that the environment changed (so new terminals see it). The same steps as 2.x `CommandLinePath.Update`.
//!
//! Raw C bindings from `windows-sys`; each `unsafe` block says why it is sound.

use std::io;
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE,
    REG_EXPAND_SZ, REG_SZ,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE};

const ENVIRONMENT_KEY: &str = "Environment";
const PATH_VALUE: &str = "Path";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn win_err(what: &str, code: u32) -> io::Error {
    io::Error::other(format!("{what} failed: Windows error {code}"))
}

/// The text with `%VARIABLES%` filled in by Windows. The same text when it cannot be done.
pub fn expand(text: &str) -> String {
    let src = wide(text);
    // SAFETY: `src` is NUL-terminated; a null buffer with size 0 asks for the size needed.
    let need = unsafe { ExpandEnvironmentStringsW(src.as_ptr(), null_mut(), 0) };
    if need == 0 {
        return text.to_string();
    }
    let mut buf = vec![0u16; need as usize];
    // SAFETY: `buf` holds `need` units, the size that Windows asked for.
    let got = unsafe { ExpandEnvironmentStringsW(src.as_ptr(), buf.as_mut_ptr(), need) };
    if got == 0 || got > need {
        return text.to_string();
    }
    String::from_utf16_lossy(&buf[..(got as usize).saturating_sub(1)])
}

/// Read the value as stored (variables not filled in) and its type. `None`: there is no value.
fn read_path(key: HKEY) -> io::Result<Option<(String, u32)>> {
    let name = wide(PATH_VALUE);
    let mut kind = 0u32;
    let mut size = 0u32;
    // SAFETY: `key` is open for reading; a null data pointer asks for the size.
    let rc = unsafe { RegQueryValueExW(key, name.as_ptr(), null(), &mut kind, null_mut(), &mut size) };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if rc != 0 {
        return Err(win_err("reading the PATH value", rc));
    }
    if kind != REG_SZ && kind != REG_EXPAND_SZ {
        return Err(io::Error::other(format!("the PATH value has the type {kind}, not a text")));
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2) + 1];
    let mut size2 = (buf.len() * 2) as u32;
    // SAFETY: `buf` holds `size2` bytes; the value is read without filling in variables (the call never does).
    let rc = unsafe { RegQueryValueExW(key, name.as_ptr(), null(), &mut kind, buf.as_mut_ptr().cast::<u8>(), &mut size2) };
    if rc != 0 {
        return Err(win_err("reading the PATH value", rc));
    }
    let units = (size2 as usize / 2).min(buf.len());
    let text = String::from_utf16_lossy(&buf[..units]);
    Ok(Some((text.trim_end_matches('\0').to_string(), kind)))
}

/// Change the PATH of this user with `change(old text)`. Writes only when the text differs. Returns whether it wrote.
pub fn update(change: impl Fn(Option<&str>) -> String) -> io::Result<bool> {
    let key_name = wide(ENVIRONMENT_KEY);
    let mut key: HKEY = null_mut();
    // SAFETY: NUL-terminated key name; `key` is a valid out pointer; null class, security attributes and disposition.
    let rc = unsafe {
        RegCreateKeyExW(HKEY_CURRENT_USER, key_name.as_ptr(), 0, null(), 0, KEY_QUERY_VALUE | KEY_SET_VALUE, null(), &mut key, null_mut())
    };
    if rc != 0 {
        return Err(win_err("opening HKCU\\Environment", rc));
    }
    let result: io::Result<bool> = (|| {
        let old = read_path(key)?;
        let old_text = old.as_ref().map(|(t, _)| t.as_str());
        let new_text = change(old_text);
        if new_text == old_text.unwrap_or("") {
            return Ok(false);
        }
        // Keep the type of the value (usually REG_EXPAND_SZ). A new value is REG_EXPAND_SZ, as 2.x writes it.
        let kind = old.map_or(REG_EXPAND_SZ, |(_, k)| k);
        let name = wide(PATH_VALUE);
        let data = wide(&new_text);
        // SAFETY: `key` is open for writing; `data` holds `len` UTF-16 units with the end mark.
        let rc = unsafe { RegSetValueExW(key, name.as_ptr(), 0, kind, data.as_ptr().cast::<u8>(), (data.len() * 2) as u32) };
        if rc != 0 {
            return Err(win_err("writing the PATH value", rc));
        }
        Ok(true)
    })();
    // SAFETY: `key` came from RegCreateKeyExW and is closed once.
    unsafe { RegCloseKey(key) };
    if matches!(result, Ok(true)) {
        broadcast_environment_change();
    }
    result
}

/// Tell Explorer (and the terminals that it starts) that the environment changed. A hung program does not hold this up.
fn broadcast_environment_change() {
    let what = wide(ENVIRONMENT_KEY);
    let mut result = 0usize;
    // SAFETY: `what` is NUL-terminated and lives through the call; the call waits 5 seconds at most for each window.
    unsafe {
        SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, what.as_ptr() as isize, SMTO_ABORTIFHUNG, 5000, &mut result);
    }
}

/// Put the folder of the program on the PATH of this user, once (2.x rule: other entries are never rewritten).
pub fn add(folder: &Path) -> io::Result<bool> {
    let folder = folder.display().to_string();
    update(|old| crate::path_entry::with_folder(old, &folder, &expand))
}

/// Remove the folder from the PATH of this user.
pub fn remove(folder: &Path) -> io::Result<bool> {
    let folder = folder.display().to_string();
    update(|old| crate::path_entry::without_folder(old, &folder, &expand))
}
