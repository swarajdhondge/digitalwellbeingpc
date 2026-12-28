//! The system part for Linux, the part that GNOME and KDE share: the GNOME and KDE columns of
//! `spec/system-part.md` for the items that do not depend on the desktop.
//!
//! Built from two kinds of code:
//! - Pure code, tested in a macOS test machine and a Linux test machine: the capability list ([`caps`]), the desktop and session
//!   type ([`desktop`]), display names from desktop files ([`names`]), app icons ([`icons`]), the lock rules ([`session_rules`]), the
//!   alert actions ([`alert`]), the sound rules ([`sound`]) and the XDG autostart file ([`autostart`]).
//! - Linux code ([`linux`], only on Linux): the two clocks, session events from logind, the screen saver, the
//!   time zone and the kernel's clock-set notice, and alerts through `org.freedesktop.Notifications`.
//!
//! GNOME (Wayland) adds, in `linux/gnome.rs` and `linux/idle.rs`: the front app, the full-screen state and
//! minimize through the Pulse add-on (`linux/gnome-extension/`), idle through Mutter's idle watches, and a `limited` tray.
//! KWin script and its idle notice:. Until it exists, those items are `no` on KDE.
//! Sound is read through the PulseAudio protocol (`linux/audio.rs`; PipeWire answers it): the volume, the
//! device and the playing apps, with no peak meter, so the level is `limited`.
//!
//! The helper (`pulse-helper`) holds a [`LinuxSystemPart`] and speaks the door for it.

pub mod alert;
pub mod autostart;
pub mod caps;
pub mod desktop;
pub mod icons;
pub mod idle_rules;
pub mod names;
pub mod session_rules;
pub mod sound;

#[cfg(target_os = "linux")]
pub mod linux;

#[cfg(target_os = "linux")]
pub use linux::{LinuxSystemPart, Waker};
