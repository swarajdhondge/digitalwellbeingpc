//! The Microsoft Store package: is this program inside an MSIX package, and the package's startup task.
//!
//! In a package Windows gives the program its own identity (the package family name and the application id of the manifest)
//! and its own click activator (the manifest declares it), so the toasts write nothing under `HKCU\Software\Classes`
//! (`toast.rs`). The Run key is not used either: the start at sign-in is the startup task of the manifest, which a program
//! turns on and off with `Windows.ApplicationModel.StartupTask`. The two WinRT calls are written by hand, as in `toast.rs`
//! (no `windows` crate).

use super::com::{ComGuard, Hresult, Iface, failed, guid, hr_text, slot};
use std::ffi::c_void;
use std::ptr::null_mut;
use std::time::{Duration, Instant};
use windows_sys::core::GUID;

/// The task id of `<uap5:StartupTask TaskId=...>` in the manifest (`installer/store/AppxManifest.xml.in`).
pub const STARTUP_TASK_ID: &str = "PulseStartup";

const APPMODEL_ERROR_NO_PACKAGE: i32 = 15700;
const IID_ISTARTUP_TASK_STATICS: GUID = guid(0xEE5B60BD, 0xA148, 0x41AE, [0x8C, 0x0E, 0xC6, 0xA1, 0xF1, 0x8A, 0x8B, 0x7B]);
const IID_IASYNC_INFO: GUID = guid(0x0000_0036, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
const RPC_E_CHANGED_MODE: i32 = 0x8001_0106_u32 as i32;

#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn GetCurrentPackageFullName(length: *mut u32, name: *mut u16) -> i32;
}

#[link(name = "combase", kind = "raw-dylib")]
unsafe extern "system" {
    fn RoGetActivationFactory(class_id: *mut c_void, iid: *const GUID, factory: *mut *mut c_void) -> Hresult;
    fn WindowsCreateString(source: *const u16, length: u32, string: *mut *mut c_void) -> Hresult;
    fn WindowsDeleteString(string: *mut c_void) -> Hresult;
}

/// True when this process runs inside an MSIX package (the Store version).
pub fn is_packaged() -> bool {
    let mut len = 0u32;
    // SAFETY: a null name with length 0 only asks for the length; the answer says whether a package exists.
    let rc = unsafe { GetCurrentPackageFullName(&mut len, std::ptr::null_mut()) };
    rc != APPMODEL_ERROR_NO_PACKAGE
}

struct HString(*mut c_void);

impl HString {
    fn new(text: &str) -> Result<HString, String> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut h: *mut c_void = null_mut();
        // SAFETY: `units` holds `len` units; `h` is a valid out pointer.
        let hr = unsafe { WindowsCreateString(units.as_ptr(), units.len() as u32, &mut h) };
        if failed(hr) { Err(hr_text(hr)) } else { Ok(HString(h)) }
    }
}

impl Drop for HString {
    fn drop(&mut self) {
        // SAFETY: made by WindowsCreateString, freed once.
        unsafe { WindowsDeleteString(self.0) };
    }
}

/// Wait for an `IAsyncOperation<T>` and give its `GetResults` pointer slot back. `Started` is 0, `Completed` is 1.
fn wait_async(op: &Iface) -> Result<(), String> {
    let info = op.query(&IID_IASYNC_INFO).map_err(|hr| format!("IAsyncInfo: {}", hr_text(hr)))?;
    let start = Instant::now();
    loop {
        // SAFETY: slot 7 of IAsyncInfo is get_Status (AsyncStatus, an i32).
        let status: i32 = unsafe { info.get::<i32>(7) }.map_err(|hr| format!("get_Status: {}", hr_text(hr)))?;
        match status {
            0 if start.elapsed() < Duration::from_secs(15) => std::thread::sleep(Duration::from_millis(20)),
            0 => return Err("the startup task call did not end in 15 seconds".into()),
            1 => return Ok(()),
            other => return Err(format!("the startup task call ended with status {other}")),
        }
    }
}

/// Turn the startup task of the package on or off. `Ok(state)` is the `StartupTaskState` after the call: 0 disabled,
/// 1 disabledByUser, 2 enabled, 3 disabledByPolicy, 4 enabledByPolicy. A person who turned the task off in Task Manager keeps
/// it off: Windows answers `disabledByUser` and the code reports it as it is (the caller logs it, nothing is forced).
pub fn set_startup_task(enable: bool) -> Result<i32, String> {
    let _com = match ComGuard::init() {
        Ok(g) => Some(g),
        Err(hr) if hr == RPC_E_CHANGED_MODE => None,
        Err(hr) => return Err(format!("COM did not start ({})", hr_text(hr))),
    };
    let class = HString::new("Windows.ApplicationModel.StartupTask")?;
    let mut f: *mut c_void = null_mut();
    // SAFETY: valid HSTRING, IID and out pointer.
    let hr = unsafe { RoGetActivationFactory(class.0, &IID_ISTARTUP_TASK_STATICS, &mut f) };
    if failed(hr) || f.is_null() {
        return Err(format!("StartupTask factory: {}", hr_text(hr)));
    }
    let statics = Iface(f);
    let id = HString::new(STARTUP_TASK_ID)?;
    type GetAsync = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> Hresult;
    let mut op: *mut c_void = null_mut();
    // SAFETY: slot 7 of IStartupTaskStatics is GetAsync(HSTRING, out IAsyncOperation<StartupTask>*).
    let hr = unsafe { slot::<GetAsync>(statics.0, 7)(statics.0, id.0, &mut op) };
    if failed(hr) || op.is_null() {
        return Err(format!("StartupTask.GetAsync: {}", hr_text(hr)));
    }
    let op = Iface(op);
    wait_async(&op)?;
    // SAFETY: slot 8 of IAsyncOperation<T> is GetResults; here T is the StartupTask class (a pointer).
    let task: *mut c_void = unsafe { op.get::<*mut c_void>(8) }.map_err(|hr| format!("GetResults: {}", hr_text(hr)))?;
    if task.is_null() {
        return Err("the package has no startup task with this id".into());
    }
    let task = Iface(task);
    if enable {
        let mut op: *mut c_void = null_mut();
        // SAFETY: slot 6 of IStartupTask is RequestEnableAsync(out IAsyncOperation<StartupTaskState>*).
        let hr = unsafe { slot::<unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Hresult>(task.0, 6)(task.0, &mut op) };
        if failed(hr) || op.is_null() {
            return Err(format!("RequestEnableAsync: {}", hr_text(hr)));
        }
        let op = Iface(op);
        wait_async(&op)?;
        // SAFETY: slot 8 of IAsyncOperation<StartupTaskState> is GetResults (an i32 enum).
        unsafe { op.get::<i32>(8) }.map_err(|hr| format!("GetResults: {}", hr_text(hr)))
    } else {
        // SAFETY: slot 7 of IStartupTask is Disable.
        let hr = unsafe { slot::<unsafe extern "system" fn(*mut c_void) -> Hresult>(task.0, 7)(task.0) };
        if failed(hr) {
            return Err(format!("StartupTask.Disable: {}", hr_text(hr)));
        }
        // SAFETY: slot 8 of IStartupTask is get_State (an i32 enum).
        unsafe { task.get::<i32>(8) }.map_err(|hr| format!("get_State: {}", hr_text(hr)))
    }
}
