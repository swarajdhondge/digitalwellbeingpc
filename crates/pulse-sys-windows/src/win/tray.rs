//! The tray icon (`spec/system-part.md` 2.9): the notification area icon with the tooltip of the service and
//! the menu of the approved design (`tray_menu.rs`).
//!
//! Everything here runs on the UI thread (`ui.rs`), the one thread with a message loop. The helper loop gives a state
//! to [`super::ui::Shared::set_tray`], which posts `WM_APP_TRAY`; the icon changes only then, never on a timer (the
//! helper does not poll). A click on an item becomes a `TrayAction` event, a double click or "Open Pulse" a `TrayOpen`
//! event; the helper loop sends the first as `sys.tray_action` and starts the shell for the second.

use super::ui::{Shared, WM_APP};
use crate::tray_menu::{self, Choice, Entry};
use pulse_sys::{SysEventKind, SysItem};
use pulse_types::helper::{CommandOutcome, DoTrayState, TrayStatus};
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW, NOTIFYICONDATAW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos, PostMessageW,
    RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu, HICON, ICONINFO,
};

/// Posted by `Shared::set_tray`: a new state is waiting.
pub(crate) const WM_APP_TRAY: u32 = WM_APP + 4;
/// The callback message of the icon: `lparam` is the mouse message.
pub(crate) const WM_TRAY_ICON: u32 = WM_APP + 5;

const ICON_ID: u32 = 1;
const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIF_MESSAGE: u32 = 0x1;
const NIF_ICON: u32 = 0x2;
const NIF_TIP: u32 = 0x4;
const WM_NULL: u32 = 0;
const WM_LBUTTONDBLCLK: u32 = 0x0203;
const WM_RBUTTONUP: u32 = 0x0205;
const MF_STRING: u32 = 0x0;
const MF_GRAYED: u32 = 0x1;
const MF_DISABLED: u32 = 0x2;
const MF_SEPARATOR: u32 = 0x800;
const TPM_RIGHTBUTTON: u32 = 0x2;
const TPM_NONOTIFY: u32 = 0x80;
const TPM_RETURNCMD: u32 = 0x100;
/// The tooltip of Windows: 127 UTF-16 units and the end mark.
const TIP_UNITS: usize = 127;

/// The number that Windows gives the "the taskbar was made again" message (Explorer restarted). 0 until registered.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

struct Tray {
    shared: Arc<Shared>,
    /// The icon is in the notification area.
    added: bool,
    state: Option<DoTrayState>,
    /// One icon for each status (recording, paused, attention), made when first needed and destroyed at the end.
    icons: [HICON; 3],
}

thread_local! {
    // Only the UI thread touches this: the window procedure runs on it.
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

/// Called once by the UI thread, with its window made.
pub(crate) fn init(shared: Arc<Shared>) {
    // SAFETY: NUL-terminated name.
    let msg = unsafe { RegisterWindowMessageW(super::process::wide("TaskbarCreated").as_ptr()) };
    TASKBAR_CREATED.store(msg, Ordering::SeqCst);
    TRAY.with(|c| *c.borrow_mut() = Some(Tray { shared, added: false, state: None, icons: [null_mut(); 3] }));
}

pub(crate) fn is_taskbar_created(msg: u32) -> bool {
    let known = TASKBAR_CREATED.load(Ordering::SeqCst);
    known != 0 && msg == known
}

fn status_index(status: TrayStatus) -> usize {
    match status {
        TrayStatus::Recording => 0,
        TrayStatus::Paused => 1,
        _ => 2,
    }
}

/// A round icon in the colour of the status, 32 by 32, with a soft edge (a 32 bit bitmap with an alpha channel).
fn make_icon(status: TrayStatus) -> HICON {
    let (r, g, b) = match status {
        TrayStatus::Recording => (0x1F_u8, 0x9D_u8, 0x8F_u8),
        TrayStatus::Paused => (0x8A, 0x94, 0x99),
        _ => (0xE0, 0x9F, 0x1F),
    };
    const N: usize = 32;
    let mut pixels = vec![0u8; N * N * 4];
    for y in 0..N {
        for x in 0..N {
            let (dx, dy) = (x as f32 + 0.5 - 16.0, y as f32 + 0.5 - 16.0);
            let d = (dx * dx + dy * dy).sqrt();
            let alpha = (14.0 - d).clamp(0.0, 1.0);
            let i = (y * N + x) * 4;
            // B, G, R, A.
            pixels[i] = b;
            pixels[i + 1] = g;
            pixels[i + 2] = r;
            pixels[i + 3] = (alpha * 255.0) as u8;
        }
    }
    let mask = vec![0u8; N * N / 8];
    // SAFETY: the buffers hold 32 by 32 pixels of 32 bits and 32 by 32 bits; Windows copies them.
    unsafe {
        let color = CreateBitmap(N as i32, N as i32, 1, 32, pixels.as_ptr().cast());
        let mask_bmp = CreateBitmap(N as i32, N as i32, 1, 1, mask.as_ptr().cast());
        let info = ICONINFO { fIcon: 1, xHotspot: 0, yHotspot: 0, hbmMask: mask_bmp, hbmColor: color };
        let icon = CreateIconIndirect(&info);
        DeleteObject(color);
        DeleteObject(mask_bmp);
        icon
    }
}

impl Tray {
    fn icon(&mut self, status: TrayStatus) -> HICON {
        let i = status_index(status);
        if self.icons[i].is_null() {
            self.icons[i] = make_icon(status);
        }
        self.icons[i]
    }
}

fn icon_data(hwnd: HWND, icon: HICON, tooltip: &str) -> NOTIFYICONDATAW {
    // SAFETY: all-zero is a valid NOTIFYICONDATAW; the fields that matter are set below.
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = ICON_ID;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY_ICON;
    nid.hIcon = icon;
    for (slot, unit) in nid.szTip.iter_mut().zip(tooltip.encode_utf16().take(TIP_UNITS)) {
        *slot = unit;
    }
    nid
}

fn notify(message: u32, nid: &NOTIFYICONDATAW) -> bool {
    // SAFETY: `nid` is filled in with its size; the window of `hWnd` belongs to this thread.
    unsafe { Shell_NotifyIconW(message, nid) != 0 }
}

/// A new state is waiting (`WM_APP_TRAY`): show it, and report the result of the command.
pub(crate) fn apply(hwnd: HWND) {
    TRAY.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(t) = guard.as_mut() else { return };
        let Some(state) = t.shared.take_tray() else { return };
        let icon = t.icon(state.status);
        let nid = icon_data(hwnd, icon, &state.tooltip);
        // A change of a icon that Windows lost (Explorer ended) fails: then it is added again.
        let ok = if t.added { notify(NIM_MODIFY, &nid) || notify(NIM_ADD, &nid) } else { notify(NIM_ADD, &nid) };
        t.added = ok;
        let command_id = state.command_id;
        t.state = Some(state);
        if ok && !icon.is_null() {
            t.shared.push_now(SysEventKind::CommandResult { command_id, outcome: CommandOutcome::Done, detail: String::new() });
        } else {
            let text = "Windows would not show the Pulse icon in the notification area.".to_string();
            t.shared.push_now(SysEventKind::Error { item: SysItem::Tray, text: text.clone() });
            t.shared.push_now(SysEventKind::CommandResult { command_id, outcome: CommandOutcome::Failed, detail: text });
        }
    });
}

