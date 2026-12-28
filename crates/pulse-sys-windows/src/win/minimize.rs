//! Minimize an app (spec 2.11; 2.x calls it Block). Port of `WindowEnforcement.TryMinimizeWindow`: minimize the
//! window, wait 200 ms, and if it is still in front minimize it by force and look again.

use super::process;
use super::ui::Shared;
use crate::names::app_key_of_window;
use pulse_sys::SysEventKind;
use pulse_types::helper::CommandOutcome;
use pulse_types::model::AppKey;
use std::sync::Arc;
use std::time::Duration;
use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GetWindow, IsIconic, IsWindowVisible, SW_FORCEMINIMIZE, SW_MINIMIZE, ShowWindow,
};

unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> i32 {
    // SAFETY: `lparam` is the address of the Vec that `top_level_windows` passes, alive during the call.
    let list = unsafe { &mut *(lparam as *mut Vec<HWND>) };
    // SAFETY: plain calls on a window handle that EnumWindows gave.
    if unsafe { IsWindowVisible(hwnd) } != 0 && unsafe { GetWindow(hwnd, GW_OWNER) }.is_null() {
        list.push(hwnd);
    }
    1
}

fn top_level_windows() -> Vec<HWND> {
    let mut list: Vec<HWND> = Vec::new();
    // SAFETY: `collect` has the callback signature and `list` outlives the call.
    unsafe { EnumWindows(Some(collect), (&mut list as *mut Vec<HWND>) as LPARAM) };
    list
}

fn key_of(hwnd: HWND) -> Option<AppKey> {
    process::window_facts(hwnd).and_then(|f| app_key_of_window(&f))
}

/// The window to minimize: the front window when it belongs to the app, else the first open window of the app.
fn find_window(app: &AppKey) -> Option<HWND> {
    let front = process::foreground_window();
    if !front.is_null() && key_of(front).as_ref() == Some(app) {
        return Some(front);
    }
    top_level_windows()
        .into_iter()
        // SAFETY: plain call.
        .filter(|h| unsafe { IsIconic(*h) } == 0)
        .find(|h| key_of(*h).as_ref() == Some(app))
}

/// Do it on a short thread (the waits are 200 ms each) and send the late `CommandResult`.
pub(crate) fn start(shared: Arc<Shared>, command_id: u64, app: AppKey) {
    let result = std::thread::Builder::new().name("pulse-minimize".into()).spawn({
        let shared = shared.clone();
        move || {
            let (outcome, detail) = match find_window(&app) {
                None => (CommandOutcome::Failed, "no window of that app is open".to_string()),
                Some(hwnd) => {
                    let still_front = |h: HWND| process::foreground_window() == h;
                    // SAFETY: plain calls on a window handle.
                    unsafe { ShowWindow(hwnd, SW_MINIMIZE) };
                    std::thread::sleep(Duration::from_millis(200));
                    if still_front(hwnd) {
                        // SAFETY: as above.
                        unsafe { ShowWindow(hwnd, SW_FORCEMINIMIZE) };
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    if still_front(hwnd) {
                        (CommandOutcome::Failed, "the app stayed in front (an elevated or full screen app)".to_string())
                    } else {
                        (CommandOutcome::Done, String::new())
                    }
                }
            };
            shared.push_now(SysEventKind::CommandResult { command_id, outcome, detail });
        }
    });
    if let Err(e) = result {
        shared.push_now(SysEventKind::CommandResult {
            command_id,
            outcome: CommandOutcome::Failed,
            detail: format!("the minimize thread did not start: {e}"),
        });
    }
}
