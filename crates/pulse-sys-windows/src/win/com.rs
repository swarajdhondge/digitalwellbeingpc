//! Small helpers for calling COM interfaces without the `windows` crate (plan section 10: `windows-sys` plus
//! declarations written by hand). An interface pointer is a pointer to a pointer to a table of function pointers;
//! `slot` takes one function out of the table by its number.
//!
//! The slot numbers come from the interface definitions of the Windows SDK headers (`mmdeviceapi.h`,
//! `audioclient.h`, `audiopolicy.h`, `endpointvolume.h`, `windows.ui.notifications.h`). Slots 0 to 2 are
//! `IUnknown`; the slots of the WinRT interfaces 3 to 5 are `IInspectable`.

use std::ffi::c_void;
use windows_sys::core::GUID;
use windows_sys::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

pub type Hresult = i32;

pub const fn guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> GUID {
    GUID { data1: d1, data2: d2, data3: d3, data4: d4 }
}

pub fn failed(hr: Hresult) -> bool {
    hr < 0
}

pub fn hr_text(hr: Hresult) -> String {
    format!("HRESULT 0x{:08X}", hr as u32)
}

/// The function in slot `n` of the table of `obj`, as the function type `F`.
///
/// # Safety
/// `obj` must be a live COM interface pointer, slot `n` of its interface must have the type `F`, and `F` must be
/// a function pointer type.
pub unsafe fn slot<F: Copy>(obj: *mut c_void, n: usize) -> F {
    debug_assert_eq!(std::mem::size_of::<F>(), std::mem::size_of::<usize>());
    // SAFETY: by the contract above, `obj` points to a pointer to a table with at least n + 1 entries.
    unsafe {
        let table = *(obj as *const *const usize);
        std::mem::transmute_copy::<usize, F>(&*table.add(n))
    }
}

/// One interface pointer. It is released when it is dropped.
pub struct Iface(pub *mut c_void);

// SAFETY: the interfaces used here (Core Audio, the toast classes) are free threaded (MTA). An `Iface` is only
// moved between threads that have initialised COM as MTA.
unsafe impl Send for Iface {}
unsafe impl Sync for Iface {}

impl Iface {
    /// `QueryInterface`.
    pub fn query(&self, iid: &GUID) -> Result<Iface, Hresult> {
        type Qi = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> Hresult;
        let mut out: *mut c_void = std::ptr::null_mut();
        // SAFETY: slot 0 of every COM interface is QueryInterface.
        let hr = unsafe { slot::<Qi>(self.0, 0)(self.0, iid, &mut out) };
        if failed(hr) || out.is_null() { Err(if failed(hr) { hr } else { -1 }) } else { Ok(Iface(out)) }
    }

    /// Call a method that takes only an out pointer to a value (`GetPeakValue`, `GetCount` and the like).
    ///
    /// # Safety
    /// Slot `n` must have the type `unsafe extern "system" fn(*mut c_void, *mut T) -> HRESULT`.
    pub unsafe fn get<T: Default>(&self, n: usize) -> Result<T, Hresult> {
        type Get<T> = unsafe extern "system" fn(*mut c_void, *mut T) -> Hresult;
        let mut v = T::default();
        // SAFETY: by the contract above.
        let hr = unsafe { slot::<Get<T>>(self.0, n)(self.0, &mut v) };
        if failed(hr) { Err(hr) } else { Ok(v) }
    }
}

impl Drop for Iface {
    fn drop(&mut self) {
        if !self.0.is_null() {
            type Release = unsafe extern "system" fn(*mut c_void) -> u32;
            // SAFETY: slot 2 of every COM interface is Release; the pointer is owned by this value.
            unsafe { slot::<Release>(self.0, 2)(self.0) };
        }
    }
}

/// COM for this thread, as MTA. It is undone when the guard is dropped.
pub struct ComGuard {
    done: bool,
}

impl ComGuard {
    pub fn init() -> Result<ComGuard, Hresult> {
        // SAFETY: plain call. S_FALSE (already initialised, same mode) counts as success and must be balanced too.
        let hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_MULTITHREADED as u32) };
        if failed(hr) { Err(hr) } else { Ok(ComGuard { done: true }) }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.done {
            // SAFETY: balances the CoInitializeEx of `init`.
            unsafe { CoUninitialize() };
        }
    }
}
