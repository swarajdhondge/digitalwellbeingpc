//! Website time as in 2.x (the project notes section 5): every 7 s, when the front window is a browser, read the
//! address bar through UI Automation and report the host name. No extension, no window title, only the front window.
//!
//! - Chromium browsers (chrome, msedge, brave, opera, vivaldi): the element with the class name `OmniboxViewViews`, its
//!   `ValuePattern`.
//! - Firefox: the element with the automation id `urlbar-input`, its `ValuePattern`.
//! - Only the host leaves this file, cut by the 2.x rules (`pulse_core::websites::host::cut_host`): never a path or a query.
//! - A report is sent when the browser or the host differs from the last report; when the front window is no browser (or no
//!   address bar is found) a report with no host ends the last one.
//!
//! UI Automation is a COM interface that `windows-sys` does not declare, so the three interfaces used are written by hand
//! (slot numbers from `UIAutomationClient.h`), as for Core Audio. No new crate and no new feature flag. The thread is its own
//! (`pulse-websites`), in the MTA, as Microsoft advises for UI Automation clients. A read of a very large page can be slow
//! (2.x has the same weak spot): the thread is stopped by `stop`, which waits for the read in progress.

use super::com::{ComGuard, Hresult, Iface, failed, guid, hr_text, slot};
use super::process;
use super::ui::Shared;
use crate::names::app_key_of_window;
use pulse_core::websites::host::cut_host;
use pulse_sys::SysEventKind;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{HWND, SysAllocString, SysFreeString, SysStringLen};
use windows_sys::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows_sys::Win32::UI::Accessibility::{
    TreeScope_Descendants, UIA_AutomationIdPropertyId, UIA_ClassNamePropertyId, UIA_ValuePatternId,
};

/// The poll of 2.x (`WebsiteUsageService.cs:16`).
const POLL: Duration = Duration::from_secs(7);

/// `CLSID_CUIAutomation`
const CLSID_CUI_AUTOMATION: GUID = guid(0xFF48DBA4, 0x60EF, 0x4201, [0xAA, 0x87, 0x54, 0x10, 0x3E, 0xEF, 0x59, 0x4E]);
/// `IID_IUIAutomation`
const IID_IUI_AUTOMATION: GUID = guid(0x30CBE57D, 0xD9D0, 0x452A, [0xAB, 0x13, 0x7A, 0xC5, 0xAC, 0x48, 0x25, 0xEE]);
/// `IID_IUIAutomationValuePattern`
const IID_VALUE_PATTERN: GUID = guid(0xA94CD8B1, 0x0844, 0x4CD6, [0x9D, 0x2D, 0x64, 0x05, 0x37, 0xAB, 0x39, 0xE9]);

// Slots count IUnknown's three (0 QueryInterface, 1 AddRef, 2 Release), in the order of `UIAutomationClient.h`.
// IUIAutomation: 6 ElementFromHandle, 23 CreatePropertyCondition.
const AUTOMATION_ELEMENT_FROM_HANDLE: usize = 6;
const AUTOMATION_CREATE_PROPERTY_CONDITION: usize = 23;
// IUIAutomationElement: 5 FindFirst, 16 GetCurrentPattern.
const ELEMENT_FIND_FIRST: usize = 5;
const ELEMENT_GET_CURRENT_PATTERN: usize = 16;
// IUIAutomationValuePattern: 4 get_CurrentValue.
const VALUE_PATTERN_GET_CURRENT_VALUE: usize = 4;

const VT_BSTR: u16 = 8;

/// A VARIANT (24 bytes on x86_64 and ARM64): the type, three reserved words and a 16 byte union. Passed by value, which the
/// Windows ABI does by a hidden pointer, as `extern "system"` does for a `repr(C)` struct of this size.
// Windows reads the whole struct; Rust reads only `vt` and sets the rest.
#[allow(dead_code)]
#[repr(C)]
struct Variant {
    vt: u16,
    reserved: [u16; 3],
    data: [u64; 2],
}

/// Which browser is in front and how its address bar is found.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Class name `OmniboxViewViews`.
    Chromium,
    /// Automation id `urlbar-input`.
    Firefox,
}

/// The browsers of 2.x (`BrowserTabInspector.cs:32-35`), by the process name in lower case. Brave, Opera and Vivaldi are
/// inferred in 2.x, not verified: the same here.
fn kind_of(process_name: &str) -> Option<Kind> {
    match process_name.to_ascii_lowercase().as_str() {
        "chrome" | "msedge" | "brave" | "opera" | "vivaldi" => Some(Kind::Chromium),
        "firefox" => Some(Kind::Firefox),
        _ => None,
    }
}

