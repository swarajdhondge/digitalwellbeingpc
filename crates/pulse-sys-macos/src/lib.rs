//! The system part for macOS (stage 3): the macOS column of `spec/system-part.md`, for the tracking items:
//! front app (event and query), idle (notices and counter), session events, full-screen state, display name and the
//! local offset. Sound is an earlier step (`sound`, `mac/audio.rs`). an earlier step adds the alerts ([`mac::notify`]), the menu bar icon
//! ([`mac::tray`]) and the language; start at login is the LaunchAgent of the service (`pulse-service`, `os::launch_agent`).
//!
//! Built from two kinds of code, as `pulse-sys-windows` is:
//! - Pure code, tested everywhere: the capability list ([`caps`]), what is in front ([`front`]), the full-screen rule
//!   ([`fullscreen`]) and the GeneratedUID text ([`ids`]).
//! - macOS code ([`mac`], only on macOS). **The main thread runs the run loop** ([`MainLoop::run`]): `NSWorkspace` and
//!   the distributed notifications are delivered there, and every API of AppKit that comes later (an earlier step: the menu bar
//!   icon) wants that thread. The helper loop runs on another thread and holds the [`MacSystemPart`]. The idle timer is
//!   the run loop's own wait.
//!
//! The monotonic clock is `mach_continuous_time`: it counts the time asleep.

pub mod caps;
pub mod front;
pub mod fullscreen;
pub mod ids;
pub mod sound;

#[cfg(target_os = "macos")]
pub mod mac;

#[cfg(target_os = "macos")]
pub use mac::{MacSystemPart, MainLoop, Waker, language_tag, times_now, wait_for_click};
