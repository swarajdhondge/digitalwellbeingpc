// The screen shell. In a release build on Windows it has no console window.
#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

mod app;

fn main() -> std::process::ExitCode {
    // Update.exe sends `--veloapp-*` words to every program of the package and kills it after 15 s.
    pulse_update::hooks::exit_if_hook(None);
    app::run()
}
