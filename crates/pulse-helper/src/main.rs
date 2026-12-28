//! `pulse-helper`: the helper program. It connects to the door of the service and serves the system part of its
//! system: Windows (`crates/pulse-sys-windows`), macOS (`crates/pulse-sys-macos`) and Linux (`crates/pulse-sys-linux`).
//! In a release build on Windows it is a window program with no window: no console opens when the service starts it.
#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
mod linux_main;
#[cfg(windows)]
mod windows_main;

#[cfg(target_os = "macos")]
mod macos_main;

#[cfg(windows)]
fn main() {
    // Update.exe sends `--veloapp-*` words to every program of the package and kills it after 15 s.
    pulse_update::hooks::exit_if_hook(None);
    std::process::exit(windows_main::main());
}

#[cfg(target_os = "macos")]
fn main() {
    std::process::exit(macos_main::main());
}

#[cfg(target_os = "linux")]
fn main() {
    std::process::exit(linux_main::main());
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn main() {
    pulse_update::hooks::exit_if_hook(None);
    eprintln!("pulse-helper: the helper of this system is built in stage 3");
    std::process::exit(2);
}
