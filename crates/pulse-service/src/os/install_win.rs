//! The registry of the current user, for the hooks of the installer: the Run value `Pulse`, the notification keys
//! under `HKCU\Software\Classes`, and the PATH value of `HKCU\Environment`. Raw C bindings from `windows-sys`. The logic (what
//! to rewrite and what to remove) is in `pulse_update::hook_work`, which a macOS test machine tests; this file only reads and writes.

use pulse_update::hook_work::{Entries, PathText};
use pulse_update::uninstall::{ENVIRONMENT_KEY, PATH_VALUE, RUN_KEY, RUN_VALUE};
use std::io;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ, REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn win_err(what: &str, code: u32) -> io::Error {
    io::Error::other(format!("{what} failed: Windows error {code}"))
}

/// An open key of `HKEY_CURRENT_USER`, closed when dropped.
struct Key(HKEY);

impl Key {
    /// `None` when the key is not there.
    fn open(subkey: &str, access: u32) -> io::Result<Option<Key>> {
        Key::open_in(HKEY_CURRENT_USER, subkey, access)
    }

    fn open_in(root: HKEY, subkey: &str, access: u32) -> io::Result<Option<Key>> {
        let name = wide(subkey);
        let mut key: HKEY = null_mut();
        // SAFETY: a NUL-terminated name and a valid out pointer.
        let rc = unsafe { RegOpenKeyExW(root, name.as_ptr(), 0, access, &mut key) };
        match rc {
            0 => Ok(Some(Key(key))),
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
            e => Err(win_err("RegOpenKeyExW", e)),
        }
    }

    fn create(subkey: &str) -> io::Result<Key> {
        let name = wide(subkey);
        let mut key: HKEY = null_mut();
        // SAFETY: a NUL-terminated name, a valid out pointer, null class, security attributes and disposition.
        let rc = unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, name.as_ptr(), 0, null(), 0, KEY_SET_VALUE, null(), &mut key, null_mut()) };
        if rc != 0 {
            return Err(win_err("RegCreateKeyExW", rc));
        }
        Ok(Key(key))
    }

    /// A string value and its type; `None` when there is no such value.
    fn read(&self, value: &str) -> io::Result<Option<(String, u32)>> {
        let name = wide(value);
        let mut kind = 0u32;
        let mut size = 0u32;
        // SAFETY: the key is open; a NUL-terminated name; null data asks only for the size.
        let rc = unsafe { RegQueryValueExW(self.0, name.as_ptr(), null(), &mut kind, null_mut(), &mut size) };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if rc != 0 {
            return Err(win_err("RegQueryValueExW", rc));
        }
        if kind != REG_SZ && kind != REG_EXPAND_SZ {
            return Err(io::Error::other(format!("the value {value} is not a text (type {kind})")));
        }
        let mut buf = vec![0u16; (size as usize).div_ceil(2) + 1];
        let mut got = (buf.len() * 2) as u32;
        // SAFETY: `buf` holds `got` bytes; the key is open.
        let rc = unsafe { RegQueryValueExW(self.0, name.as_ptr(), null(), &mut kind, buf.as_mut_ptr().cast::<u8>(), &mut got) };
        if rc != 0 {
            return Err(win_err("RegQueryValueExW", rc));
        }
        let units = (got as usize / 2).min(buf.len());
        let end = buf[..units].iter().position(|&c| c == 0).unwrap_or(units);
        Ok(Some((String::from_utf16_lossy(&buf[..end]), kind)))
    }

    fn write(&self, value: &str, text: &str, kind: u32) -> io::Result<()> {
        let name = wide(value);
        let data = wide(text);
        // SAFETY: the key is open for writing; `data` holds `len` UTF-16 units with the end mark.
        let rc = unsafe { RegSetValueExW(self.0, name.as_ptr(), 0, kind, data.as_ptr().cast::<u8>(), (data.len() * 2) as u32) };
        if rc != 0 {
            return Err(win_err("RegSetValueExW", rc));
        }
        Ok(())
    }

    fn delete_value(&self, value: &str) -> io::Result<()> {
        let name = wide(value);
        // SAFETY: the key is open for writing and the name is NUL-terminated.
        let rc = unsafe { RegDeleteValueW(self.0, name.as_ptr()) };
        if rc == 0 || rc == ERROR_FILE_NOT_FOUND { Ok(()) } else { Err(win_err("RegDeleteValueW", rc)) }
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the key came from a successful open or create and is closed once.
        unsafe { RegCloseKey(self.0) };
    }
}

/// The registry of the current user.
pub struct UserRegistry;

