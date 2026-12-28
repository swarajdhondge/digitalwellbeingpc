//! The system's own focus mode, "Focus" of Windows 11 (`spec/system-part.md` 2.13). It is
//! `Windows.UI.Shell.FocusSessionManager`, a WinRT class that 2.x used the same way (`WindowsFocusIntegration.cs`,
//! rows 75 and 76 of the checklist): read and react only. Pulse never switches the focus mode of Windows on or off.
//!
//! No `windows` crate: the two interfaces are declared by hand, as `toast.rs` does for the toast
//! classes. The numbers come from the Windows metadata (`windows-0.62.2`, `Windows/UI/Shell/mod.rs`, 2026-12-14):
//!
//! | Interface | IID | Slots after the 6 of `IInspectable` |
//! |-----------|-----|---------------------------------------|
//! | `IFocusSessionManagerStatics` | `834df764-cb9a-5d0a-aa9f-73df4f249395` | 6 `GetDefault`, 7 `IsSupported` |
//! | `IFocusSessionManager` (the default interface of the class) | `e7ffbaa9-d8be-5dbf-bac6-49364842e37e` | 6 `IsFocusActive` |
//!
//! The change is found by the event `IsFocusActiveChanged` of the class (slots 11 and 12 of `IFocusSessionManager`), as
//! 2.x does. The delegate is a small COM object written here. Its interface id is the one of the generic type
//! `TypedEventHandler<FocusSessionManager, IInspectable>`: the WinRT rule (SHA-1 of the namespace id and the type
//! signature, version 5) gives it, checked on 2026-12-15 against the known id of `IAsyncOperation<bool>`. A wrong id
//! would fail with no sign, so the thread also reads `IsFocusActive` once a minute (`SAFETY_READ`, about 10 cheap reads
//! in 10 minutes), and where the event cannot be added it reads every 2 seconds as before (`POLL`). Why not only the
//! poll: each read is a call to another process, about 0.4 ms of CPU, and 2 seconds is 300 reads in 10 minutes
//! (bar: 50 ms of CPU in 10 idle minutes).
//!
//! Every call is guarded: a Windows that has no class, or a call that fails, makes the item `limited` (at start) or a
//! `sys.error` (later). Nothing here panics (row 75: `IsFocusActive_NeverThrows`; row 76: `Start`, `Stop` and `Drop` may
//! be called twice).

use super::com::{ComGuard, Hresult, Iface, failed, guid, hr_text, slot};
use super::ui::Shared;
use pulse_sys::{SysEventKind, SysItem};
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use windows_sys::core::GUID;

const IID_IFOCUS_SESSION_MANAGER_STATICS: GUID = guid(0x834DF764, 0xCB9A, 0x5D0A, [0xAA, 0x9F, 0x73, 0xDF, 0x4F, 0x24, 0x93, 0x95]);
const CLASS_FOCUS_SESSION_MANAGER: &str = "Windows.UI.Shell.FocusSessionManager";
const STATICS_GET_DEFAULT: usize = 6;
const STATICS_IS_SUPPORTED: usize = 7;
const MANAGER_IS_FOCUS_ACTIVE: usize = 6;

