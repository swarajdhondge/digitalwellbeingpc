//! The code signature of the program on the other end of a socket .
//!
//! The check reads the code of the process from its audit token (`LOCAL_PEERTOKEN`), never from a pid: a pid can be reused
//! between the check and the use. The calls of CoreFoundation and Security are declared by hand (no new crate).
#![allow(non_snake_case, non_upper_case_globals)]

use std::ffi::{c_char, c_int, c_long, c_void, CString};

/// The audit token of a process: 8 u32 values (32 bytes).
pub type AuditToken = [u8; 32];

type CFTypeRef = *const c_void;
type CFIndex = c_long;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeDictionaryKeyCallBacks: u8;
    static kCFTypeDictionaryValueCallBacks: u8;
    fn CFRelease(cf: CFTypeRef);
    fn CFDataCreate(alloc: CFTypeRef, bytes: *const u8, len: CFIndex) -> CFTypeRef;
    fn CFDictionaryCreate(alloc: CFTypeRef, keys: *const CFTypeRef, vals: *const CFTypeRef, n: CFIndex, kcb: *const u8, vcb: *const u8) -> CFTypeRef;
    fn CFStringCreateWithCString(alloc: CFTypeRef, s: *const c_char, enc: u32) -> CFTypeRef;
    fn CFURLCreateFromFileSystemRepresentation(alloc: CFTypeRef, bytes: *const u8, len: CFIndex, is_dir: u8) -> CFTypeRef;
    fn CFDictionaryGetValue(dict: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
    fn CFStringGetCString(s: CFTypeRef, buf: *mut c_char, size: CFIndex, enc: u32) -> u8;
}

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecGuestAttributeAudit: CFTypeRef;
    fn SecCodeCopyGuestWithAttributes(host: CFTypeRef, attrs: CFTypeRef, flags: u32, guest: *mut CFTypeRef) -> i32;
    fn SecRequirementCreateWithString(text: CFTypeRef, flags: u32, req: *mut CFTypeRef) -> i32;
    static kSecCodeInfoIdentifier: CFTypeRef;
    fn SecStaticCodeCreateWithPath(path: CFTypeRef, flags: u32, code: *mut CFTypeRef) -> i32;
    fn SecCodeCopySigningInformation(code: CFTypeRef, flags: u32, info: *mut CFTypeRef) -> i32;
    fn SecCodeCheckValidity(code: CFTypeRef, flags: u32, req: CFTypeRef) -> i32;
}

unsafe extern "C" {
    fn getsockopt(fd: c_int, level: c_int, name: c_int, val: *mut c_void, len: *mut u32) -> c_int;
}

const UTF8: u32 = 0x0800_0100;

/// Owns a CoreFoundation object and releases it.
struct Cf(CFTypeRef);

impl Cf {
    fn new(p: CFTypeRef) -> Option<Cf> {
        if p.is_null() { None } else { Some(Cf(p)) }
    }
}

impl Drop for Cf {
    fn drop(&mut self) {
        // SAFETY: the object was made by a Create call and is released once.
        unsafe { CFRelease(self.0) }
    }
}

/// The audit token of the process on the other end of a Unix socket (`LOCAL_PEERTOKEN`, level `SOL_LOCAL`).
pub fn peer_token(fd: c_int) -> Option<AuditToken> {
    const SOL_LOCAL: c_int = 0;
    const LOCAL_PEERTOKEN: c_int = 6;
    let mut token: AuditToken = [0; 32];
    let mut len = token.len() as u32;
    // SAFETY: `fd` is a valid socket; `token` and `len` are valid and `len` is the size of `token`.
    let rc = unsafe { getsockopt(fd, SOL_LOCAL, LOCAL_PEERTOKEN, token.as_mut_ptr() as *mut c_void, &mut len) };
    (rc == 0 && len == 32).then_some(token)
}

/// Check the code of the process named by `token` against the code requirement `requirement` (text of the Apple requirement
/// language). `Ok` when it holds; `Err` says why not (the OSStatus or the step that failed).
pub fn check_code(token: &AuditToken, requirement: &str) -> Result<(), String> {
    let text = CString::new(requirement).map_err(|_| "the requirement has a NUL".to_string())?;
    // SAFETY: every pointer passed is valid for its call; each object made is owned by a `Cf` and released once.
    unsafe {
        let data = Cf::new(CFDataCreate(std::ptr::null(), token.as_ptr(), token.len() as CFIndex)).ok_or("CFDataCreate failed")?;
        let keys = [kSecGuestAttributeAudit];
        let vals = [data.0];
        let attrs = Cf::new(CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            vals.as_ptr(),
            1,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        ))
        .ok_or("CFDictionaryCreate failed")?;
        let mut code: CFTypeRef = std::ptr::null();
        let st = SecCodeCopyGuestWithAttributes(std::ptr::null(), attrs.0, 0, &mut code);
        let code = if st == 0 { Cf::new(code) } else { None }.ok_or_else(|| format!("SecCodeCopyGuestWithAttributes: OSStatus {st}"))?;
        let req_text = Cf::new(CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), UTF8)).ok_or("the requirement text")?;
        let mut req: CFTypeRef = std::ptr::null();
        let st = SecRequirementCreateWithString(req_text.0, 0, &mut req);
        let req = if st == 0 { Cf::new(req) } else { None }.ok_or_else(|| format!("SecRequirementCreateWithString: OSStatus {st}"))?;
        let st = SecCodeCheckValidity(code.0, 0, req.0);
        if st == 0 { Ok(()) } else { Err(format!("SecCodeCheckValidity: OSStatus {st}")) }
    }
}

/// The signing identifier of the program file at `path` (the bundle id of an app), or None when it is not signed. It is read
/// from the file with no check of the signature: the identifier is the same in a renamed copy.
pub fn signing_id(path: &str) -> Option<String> {
    // SAFETY: every pointer passed is valid for its call; each object made is owned by a `Cf` and released once. The value of the
    // dictionary is owned by the dictionary (a "get" call) and is only read while `info` lives.
    unsafe {
        let url = Cf::new(CFURLCreateFromFileSystemRepresentation(std::ptr::null(), path.as_ptr(), path.len() as CFIndex, 0))?;
        let mut code: CFTypeRef = std::ptr::null();
        if SecStaticCodeCreateWithPath(url.0, 0, &mut code) != 0 {
            return None;
        }
        let code = Cf::new(code)?;
        let mut info: CFTypeRef = std::ptr::null();
        // 2 = kSecCSSigningInformation: the identifier is in the answer.
        if SecCodeCopySigningInformation(code.0, 2, &mut info) != 0 {
            return None;
        }
        let info = Cf::new(info)?;
        let id = CFDictionaryGetValue(info.0, kSecCodeInfoIdentifier);
        if id.is_null() {
            return None;
        }
        let mut buf = [0 as c_char; 512];
        if CFStringGetCString(id, buf.as_mut_ptr(), buf.len() as CFIndex, UTF8) == 0 {
            return None;
        }
        Some(std::ffi::CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned())
    }
}
