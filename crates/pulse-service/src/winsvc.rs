//! The Windows service entry (system mode). The Service Control Manager starts `pulse-service.exe --service` as
//! SYSTEM, and the program tells it that it runs, and ends when the manager says stop. The registration of the service (start at
//! boot, start again after a failure) is the installer's work.
//!
//! The control handler returns at once (the manager waits for it): the stop itself runs on a thread of its own.

use crate::config::Config;
use crate::StopHandle;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Mutex;
use windows_sys::Win32::Foundation::{GetLastError, ERROR_CALL_NOT_IMPLEMENTED, NO_ERROR};
use windows_sys::Win32::System::Services::{
    RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP,
    SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
    SERVICE_STOPPED, SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
};

/// The name of the service in the Service Control Manager.
pub const SERVICE_NAME: &str = "PulseService";

static CONFIG: Mutex<Option<Config>> = Mutex::new(None);
static STOP: Mutex<Option<StopHandle>> = Mutex::new(None);
static STATUS_HANDLE: AtomicIsize = AtomicIsize::new(0);
static EXIT_CODE: AtomicIsize = AtomicIsize::new(0);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn set_status(state: u32, accepted: u32, exit_code: u32, hint_ms: u32) {
    let h = STATUS_HANDLE.load(Ordering::SeqCst);
    if h == 0 {
        return;
    }
    let status = SERVICE_STATUS {
        dwServiceType: SERVICE_WIN32_OWN_PROCESS,
        dwCurrentState: state,
        dwControlsAccepted: accepted,
        dwWin32ExitCode: exit_code,
        dwServiceSpecificExitCode: 0,
        dwCheckPoint: 0,
        dwWaitHint: hint_ms,
    };
    // SAFETY: `h` is the handle that RegisterServiceCtrlHandlerExW gave; `status` is valid for the call.
    if unsafe { SetServiceStatus(h as *mut c_void, &status) } == 0 {
        // SAFETY: a call with no arguments.
        eprintln!("pulse-service: SetServiceStatus failed: Windows error {}", unsafe { GetLastError() });
    }
}

unsafe extern "system" fn control_handler(control: u32, _event: u32, _data: *mut c_void, _context: *mut c_void) -> u32 {
    match control {
        SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
            set_status(SERVICE_STOP_PENDING, 0, 0, 30_000);
            let stop = STOP.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(stop) = stop {
                // The manager waits for this function: the stop runs on a thread of its own and ends by itself.
                if let Err(e) = std::thread::Builder::new().name("pulse-stop".to_string()).spawn(move || stop.stop()) {
                    eprintln!("pulse-service: could not start the stop thread: {e}");
                }
            }
            NO_ERROR
        }
        SERVICE_CONTROL_INTERROGATE => NO_ERROR,
        _ => ERROR_CALL_NOT_IMPLEMENTED,
    }
}

unsafe extern "system" fn service_main(_argc: u32, _argv: *mut *mut u16) {
    let name = wide(SERVICE_NAME);
    // SAFETY: a valid NUL ended name and a handler with the right signature.
    let handle = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(control_handler), null_mut()) };
    if handle.is_null() {
        // SAFETY: a call with no arguments.
        eprintln!("pulse-service: RegisterServiceCtrlHandlerExW failed: Windows error {}", unsafe { GetLastError() });
        return;
    }
    STATUS_HANDLE.store(handle as isize, Ordering::SeqCst);
    set_status(SERVICE_START_PENDING, 0, 0, 15_000);
    let cfg = CONFIG.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some(cfg) = cfg else {
        set_status(SERVICE_STOPPED, 0, 1, 0);
        return;
    };
    match crate::start(cfg) {
        Ok(running) => {
            *STOP.lock().unwrap_or_else(|e| e.into_inner()) = Some(running.stop_handle());
            set_status(SERVICE_RUNNING, SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN, 0, 0);
            running.wait();
            set_status(SERVICE_STOPPED, 0, 0, 0);
        }
        Err(e) => {
            // The words go to the error output, which the manager discards; the service also wrote its log (or could not).
            eprintln!("{e}");
            EXIT_CODE.store(1, Ordering::SeqCst);
            set_status(SERVICE_STOPPED, 0, 1, 0);
        }
    }
}

/// Hand the thread to the Service Control Manager. It returns when the service has ended. `Err` when this program was not started
/// by the manager (a person ran `pulse-service.exe --service` in a window).
pub fn run(cfg: Config) -> Result<(), String> {
    *CONFIG.lock().unwrap_or_else(|e| e.into_inner()) = Some(cfg);
    let mut name = wide(SERVICE_NAME);
    let table = [
        SERVICE_TABLE_ENTRYW { lpServiceName: name.as_mut_ptr(), lpServiceProc: Some(service_main) },
        SERVICE_TABLE_ENTRYW { lpServiceName: null_mut(), lpServiceProc: None },
    ];
    // SAFETY: the table ends with an entry of nulls, and `name` lives through the call.
    if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
        // SAFETY: a call with no arguments.
        return Err(format!("the Service Control Manager did not start this program (Windows error {})", unsafe { GetLastError() }));
    }
    if EXIT_CODE.load(Ordering::SeqCst) != 0 {
        return Err("the service did not start".to_string());
    }
    Ok(())
}
