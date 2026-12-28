//! Keep the standard handles of this program out of a child.
//!
//! On Windows `Stdio::null` replaces the three standard handles of the child, but `CreateProcess` still passes every
//! handle of this program that can be inherited. The pipe that the caller gave to this program is one, so `x=$(pulse start)`
//! would never return while the child runs. Call [`no_inherit_std_handles`] before `spawn`. On other systems it does nothing.

/// Clear the inherit flag of the standard input, output and error handle. A null, invalid or non-inheritable handle is skipped.
#[cfg(windows)]
pub fn no_inherit_std_handles() {
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: GetStdHandle only reads the handle table of this process; SetHandleInformation changes a flag of a handle
        // that this process owns. A failed call changes nothing, so its result needs no action beyond the skip above.
        unsafe {
            let handle = GetStdHandle(which);
            if handle.is_null() || handle == INVALID_HANDLE_VALUE {
                continue;
            }
            SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
        }
    }
}

#[cfg(not(windows))]
pub fn no_inherit_std_handles() {}