impl Entries for UserRegistry {
    fn run_value(&self) -> io::Result<Option<String>> {
        match Key::open(RUN_KEY, KEY_QUERY_VALUE)? {
            Some(k) => Ok(k.read(RUN_VALUE)?.map(|(t, _)| t)),
            None => Ok(None),
        }
    }

    fn set_run_value(&mut self, command: &str) -> io::Result<()> {
        Key::create(RUN_KEY)?.write(RUN_VALUE, command, REG_SZ)
    }

    fn delete_run_value(&mut self) -> io::Result<()> {
        match Key::open(RUN_KEY, KEY_SET_VALUE)? {
            Some(k) => k.delete_value(RUN_VALUE),
            None => Ok(()),
        }
    }

    fn delete_key(&mut self, subkey: &str) -> io::Result<()> {
        let name = wide(subkey);
        // SAFETY: a NUL-terminated name under HKEY_CURRENT_USER.
        let rc = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, name.as_ptr()) };
        if rc == 0 || rc == ERROR_FILE_NOT_FOUND || rc == ERROR_PATH_NOT_FOUND { Ok(()) } else { Err(win_err("RegDeleteTreeW", rc)) }
    }

    fn path_value(&self) -> io::Result<Option<PathText>> {
        match Key::open(ENVIRONMENT_KEY, KEY_QUERY_VALUE)? {
            Some(k) => Ok(k.read(PATH_VALUE)?.map(|(text, kind)| PathText { text, expandable: kind == REG_EXPAND_SZ })),
            None => Ok(None),
        }
    }

    fn set_path_value(&mut self, v: &PathText) -> io::Result<()> {
        Key::create(ENVIRONMENT_KEY)?.write(PATH_VALUE, &v.text, if v.expandable { REG_EXPAND_SZ } else { REG_SZ })?;
        // Tell the programs that run (the shell of the desktop and new terminals) that the environment changed. A program that
        // hangs must not hold the uninstall: the call gives up after 2 s for each window.
        let area = wide("Environment");
        let mut result = 0usize;
        // SAFETY: HWND_BROADCAST with a NUL-terminated string as the LPARAM, as the documentation of WM_SETTINGCHANGE says.
        unsafe { SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, area.as_ptr() as isize, SMTO_ABORTIFHUNG, 2000, &mut result) };
        Ok(())
    }

    fn expand(&self, text: &str) -> String {
        let src = wide(text);
        // SAFETY: a NUL-terminated source; null destination asks for the size.
        let need = unsafe { ExpandEnvironmentStringsW(src.as_ptr(), null_mut(), 0) };
        if need == 0 {
            return text.to_string();
        }
        let mut buf = vec![0u16; need as usize];
        // SAFETY: `buf` holds `need` units.
        let got = unsafe { ExpandEnvironmentStringsW(src.as_ptr(), buf.as_mut_ptr(), need) };
        if got == 0 || got > need {
            return text.to_string();
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }
}

/// The id of the WebView2 runtime in the registry (the key of the Evergreen runtime).
const WEBVIEW2_CLIENT: &str = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";

