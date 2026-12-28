//! Windows calls that read facts about a window and its program, for the name rules of `crate::names`.
//!
//! Window titles are read only for the one rule that needs them (`ApplicationFrameHost`) and never leave this
//! crate (system part rule 5).

use crate::names::{FileText, WindowFacts};
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{CloseHandle, HWND, INVALID_HANDLE_VALUE, RECT};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetDesktopWindow, GetForegroundWindow, GetShellWindow, GetWindowRect, GetWindowTextW,
    GetWindowThreadProcessId,
};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn from_wide(buf: &[u16]) -> String {
    let n = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n])
}

/// The full path of the program of a process (`MainModule.FileName` in 2.x). `None` when Windows refuses
/// (protected processes) or the process has ended.
pub fn image_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: plain call; a null result is handled.
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` holds `len` units; the call sets `len` to the units written.
    let ok = unsafe { QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) };
    // SAFETY: `h` was opened above and is closed once.
    unsafe { CloseHandle(h) };
    if ok == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

/// `Process.ProcessName` when the path cannot be read: the program file name from the process list, which any
/// process shows. `None` when the process is gone.
fn process_list_name(pid: u32) -> Option<String> {
    // SAFETY: plain call; the result is checked.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap.is_null() || snap == INVALID_HANDLE_VALUE {
        return None;
    }
    // SAFETY: all-zero is a valid PROCESSENTRY32W; dwSize is set as the call requires.
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut found = None;
    // SAFETY: `snap` is a valid snapshot and `entry` is a valid out pointer.
    let mut ok = unsafe { Process32FirstW(snap, &mut entry) };
    while ok != 0 {
        if entry.th32ProcessID == pid {
            found = Some(from_wide(&entry.szExeFile));
            break;
        }
        // SAFETY: as above.
        ok = unsafe { Process32NextW(snap, &mut entry) };
    }
    // SAFETY: `snap` was opened above and is closed once.
    unsafe { CloseHandle(snap) };
    found
}

/// The file name of a path without the folder and without a last `.exe` (what.NET calls `ProcessName`).
pub fn process_name_of(path_or_name: &str) -> String {
    let file = path_or_name.rsplit(['\\', '/']).next().unwrap_or(path_or_name);
    if file.len() >= 4 && file.is_char_boundary(file.len() - 4) && file[file.len() - 4..].eq_ignore_ascii_case(".exe") {
        file[..file.len() - 4].to_string()
    } else {
        file.to_string()
    }
}

pub fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: `pid` is a valid out pointer. A stale window handle makes the call give 0.
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    pid
}

fn window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: `buf` holds 256 units.
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if n <= 0 { String::new() } else { String::from_utf16_lossy(&buf[..n as usize]) }
}

fn window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    // SAFETY: `buf` holds 512 units.
    let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if n <= 0 { String::new() } else { String::from_utf16_lossy(&buf[..n as usize]) }
}

/// The facts of a window for the name rules. `None` when the window has no process (2.x: the session ends).
pub fn window_facts(hwnd: HWND) -> Option<WindowFacts> {
    if hwnd.is_null() {
        return None;
    }
    let pid = window_pid(hwnd);
    if pid == 0 {
        return None;
    }
    let path = image_path(pid);
    let process_name = match &path {
        Some(p) => process_name_of(p),
        None => process_name_of(&process_list_name(pid)?),
    };
    let class = window_class(hwnd);
    // The title is needed for the Store-app rule only.
    let title = if process_name.eq_ignore_ascii_case("ApplicationFrameHost") { window_title(hwnd) } else { String::new() };
    Some(WindowFacts { process_name, path: path.unwrap_or_default(), class, title })
}

/// `ActivityDetector.IsFullscreenAppActive` for a window: it is not the desktop or the shell window, and its
/// rectangle covers the whole monitor it is on.
pub fn is_fullscreen(hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return false;
    }
    // SAFETY: no arguments.
    let (desktop, shell) = unsafe { (GetDesktopWindow(), GetShellWindow()) };
    if hwnd == desktop || hwnd == shell {
        return false;
    }
    let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: `rect` is a valid out pointer.
    if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
        return false;
    }
    // SAFETY: plain call.
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    // SAFETY: all-zero is a valid MONITORINFO; cbSize is set as the call requires.
    let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
    // SAFETY: `info` is a valid out pointer with cbSize set.
    if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
        return false;
    }
    let m = info.rcMonitor;
    rect.left <= m.left && rect.top <= m.top && rect.right >= m.right && rect.bottom >= m.bottom
}

pub fn foreground_window() -> HWND {
    // SAFETY: no arguments.
    unsafe { GetForegroundWindow() }
}

// ---------------------------------------------------------------------------------------------------------------
// The version resource of a program file: the description and the product name (display names, 2.x AppNameService).

type CacheKey = (u64, i64);
static FILE_TEXT_CACHE: Mutex<Option<HashMap<String, (CacheKey, Option<FileText>)>>> = Mutex::new(None);

/// The version text of a program file, read when it is needed. The answer is kept for the same path while the
/// file's size and change time stay the same (the file is read again when it changes, as 2.x reads it at each
/// display). `None` when the file is not there (2.x: `File.Exists`).
pub fn read_file_text(path: &str) -> Option<FileText> {
    let meta = std::fs::metadata(path).ok()?;
    let stamp = (
        meta.len(),
        meta.modified()
            .ok()
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0),
    );
    if let Ok(mut guard) = FILE_TEXT_CACHE.lock() {
        let map = guard.get_or_insert_with(HashMap::new);
        if let Some((key, text)) = map.get(path) {
            if *key == stamp {
                return text.clone();
            }
        }
        let text = read_version_resource(path);
        if map.len() > 512 {
            map.clear();
        }
        map.insert(path.to_string(), (stamp, text.clone()));
        return text;
    }
    read_version_resource(path)
}

/// A file with no version resource gives empty text (as.NET `FileVersionInfo` does), not `None`.
fn read_version_resource(path: &str) -> Option<FileText> {
    let wpath = wide(path);
    let mut handle = 0u32;
    // SAFETY: `wpath` is NUL-terminated; `handle` is a valid out pointer.
    let size = unsafe { GetFileVersionInfoSizeW(wpath.as_ptr(), &mut handle) };
    if size == 0 {
        return Some(FileText::default());
    }
    let mut data = vec![0u8; size as usize];
    // SAFETY: `data` holds `size` bytes.
    if unsafe { GetFileVersionInfoW(wpath.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
        return Some(FileText::default());
    }
    // The languages of the file first, then English as fallbacks.
    let mut langs: Vec<String> = Vec::new();
    let mut ptr: *mut c_void = null_mut();
    let mut len = 0u32;
    let trans = wide("\\VarFileInfo\\Translation");
    // SAFETY: `data` is a version block; out pointers are valid.
    if unsafe { VerQueryValueW(data.as_ptr().cast(), trans.as_ptr(), &mut ptr, &mut len) } != 0 && len >= 4 {
        let words = len as usize / 4;
        for i in 0..words {
            // SAFETY: the block holds `len` bytes of (language, code page) pairs of u16.
            let (lang, cp) = unsafe { (*(ptr as *const u16).add(i * 2), *(ptr as *const u16).add(i * 2 + 1)) };
            langs.push(format!("{lang:04x}{cp:04x}"));
        }
    }
    for fallback in ["040904b0", "040904e4", "000004b0"] {
        if !langs.iter().any(|l| l == fallback) {
            langs.push(fallback.to_string());
        }
    }
    let query = |name: &str| -> Option<String> {
        for lang in &langs {
            let sub = wide(&format!("\\StringFileInfo\\{lang}\\{name}"));
            let mut p: *mut c_void = null_mut();
            let mut n = 0u32;
            // SAFETY: as above.
            if unsafe { VerQueryValueW(data.as_ptr().cast(), sub.as_ptr(), &mut p, &mut n) } != 0 && n > 0 && !p.is_null() {
                // SAFETY: the value is a NUL-terminated UTF-16 string of `n` units inside the block.
                let units = unsafe { std::slice::from_raw_parts(p as *const u16, n as usize) };
                let text = from_wide(units);
                if !text.trim().is_empty() {
                    return Some(text);
                }
            }
        }
        None
    };
    Some(FileText { description: query("FileDescription"), product: query("ProductName") })
}

// ---------------------------------------------------------------------------------------------------------------
// Idle: milliseconds since the last keyboard or mouse input (spec 2.3, 2.x `WindowsIdleTimeHelper`).

/// `GetLastInputInfo` against `GetTickCount`. Both are 32 bit and wrap together, so a wrapping subtraction is right.
pub fn idle_ms() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: `info` is a valid LASTINPUTINFO with cbSize set, as the call requires.
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return None;
    }
    // SAFETY: no arguments, no side effects.
    let now = unsafe { GetTickCount() };
    Some(u64::from(now.wrapping_sub(info.dwTime)))
}