/// The text of a BSTR, and the string freed.
///
/// # Safety
/// `b` must be null or a BSTR that the caller owns.
unsafe fn take_bstr(b: *mut u16) -> String {
    if b.is_null() {
        return String::new();
    }
    // SAFETY: by the contract above, `b` is a BSTR: its length is read, then the units, then it is freed once.
    unsafe {
        let n = SysStringLen(b) as usize;
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(b, n));
        SysFreeString(b);
        text
    }
}

struct Reader {
    automation: Iface,
}

impl Reader {
    fn new() -> Result<Reader, Hresult> {
        let mut raw: *mut c_void = null_mut();
        // SAFETY: the class and interface ids are the documented ones; `raw` is a valid out pointer.
        let hr = unsafe { CoCreateInstance(&CLSID_CUI_AUTOMATION, null_mut(), CLSCTX_INPROC_SERVER, &IID_IUI_AUTOMATION, &mut raw) };
        if failed(hr) || raw.is_null() { Err(if failed(hr) { hr } else { -1 }) } else { Ok(Reader { automation: Iface(raw) }) }
    }

    /// The text of the address bar of a browser window, or `None` when no address bar is found. `Err` is a fault of UI Automation.
    fn address(&self, hwnd: HWND, kind: Kind) -> Result<Option<String>, Hresult> {
        type ElementFromHandle = unsafe extern "system" fn(*mut c_void, HWND, *mut *mut c_void) -> Hresult;
        type CreateProperty = unsafe extern "system" fn(*mut c_void, i32, Variant, *mut *mut c_void) -> Hresult;
        type FindFirst = unsafe extern "system" fn(*mut c_void, i32, *mut c_void, *mut *mut c_void) -> Hresult;
        type GetPattern = unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> Hresult;
        type GetValue = unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> Hresult;

        let a = self.automation.0;
        let mut root: *mut c_void = null_mut();
        // SAFETY: slot 6 of IUIAutomation is `ElementFromHandle(UIA_HWND, IUIAutomationElement**)`.
        let hr = unsafe { slot::<ElementFromHandle>(a, AUTOMATION_ELEMENT_FROM_HANDLE)(a, hwnd, &mut root) };
        if failed(hr) {
            return Err(hr);
        }
        if root.is_null() {
            return Ok(None);
        }
        let root = Iface(root);

        let (property, wanted) = match kind {
            Kind::Chromium => (UIA_ClassNamePropertyId, "OmniboxViewViews"),
            Kind::Firefox => (UIA_AutomationIdPropertyId, "urlbar-input"),
        };
        let wide: Vec<u16> = wanted.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `wide` is NUL terminated; the BSTR is owned by the variant and freed below.
        let bstr = unsafe { SysAllocString(wide.as_ptr()) };
        let value = Variant { vt: VT_BSTR, reserved: [0; 3], data: [bstr as usize as u64, 0] };
        let mut condition: *mut c_void = null_mut();
        // SAFETY: slot 23 of IUIAutomation is `CreatePropertyCondition(PROPERTYID, VARIANT, IUIAutomationCondition**)`; the
        // call copies the variant, so the BSTR is freed here after it.
        let hr = unsafe { slot::<CreateProperty>(a, AUTOMATION_CREATE_PROPERTY_CONDITION)(a, property, value, &mut condition) };
        // SAFETY: `bstr` was made above and is freed once.
        unsafe { SysFreeString(bstr) };
        if failed(hr) {
            return Err(hr);
        }
        let condition = Iface(condition);

        let mut found: *mut c_void = null_mut();
        // SAFETY: slot 5 of IUIAutomationElement is `FindFirst(TreeScope, IUIAutomationCondition*, IUIAutomationElement**)`.
        let hr = unsafe { slot::<FindFirst>(root.0, ELEMENT_FIND_FIRST)(root.0, TreeScope_Descendants, condition.0, &mut found) };
        if failed(hr) {
            return Err(hr);
        }
        if found.is_null() {
            return Ok(None);
        }
        let found = Iface(found);

        let mut unknown: *mut c_void = null_mut();
        // SAFETY: slot 16 of IUIAutomationElement is `GetCurrentPattern(PATTERNID, IUnknown**)`.
        let hr = unsafe { slot::<GetPattern>(found.0, ELEMENT_GET_CURRENT_PATTERN)(found.0, UIA_ValuePatternId, &mut unknown) };
        if failed(hr) {
            return Err(hr);
        }
        if unknown.is_null() {
            return Ok(None);
        }
        let pattern = Iface(unknown).query(&IID_VALUE_PATTERN)?;
        let mut text: *mut u16 = null_mut();
        // SAFETY: slot 4 of IUIAutomationValuePattern is `get_CurrentValue(BSTR*)`; the BSTR is ours to free.
        let hr = unsafe { slot::<GetValue>(pattern.0, VALUE_PATTERN_GET_CURRENT_VALUE)(pattern.0, &mut text) };
        if failed(hr) {
            return Err(hr);
        }
        // SAFETY: `text` is a BSTR that this call owns.
        Ok(Some(unsafe { take_bstr(text) }))
    }
}