/// Whether the WebView2 runtime is on this PC (the screen shell needs it; Windows 10 may not have it). The runtime writes
/// its version `pv` under `EdgeUpdate\Clients` in the machine hive (64-bit PC: the 32-bit view) or in the user's hive.
pub fn webview2_installed() -> bool {
    let places: [(HKEY, String); 3] = [
        (HKEY_LOCAL_MACHINE, format!(r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{WEBVIEW2_CLIENT}")),
        (HKEY_LOCAL_MACHINE, format!(r"SOFTWARE\Microsoft\EdgeUpdate\Clients\{WEBVIEW2_CLIENT}")),
        (HKEY_CURRENT_USER, format!(r"Software\Microsoft\EdgeUpdate\Clients\{WEBVIEW2_CLIENT}")),
    ];
    places.iter().any(|(root, sub)| {
        Key::open_in(*root, sub, KEY_QUERY_VALUE)
            .ok()
            .flatten()
            .and_then(|k| k.read("pv").ok().flatten())
            .is_some_and(|(v, _)| !v.is_empty() && v != "0.0.0.0")
    })
}

/// The profile folder of an account, from its SID text, in the registry of the PC (`ProfileList`). `None`: no such profile, or the
/// text is not a SID. The service of the full version uses it to find the light data folder of the person who asks.
pub fn profile_dir(sid: &str) -> io::Result<Option<std::path::PathBuf>> {
    if sid.is_empty() || !sid.chars().all(|c| c == 'S' || c == '-' || c.is_ascii_digit()) {
        return Ok(None);
    }
    let sub = format!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\{sid}");
    let Some(key) = Key::open_in(HKEY_LOCAL_MACHINE, &sub, KEY_QUERY_VALUE)? else { return Ok(None) };
    let Some((text, _)) = key.read("ProfileImagePath")? else { return Ok(None) };
    if text.is_empty() {
        return Ok(None);
    }
    Ok(Some(std::path::PathBuf::from(UserRegistry.expand(&text))))
}

const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
/// The name of the MSI of the full version (`installer/windows/Pulse.wxs`, `Package Name`).
const FULL_DISPLAY_NAME: &str = "Pulse (full version)";

/// The product code of the installed full version, found by its display name in the machine's list of programs.
fn full_product_code() -> io::Result<Option<String>> {
    use windows_sys::Win32::System::Registry::{KEY_ENUMERATE_SUB_KEYS, RegEnumKeyExW};
    let Some(root) = Key::open_in(HKEY_LOCAL_MACHINE, UNINSTALL_KEY, KEY_ENUMERATE_SUB_KEYS | KEY_QUERY_VALUE)? else { return Ok(None) };
    let mut index = 0u32;
    loop {
        let mut buf = [0u16; 256];
        let mut len = buf.len() as u32;
        // SAFETY: the key is open for enumeration; `buf` holds `len` units; the other out pointers are null, which the call allows.
        let rc = unsafe { RegEnumKeyExW(root.0, index, buf.as_mut_ptr(), &mut len, null_mut(), null_mut(), null_mut(), null_mut()) };
        if rc == 259 {
            return Ok(None); // ERROR_NO_MORE_ITEMS
        }
        if rc != 0 {
            return Err(win_err("RegEnumKeyExW", rc));
        }
        index += 1;
        let name = String::from_utf16_lossy(&buf[..len as usize]);
        let code_shaped = name.starts_with('{') && name.ends_with('}') && name.chars().all(|c| c.is_ascii_hexdigit() || matches!(c, '{' | '}' | '-'));
        if !code_shaped {
            continue;
        }
        if let Some(k) = Key::open_in(HKEY_LOCAL_MACHINE, &format!(r"{UNINSTALL_KEY}\{name}"), KEY_QUERY_VALUE)? {
            if k.read("DisplayName")?.is_some_and(|(t, _)| t == FULL_DISPLAY_NAME) {
                return Ok(Some(name));
            }
        }
    }
}

/// Start `msiexec /x <product code> /qn` as a process of its own, or, when that cannot be done, set the service to disabled and stop it.
pub fn remove_full_install() -> Result<&'static str, String> {
    use std::os::windows::process::CommandExt;
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let system32 = std::path::Path::new(&system).join("System32");
    let detached = |mut cmd: std::process::Command| {
        // DETACHED_PROCESS | CREATE_NO_WINDOW
        cmd.creation_flags(0x0000_0008 | 0x0800_0000).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn()
    };
    let removed = match full_product_code() {
        Ok(Some(code)) => {
            let mut cmd = std::process::Command::new(system32.join("msiexec.exe"));
            cmd.args(["/x", &code, "/qn", "/norestart"]);
            detached(cmd).map(|_| "uninstall started").map_err(|e| format!("msiexec did not start: {e}"))
        }
        Ok(None) => Err("the full version is not in the list of programs".to_string()),
        Err(e) => Err(format!("the list of programs could not be read: {e}")),
    };
    match removed {
        Ok(how) => Ok(how),
        Err(first) => {
            // The service is stopped and disabled: it cannot run beside the light version after the next start either.
            let mut cmd = std::process::Command::new(system32.join("cmd.exe"));
            cmd.args(["/c", "sc.exe config PulseService start= disabled && sc.exe stop PulseService"]);
            detached(cmd).map(|_| "service disabled and stopped").map_err(|e| format!("{first}; and the service could not be disabled: {e}"))
        }
    }
}

const MOVE_KEY: &str = r"SOFTWARE\Pulse3\Move";
const MOVE_VALUE: &str = "Token";

/// The token of the move (`installer/windows/Pulse.wxs`: the elevated install writes the property `PULSE_MOVE_TOKEN` here, and the key
/// is open to SYSTEM and Administrators only). True and the value is deleted when `presented` is that token; false when there is none or
/// it is another text (nothing is deleted then, so a wrong call cannot spend the token).
pub fn spend_move_token(presented: &str) -> io::Result<bool> {
    let Some(key) = Key::open_in(HKEY_LOCAL_MACHINE, MOVE_KEY, KEY_QUERY_VALUE | KEY_SET_VALUE)? else { return Ok(false) };
    let Some((stored, _)) = key.read(MOVE_VALUE)? else { return Ok(false) };
    if stored.is_empty() || !crate::light_move::tokens_equal(&stored, presented) {
        return Ok(false);
    }
    key.delete_value(MOVE_VALUE)?;
    Ok(true)
}