/// Explorer started again (the taskbar was made new): put the icon back.
pub(crate) fn taskbar_created(hwnd: HWND) {
    TRAY.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(t) = guard.as_mut() else { return };
        t.added = false;
        let Some(state) = t.state.clone() else { return };
        let icon = t.icon(state.status);
        t.added = notify(NIM_ADD, &icon_data(hwnd, icon, &state.tooltip));
        if !t.added {
            t.shared.push_now(SysEventKind::Error { item: SysItem::Tray, text: "The Pulse icon could not be put back after Windows made the taskbar again.".to_string() });
        }
    });
}

/// A mouse message for the icon. Left click does nothing; a double click opens Pulse; a right click shows the menu.
pub(crate) fn on_icon_message(hwnd: HWND, lparam: isize) {
    match (lparam & 0xFFFF) as u32 {
        WM_RBUTTONUP => show_menu(hwnd),
        WM_LBUTTONDBLCLK => {
            let shared = TRAY.with(|c| c.borrow().as_ref().map(|t| t.shared.clone()));
            if let Some(s) = shared {
                s.push_now(SysEventKind::TrayOpen);
            }
        }
        _ => {}
    }
}

fn show_menu(hwnd: HWND) {
    // The state is copied out first: the menu loop below handles other messages (the hook, the timers) that must find
    // the thread local free.
    let Some((state, shared)) = TRAY.with(|c| c.borrow().as_ref().and_then(|t| t.state.clone().map(|s| (s, t.shared.clone())))) else {
        return;
    };
    let tag = if state.language.is_empty() { pulse_texts::system_language() } else { state.language.clone() };
    let language = pulse_texts::resolve(&tag);
    let entries = tray_menu::build(&state, language);
    // SAFETY: a menu of this thread; it is destroyed below. Item texts are NUL-terminated and copied by Windows.
    let chosen = unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            shared.push_now(SysEventKind::Error { item: SysItem::Tray, text: "Windows would not make the tray menu.".to_string() });
            return;
        }
        for entry in &entries {
            match entry {
                Entry::Separator => {
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                }
                Entry::Header(text) => {
                    AppendMenuW(menu, MF_STRING | MF_GRAYED | MF_DISABLED, 0, super::process::wide(text).as_ptr());
                }
                Entry::Item { id, text, .. } => {
                    AppendMenuW(menu, MF_STRING, usize::from(*id), super::process::wide(text).as_ptr());
                }
            }
        }
        let mut at = POINT { x: 0, y: 0 };
        GetCursorPos(&mut at);
        // The window must be in front, or the menu does not close when a person clicks elsewhere (Windows rule).
        SetForegroundWindow(hwnd);
        let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, at.x, at.y, 0, hwnd, null());
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        picked
    };
    let Ok(id) = u16::try_from(chosen) else { return };
    match tray_menu::choice_of(&entries, id) {
        Some(Choice::Open) => shared.push_now(SysEventKind::TrayOpen),
        Some(Choice::OpenAt(page)) => shared.push_now(SysEventKind::TrayOpenAt(page)),
        Some(Choice::Action(action, confirm_id)) => shared.push_now(SysEventKind::TrayAction { action, confirm_id }),
        None => {}
    }
}

/// Take the icon away and free the icons (the UI thread is ending).
pub(crate) fn remove(hwnd: HWND) {
    TRAY.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(t) = guard.as_mut() else { return };
        if t.added {
            let nid = icon_data(hwnd, null_mut(), "");
            notify(NIM_DELETE, &nid);
            t.added = false;
        }
        for icon in &mut t.icons {
            if !icon.is_null() {
                // SAFETY: made by CreateIconIndirect on this thread; destroyed once.
                unsafe { DestroyIcon(*icon) };
                *icon = null_mut();
            }
        }
    });
}