/// What was last reported: the browser and whether a host was given.
struct Last {
    browser: String,
    host: Option<String>,
}

/// The thread that reads the address bar. `stop` and `drop` may both be called, and more than once.
pub(crate) struct Watcher {
    stop: Option<Sender<()>>,
    join: Option<JoinHandle<()>>,
}

impl Watcher {
    /// Start the thread. `Err` says why UI Automation could not start; no thread is left behind.
    pub fn start(shared: Arc<Shared>) -> Result<Watcher, String> {
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let join = std::thread::Builder::new()
            .name("pulse-websites".into())
            .spawn(move || {
                let _com = match ComGuard::init() {
                    Ok(g) => g,
                    Err(hr) => {
                        let _ = ready_tx.send(Err(format!("COM did not start ({})", hr_text(hr))));
                        return;
                    }
                };
                let reader = match Reader::new() {
                    Ok(r) => r,
                    Err(hr) => {
                        let _ = ready_tx.send(Err(format!("UI Automation did not start ({})", hr_text(hr))));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(()));
                let mut last: Option<Last> = None;
                let mut failing = false;
                // The first read is at once: 2.x polls at its start, then every 7 s.
                let mut wait = Duration::ZERO;
                loop {
                    match stop_rx.recv_timeout(wait) {
                        Err(RecvTimeoutError::Timeout) => {}
                        Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                    }
                    wait = POLL;
                    match read_front(&reader) {
                        Ok(read) => {
                            failing = false;
                            report(&shared, &mut last, read);
                        }
                        Err(hr) => {
                            // One line for each run of failures, not one every 7 seconds.
                            if !failing {
                                failing = true;
                                eprintln!("pulse-helper: the address bar could not be read ({})", hr_text(hr));
                            }
                        }
                    }
                }
                // The site in progress ends with the watch (the setting went off, or the session locked).
                report(&shared, &mut last, None);
            })
            .map_err(|e| format!("the website thread did not start: {e}"))?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Watcher { stop: Some(stop_tx), join: Some(join) }),
            Ok(Err(why)) => {
                let _ = join.join();
                Err(why)
            }
            Err(_) => {
                let _ = join.join();
                Err("the website thread ended at once".to_string())
            }
        }
    }

    /// End the thread. A second call does nothing.
    pub fn stop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
        }
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop();
    }
}

/// What one poll saw: the key of the front browser and its host, or `None` when no browser is in front.
type Read = Option<(String, Option<String>)>;

/// One poll: the front window, and when it is a browser, its address bar.
fn read_front(reader: &Reader) -> Result<Read, Hresult> {
    let hwnd = process::foreground_window();
    let Some(facts) = process::window_facts(hwnd) else { return Ok(None) };
    let Some(kind) = kind_of(&facts.process_name) else { return Ok(None) };
    let Some(key) = app_key_of_window(&facts) else { return Ok(None) };
    let host = match reader.address(hwnd, kind)? {
        Some(text) => cut_host(&text),
        None => None,
    };
    Ok(Some((key.as_str().to_string(), host)))
}

/// Send a report when the browser or the host changed since the last one. No browser in front ends the last report.
fn report(shared: &Shared, last: &mut Option<Last>, read: Read) {
    match read {
        Some((browser, host)) => {
            // A report for another browser first ends the one of the last browser.
            if let Some(l) = last.as_ref() {
                if l.browser != browser && l.host.is_some() {
                    shared.push_now(SysEventKind::Site { browser: l.browser.clone(), host: None });
                }
            }
            let same = last.as_ref().is_some_and(|l| l.browser == browser && l.host == host);
            let nothing_before = last.is_none() && host.is_none();
            if !same && !nothing_before {
                shared.push_now(SysEventKind::Site { browser: browser.clone(), host: host.clone() });
            }
            *last = Some(Last { browser, host });
        }
        None => {
            if let Some(l) = last.take() {
                if l.host.is_some() {
                    shared.push_now(SysEventKind::Site { browser: l.browser, host: None });
                }
            }
        }
    }
}
