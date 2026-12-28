//! The system part for Windows (stage 1): the Windows column of `spec/system-part.md`.
//!
//! Built from two kinds of code:
//! - Pure code, tested in a macOS test machine: the capability list ([`caps`]), the idle notices ([`idle`]) and the name
//!   rules of 2.x ([`names`]).
//! - Windows code ([`win`], only on Windows): one UI thread owns the foreground hook, the hidden window for the
//!   session, power and time messages, and the idle timer. The hook is installed and removed on that one thread
//!   (a weak spot of 2.x). Sound reads Core Audio through COM interfaces declared by hand, and alerts are Windows
//!   notifications (WinRT) through hand declared interfaces too: no `windows` crate.
//!
//! The helper (`pulse-helper`) holds a [`WindowsSystemPart`] and speaks the door for it.

pub mod alert;
pub mod caps;
pub mod idle;
pub mod names;
pub mod tray_menu;

#[cfg(windows)]
pub mod win;

#[cfg(windows)]
pub use win::WindowsSystemPart;