/// `TypedEventHandler<FocusSessionManager, IInspectable>`: pinterface({9de1c534-6ae1-11e0-84e1-18a905bcc53f};
/// rc(Windows.UI.Shell.FocusSessionManager;{e7ffbaa9-d8be-5dbf-bac6-49364842e37e});cinterface(IInspectable)).
const IID_FOCUS_CHANGED_HANDLER: GUID = guid(0x88EBDC98, 0x220D, 0x59CD, [0x9C, 0xEF, 0xA3, 0x4A, 0x27, 0xC3, 0x6F, 0x98]);
const IID_IUNKNOWN: GUID = guid(0x00000000, 0x0000, 0x0000, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
const IID_IAGILE_OBJECT: GUID = guid(0x94EA2B94, 0xE9CC, 0x49E0, [0xC0, 0xFF, 0xEE, 0x64, 0xCA, 0x8F, 0x5B, 0x90]);
const MANAGER_ADD_CHANGED: usize = 11;
const MANAGER_REMOVE_CHANGED: usize = 12;
const E_NOINTERFACE: Hresult = 0x8000_4002_u32 as i32;

/// How often the state is read when the event cannot be added.
const POLL: Duration = Duration::from_secs(2);
/// How often the state is read when the event works: a safety net only.
const SAFETY_READ: Duration = Duration::from_secs(60);

enum Msg {
    Stop,
    Changed,
}

fn same_guid(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

/// The delegate: a COM object with the table of `IUnknown` and `Invoke`. It only tells the thread that something
/// changed; the thread reads the state (no call into the focus class from inside the callback).
#[repr(C)]
struct Handler {
    vtbl: *const HandlerVtbl,
    refs: AtomicU32,
    tx: Mutex<Sender<Msg>>,
}

#[repr(C)]
#[allow(dead_code)] // the table is read by the WinRT event source
struct HandlerVtbl {
    query_interface: unsafe extern "system" fn(*mut Handler, *const GUID, *mut *mut c_void) -> Hresult,
    add_ref: unsafe extern "system" fn(*mut Handler) -> u32,
    release: unsafe extern "system" fn(*mut Handler) -> u32,
    invoke: unsafe extern "system" fn(*mut Handler, *mut c_void, *mut c_void) -> Hresult,
}

static HANDLER_VTBL: HandlerVtbl = HandlerVtbl { query_interface: handler_qi, add_ref: handler_add_ref, release: handler_release, invoke: handler_invoke };

impl Handler {
    /// A new object with one reference, owned by the caller.
    fn new(tx: Sender<Msg>) -> *mut Handler {
        Box::into_raw(Box::new(Handler { vtbl: &HANDLER_VTBL, refs: AtomicU32::new(1), tx: Mutex::new(tx) }))
    }
}

unsafe extern "system" fn handler_qi(this: *mut Handler, iid: *const GUID, out: *mut *mut c_void) -> Hresult {
    // SAFETY: COM passes a live object, a valid id and a valid out pointer.
    unsafe {
        let iid = &*iid;
        if same_guid(iid, &IID_IUNKNOWN) || same_guid(iid, &IID_IAGILE_OBJECT) || same_guid(iid, &IID_FOCUS_CHANGED_HANDLER) {
            handler_add_ref(this);
            *out = this.cast();
            0
        } else {
            *out = null_mut();
            E_NOINTERFACE
        }
    }
}

unsafe extern "system" fn handler_add_ref(this: *mut Handler) -> u32 {
    // SAFETY: COM passes a live object.
    unsafe { (*this).refs.fetch_add(1, Ordering::AcqRel) + 1 }
}

unsafe extern "system" fn handler_release(this: *mut Handler) -> u32 {
    // SAFETY: COM passes a live object; the last release frees the box made in `Handler::new`.
    unsafe {
        let left = (*this).refs.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            drop(Box::from_raw(this));
        }
        left
    }
}

unsafe extern "system" fn handler_invoke(this: *mut Handler, _sender: *mut c_void, _args: *mut c_void) -> Hresult {
    // SAFETY: COM passes a live object. A closed channel means the thread has ended: nothing to tell.
    unsafe {
        if let Ok(tx) = (*this).tx.lock() {
            let _ = tx.send(Msg::Changed);
        }
    }
    0
}

#[link(name = "combase", kind = "raw-dylib")]
unsafe extern "system" {
    fn RoGetActivationFactory(class_id: *mut c_void, iid: *const GUID, factory: *mut *mut c_void) -> Hresult;
    fn WindowsCreateString(source: *const u16, length: u32, string: *mut *mut c_void) -> Hresult;
    fn WindowsDeleteString(string: *mut c_void) -> Hresult;
}

/// What the class says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Support {
    Yes,
    /// The class exists and says that this Windows has no focus mode.
    No,
    /// The class is not there or a call failed. The text says what (never a path or a name of a person).
    Unknown(String),
}

/// The class and the default manager. Free threaded: it may be used from the thread that made it only (MTA).
struct Manager(Iface);

