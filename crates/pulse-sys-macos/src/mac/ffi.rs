//! The C calls of the system part, declared by hand (no `libc` crate decision). Each is a plain function of
//! the C library, CoreFoundation or CoreGraphics. `#[link]` names the framework, so the program does not depend on
//! another crate to pull it in.
#![allow(non_snake_case, non_camel_case_types)]

use std::ffi::{c_char, c_int, c_long, c_void};

#[repr(C)]
pub struct MachTimebase {
    pub numer: u32,
    pub denom: u32,
}

/// `struct tm` on macOS.
#[repr(C)]
pub struct Tm {
    pub tm_sec: c_int,
    pub tm_min: c_int,
    pub tm_hour: c_int,
    pub tm_mday: c_int,
    pub tm_mon: c_int,
    pub tm_year: c_int,
    pub tm_wday: c_int,
    pub tm_yday: c_int,
    pub tm_isdst: c_int,
    pub tm_gmtoff: c_long,
    pub tm_zone: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CGPoint {
    pub x: f64,
    pub y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CGSize {
    pub width: f64,
    pub height: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CGRect {
    pub origin: CGPoint,
    pub size: CGSize,
}

unsafe extern "C" {
    pub fn mach_continuous_time() -> u64;
    pub fn mach_timebase_info(info: *mut MachTimebase) -> c_int;
    pub fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    pub fn tzset();
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    /// `state` 0 is `kCGEventSourceStateCombinedSessionState`; `event` `u32::MAX` is `kCGAnyInputEventType`.
    pub fn CGEventSourceSecondsSinceLastEventType(state: i32, event: u32) -> f64;
    /// Returns a `CFArrayRef` that the caller owns (a Create function), or null.
    pub fn CGWindowListCopyWindowInfo(option: u32, relative_to: u32) -> *mut c_void;
    pub fn CGGetActiveDisplayList(max: u32, displays: *mut u32, count: *mut u32) -> i32;
    pub fn CGDisplayBounds(display: u32) -> CGRect;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    pub fn CFRunLoopGetCurrent() -> *mut c_void;
    /// Safe from any thread: it makes the loop that is running leave its current wait.
    pub fn CFRunLoopStop(run_loop: *mut c_void);
    /// `encoding` 0x08000100 is UTF-8. Returns a `Boolean`.
    pub fn CFStringGetCString(s: *const c_void, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    pub fn CFRelease(object: *const c_void);
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AudioObjectPropertyAddress {
    pub selector: u32,
    pub scope: u32,
    pub element: u32,
}

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    /// Returns a `Boolean` (a byte).
    pub fn AudioObjectHasProperty(object: u32, address: *const AudioObjectPropertyAddress) -> u8;
    /// Returns an `OSStatus`; 0 is no error.
    pub fn AudioObjectGetPropertyData(
        object: u32,
        address: *const AudioObjectPropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        io_size: *mut u32,
        out: *mut c_void,
    ) -> i32;
}

// The framework of the alerts (`UNUserNotificationCenter`). It only has to be linked: the classes are looked up by name.
#[link(name = "UserNotifications", kind = "framework")]
unsafe extern "C" {}

// AppKit, for the menu bar icon (`NSApplication`, `NSStatusItem`).
#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}
