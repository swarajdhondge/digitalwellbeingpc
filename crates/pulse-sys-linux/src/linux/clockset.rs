//! The kernel's notice that the wall clock was set (spec 2.4, `clock_change`): a `timerfd` on `CLOCK_REALTIME` with
//! an absolute time far ahead and `TFD_TIMER_CANCEL_ON_SET`. When something sets the clock, the kernel cancels the
//! timer and the read fails with `ECANCELED`. No polling of the clock.
//!
//! The size of the jump is the move of `wall - mono` between two notices: the monotonic clock does not jump, so the
//! move is the amount that the wall clock was set by.

use super::clock;
use std::ffi::c_int;
use std::io;

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

#[repr(C)]
struct Itimerspec {
    it_interval: Timespec,
    it_value: Timespec,
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

unsafe extern "C" {
    fn timerfd_create(clock: c_int, flags: c_int) -> c_int;
    fn timerfd_settime(fd: c_int, flags: c_int, new: *const Itimerspec, old: *mut Itimerspec) -> c_int;
    fn read(fd: c_int, buf: *mut std::ffi::c_void, count: usize) -> isize;
    fn poll(fds: *mut PollFd, n: u64, timeout_ms: c_int) -> c_int;
    fn close(fd: c_int) -> c_int;
}

const CLOCK_REALTIME: c_int = 0;
const TFD_CLOEXEC: c_int = 0o2_000_000;
const TFD_TIMER_ABSTIME: c_int = 1;
const TFD_TIMER_CANCEL_ON_SET: c_int = 2;
const POLLIN: i16 = 1;
const ECANCELED: i32 = 125;
/// About the year 2230: far enough that the timer never ends by itself, and inside the range of the kernel.
const FAR_FUTURE_S: i64 = 8_000_000_000;

pub struct ClockWatch {
    fd: c_int,
}

impl ClockWatch {
    pub fn new() -> io::Result<Self> {
        // SAFETY: plain call; the result is checked.
        let fd = unsafe { timerfd_create(CLOCK_REALTIME, TFD_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let watch = ClockWatch { fd };
        watch.arm()?;
        Ok(watch)
    }

    fn arm(&self) -> io::Result<()> {
        let spec = Itimerspec {
            it_interval: Timespec { tv_sec: 0, tv_nsec: 0 },
            it_value: Timespec { tv_sec: FAR_FUTURE_S, tv_nsec: 0 },
        };
        // SAFETY: `fd` is ours and open; `spec` is valid; the old value is not wanted.
        let rc = unsafe { timerfd_settime(self.fd, TFD_TIMER_ABSTIME | TFD_TIMER_CANCEL_ON_SET, &spec, std::ptr::null_mut()) };
        if rc != 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    /// Wait up to `timeout_ms`. `Ok(true)`: the clock was set (the timer is armed again). `Ok(false)`: nothing happened.
    pub fn wait(&self, timeout_ms: i32) -> io::Result<bool> {
        let mut fds = PollFd { fd: self.fd, events: POLLIN, revents: 0 };
        // SAFETY: one valid entry.
        let n = unsafe { poll(&mut fds, 1, timeout_ms) };
        if n < 0 {
            let e = io::Error::last_os_error();
            return if e.kind() == io::ErrorKind::Interrupted { Ok(false) } else { Err(e) };
        }
        if n == 0 {
            return Ok(false);
        }
        let mut buf = [0u8; 8];
        // SAFETY: valid buffer of 8 bytes, which is what a timerfd read needs.
        let r = unsafe { read(self.fd, buf.as_mut_ptr().cast(), buf.len()) };
        if r < 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() == Some(ECANCELED) {
                self.arm()?;
                return Ok(true);
            }
            return Err(e);
        }
        Ok(false)
    }
}

impl Drop for ClockWatch {
    fn drop(&mut self) {
        // SAFETY: `fd` is ours and closed once.
        unsafe { close(self.fd) };
    }
}

/// `wall - mono` in milliseconds now.
pub fn offset_now() -> i64 {
    let mono = clock::mono_ms() as i64;
    clock::wall_utc_ms() - mono
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_clock_gives_no_notice() {
        let w = ClockWatch::new().expect("timerfd");
        assert_eq!(w.wait(50).expect("wait"), false);
    }

    #[test]
    fn offset_is_stable_between_two_reads() {
        let a = offset_now();
        let b = offset_now();
        assert!((b - a).abs() < 50, "{a} {b}");
    }
}