fn open() -> Result<Manager, Support> {
    let units: Vec<u16> = CLASS_FOCUS_SESSION_MANAGER.encode_utf16().collect();
    let mut name: *mut c_void = null_mut();
    // SAFETY: `units` holds `len` units; `name` is a valid out pointer.
    let hr = unsafe { WindowsCreateString(units.as_ptr(), units.len() as u32, &mut name) };
    if failed(hr) {
        return Err(Support::Unknown(format!("the class name could not be made ({})", hr_text(hr))));
    }
    let mut factory: *mut c_void = null_mut();
    // SAFETY: valid HSTRING, IID and out pointer; the string is freed once below.
    let hr = unsafe { RoGetActivationFactory(name, &IID_IFOCUS_SESSION_MANAGER_STATICS, &mut factory) };
    // SAFETY: made by WindowsCreateString above.
    unsafe { WindowsDeleteString(name) };
    if failed(hr) || factory.is_null() {
        return Err(Support::Unknown(format!("the focus class is not there ({})", hr_text(hr))));
    }
    let statics = Iface(factory);
    // SAFETY: slot 7 of IFocusSessionManagerStatics is `get_IsSupported(bool*)`.
    match unsafe { statics.get::<bool>(STATICS_IS_SUPPORTED) } {
        Ok(true) => {}
        Ok(false) => return Err(Support::No),
        Err(hr) => return Err(Support::Unknown(format!("IsSupported failed ({})", hr_text(hr)))),
    }
    type GetDefault = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Hresult;
    let mut manager: *mut c_void = null_mut();
    // SAFETY: slot 6 of IFocusSessionManagerStatics is `GetDefault(IFocusSessionManager**)`.
    let hr = unsafe { slot::<GetDefault>(statics.0, STATICS_GET_DEFAULT)(statics.0, &mut manager) };
    if failed(hr) || manager.is_null() {
        return Err(Support::Unknown(format!("GetDefault failed ({})", hr_text(hr))));
    }
    Ok(Manager(Iface(manager)))
}

impl Manager {
    fn is_focus_active(&self) -> Result<bool, String> {
        // SAFETY: slot 6 of IFocusSessionManager is `get_IsFocusActive(bool*)`.
        unsafe { self.0.get::<bool>(MANAGER_IS_FOCUS_ACTIVE) }.map_err(|hr| format!("IsFocusActive failed ({})", hr_text(hr)))
    }
}

/// Is the focus mode on now? `false` when this Windows has none or the read fails (row 75: it never panics and never
/// reports `true` by guess). Needs COM on the calling thread (`ComGuard`).
pub fn is_focus_active() -> bool {
    open().ok().and_then(|m| m.is_focus_active().ok()).unwrap_or(false)
}

/// The thread that watches the focus mode. `stop` and `drop` may both be called, and more than once (row 76).
pub(crate) struct Watcher {
    stop: Option<Sender<Msg>>,
    join: Option<JoinHandle<()>>,
}

impl Watcher {
    /// Start the thread. `Err` says why the item is not `yes`: the support, with no thread left behind.
    pub fn start(shared: Arc<Shared>) -> Result<Watcher, Support> {
        let (stop_tx, stop_rx) = mpsc::channel::<Msg>();
        let handler_tx = stop_tx.clone();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), Support>>();
        let join = std::thread::Builder::new()
            .name("pulse-os-focus".into())
            .spawn(move || {
                let _com = match ComGuard::init() {
                    Ok(g) => g,
                    Err(hr) => {
                        let _ = ready_tx.send(Err(Support::Unknown(format!("COM did not start ({})", hr_text(hr)))));
                        return;
                    }
                };
                let manager = match open() {
                    Ok(m) => m,
                    Err(why) => {
                        let _ = ready_tx.send(Err(why));
                        return;
                    }
                };
                // The state at the start is the first "last" state: a focus mode that was already on does not start a session.
                let mut last = match manager.is_focus_active() {
                    Ok(v) => v,
                    Err(text) => {
                        let _ = ready_tx.send(Err(Support::Unknown(text)));
                        return;
                    }
                };
                // The event; where it cannot be added, the 2 second read of the first version.
                let handler = Handler::new(handler_tx);
                let mut token: Option<i64> = None;
                type Add = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> Hresult;
                let mut t: i64 = 0;
                // SAFETY: slot 11 of IFocusSessionManager is `add_IsFocusActiveChanged(handler, token*)`; the class keeps its own reference.
                let hr = unsafe { slot::<Add>(manager.0.0, MANAGER_ADD_CHANGED)(manager.0.0, handler.cast(), &mut t) };
                if failed(hr) {
                    // Reported once, at once; the start goes on with the poll.
                    shared.push_now(SysEventKind::Error { item: SysItem::OsFocus, text: format!("the focus change event could not be added ({}); reading every 2 seconds", hr_text(hr)) });
                } else {
                    token = Some(t);
                }
                let wait = if token.is_some() { SAFETY_READ } else { POLL };
                let _ = ready_tx.send(Ok(()));
                let mut failing = false;
                loop {
                    match stop_rx.recv_timeout(wait) {
                        // A timeout is the safety read, a `Changed` the event.
                        Err(RecvTimeoutError::Timeout) | Ok(Msg::Changed) => {}
                        Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                    }
                    match manager.is_focus_active() {
                        Ok(now) => {
                            failing = false;
                            if now != last {
                                last = now;
                                shared.push_now(SysEventKind::OsFocus { active: now });
                            }
                        }
                        Err(text) => {
                            // One report for each run of failures (rule 7 of the contract), not one every 2 seconds.
                            if !failing {
                                failing = true;
                                shared.push_now(SysEventKind::Error { item: SysItem::OsFocus, text });
                            }
                        }
                    }
                }
                if let Some(t) = token {
                    type Remove = unsafe extern "system" fn(*mut c_void, i64) -> Hresult;
                    // SAFETY: slot 12 of IFocusSessionManager is `remove_IsFocusActiveChanged(token)`.
                    unsafe { slot::<Remove>(manager.0.0, MANAGER_REMOVE_CHANGED)(manager.0.0, t) };
                }
                // SAFETY: the reference made in `Handler::new`; the class released its own at the remove above.
                unsafe { handler_release(handler) };
            })
            .map_err(|e| Support::Unknown(format!("the focus thread did not start: {e}")))?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Watcher { stop: Some(stop_tx), join: Some(join) }),
            Ok(Err(why)) => {
                let _ = join.join();
                Err(why)
            }
            Err(_) => {
                let _ = join.join();
                Err(Support::Unknown("the focus thread ended at once".to_string()))
            }
        }
    }

    /// End the thread. A second call does nothing.
    pub fn stop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(Msg::Stop);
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

/// The check of rows 75 and 76 for a Windows test machine (`pulse-helper.exe --os-focus-check`, the test script):
/// the read never panics, an unsupported Windows reads `false`, and a watcher can be started and stopped twice. The
/// answer is one line of text for the log of the test machine; `Err` is a failed check.
pub fn self_check() -> Result<String, String> {
    let _com = ComGuard::init().map_err(|hr| format!("COM did not start ({})", hr_text(hr)))?;
    let support = match open() {
        Ok(_) => Support::Yes,
        Err(s) => s,
    };
    let read = is_focus_active();
    if support != Support::Yes && read {
        return Err(format!("an unsupported Windows read the focus mode as on (support {support:?})"));
    }
    let shared = Shared::new(None);
    for round in 1..=2 {
        match Watcher::start(shared.clone()) {
            Ok(mut w) => {
                w.stop();
                w.stop();
            }
            Err(s) if s == support => {}
            Err(s) => return Err(format!("round {round}: the watcher said {s:?} and the class said {support:?}")),
        }
    }
    Ok(format!("support={support:?} read={read} start_stop_twice=ok"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The delegate answers for the ids a WinRT event source asks for, refuses any other, counts its references and
    /// tells the thread on `Invoke`. (The id of the generic handler itself is checked in a Windows test machine, `settings`.)
    #[test]
    fn the_delegate_is_a_correct_com_object() {
        let (tx, rx) = mpsc::channel::<Msg>();
        let h = Handler::new(tx);
        let mut out: *mut c_void = null_mut();
        // SAFETY: `h` is the live object made above; the calls go through its own table.
        unsafe {
            assert_eq!(handler_qi(h, &IID_FOCUS_CHANGED_HANDLER, &mut out), 0);
            assert_eq!(handler_qi(h, &IID_IAGILE_OBJECT, &mut out), 0);
            assert_eq!((*h).refs.load(Ordering::Acquire), 3);
            let other = guid(1, 2, 3, [4; 8]);
            assert_eq!(handler_qi(h, &other, &mut out), E_NOINTERFACE);
            assert!(out.is_null());
            assert_eq!(handler_invoke(h, null_mut(), null_mut()), 0);
            assert!(matches!(rx.try_recv(), Ok(Msg::Changed)));
            assert_eq!(handler_release(h), 2);
            assert_eq!(handler_release(h), 1);
            assert_eq!(handler_release(h), 0);
        }
    }
}
