//! `pulse-app`: the main program of the Velopack package. It is the program that `Update.exe` starts after an
//! install and after an update, and that the Start menu entry points to.
//!
//! Why a program of its own, and not the service: a click on the Start menu entry must start the service when it does not run
//! AND open the main screen, as the entry of 2.x opens its window. The service is started by many others with no argument
//! (`pulse start`, the test machine tests), and none of them wants a window. So the service keeps its one job, and this small program
//! decides about the window. It is also the program that does the work of the installer hooks (the Run value, the uninstall),
//! because it answers `--veloapp-*` at once and holds nothing open.
//!
//! - `pulse-app` (a click): start the service if it does not run, open the main screen.
//! - `pulse-app --startup`, or started by Update.exe after an install or an update (`VELOPACK_FIRSTRUN`, `VELOPACK_RESTART`):
//!   start the service only. The tray icon appears; no window.
//! - `pulse-app --veloapp-*`: the hooks.
//! - `pulse-app --remove-pulse` (macOS, an earlier step): "Remove Pulse". A Mac app has no uninstaller, so the program offers the removal
//!   itself: it asks the three choices, stops the programs, removes the entries and the app bundle.
#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

use pulse_service::startup::{is_startup_launch, STARTUP_ARG};
use std::path::PathBuf;
use std::process::Command;

const SERVICE: &str = if cfg!(windows) { "pulse-service.exe" } else { "pulse-service" };
const SHELL: &str = if cfg!(windows) { "pulse-shell.exe" } else { "pulse-shell" };

fn main() {
    let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(std::path::Path::to_path_buf)) else {
        std::process::exit(1);
    };
    answer_installer_hooks(&dir);
    #[cfg(target_os = "macos")]
    if std::env::args().nth(1).as_deref() == Some("--remove-pulse") {
        std::process::exit(remove_pulse(&dir));
    }
    let by_installer = std::env::var_os("VELOPACK_FIRSTRUN").is_some() || std::env::var_os("VELOPACK_RESTART").is_some();
    let quiet = is_startup_launch(std::env::args().skip(1)) || by_installer;
    // The full version runs on this PC: its service counts for everyone. A second, user-mode service must not start beside it.
    if !pulse_service::tofull::full_version_takes_over(&|n| std::env::var(n).ok()) {
        start_service(&dir);
    }
    // A PC without WebView2 cannot open the window: say so (list 4). Not at every login: after the install or by a click.
    #[cfg(windows)]
    if (!is_startup_launch(std::env::args().skip(1)) || std::env::var_os("VELOPACK_FIRSTRUN").is_some()) && !pulse_service::os::install_win::webview2_installed() {
        pulse_service::os::uninstall_dialog_win::webview2_notice();
        return;
    }
    if !quiet {
        open_main_screen(&dir);
    }
}

/// Start the service. A service of this user that runs already ends this copy with the code 3; nothing is lost. The service
/// is told `--startup`: this program decides about the window, so the service never opens one.
fn start_service(dir: &std::path::Path) {
    let service = dir.join(SERVICE);
    if !service.is_file() {
        return;
    }
    let mut cmd = Command::new(service);
    cmd.arg(STARTUP_ARG).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NO_WINDOW
        cmd.creation_flags(0x0000_0008 | 0x0800_0000);
        // The caller's output pipe must not reach the service.
        pulse_update::detach::no_inherit_std_handles();
    }
    let _ = cmd.spawn();
}

/// The screen shell is one instance for each user: a second start hands over to the window that is open. It needs the
/// WebView2 runtime (the C runtime is linked in); without it it cannot open, and `main` has told the person (list 4, the WebView2 notice), so nothing is started here.
fn open_main_screen(dir: &std::path::Path) {
    let shell: PathBuf = dir.join(SHELL);
    if !shell.is_file() {
        return;
    }
    #[cfg(windows)]
    {
        if !pulse_service::os::install_win::webview2_installed() {
            return;
        }
    }
    let _ = Command::new(shell).arg("--open").arg("show_only").spawn();
}

/// The words of the installer (`--veloapp-*`): do the work of the hook and end with 0.
fn answer_installer_hooks(dir: &std::path::Path) {
    #[cfg(windows)]
    {
        use pulse_update::hook_work::{ask_person, data_dir_of, PulseHooks};
        use pulse_update::uninstall::pulse2_folders;
        if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            let mut hooks = PulseHooks {
                entries: pulse_service::os::install_win::UserRegistry,
                data_dir: data_dir_of(&local),
                pulse2_folders: pulse2_folders(&local),
                // The Run value that 2.x wrote is the start at login: the service with its argument.
                run_command: pulse_service::startup::run_command(&dir.join(SERVICE)),
                notes: dir.parent().map(|root| root.join("pulse-hooks.log")),
                current_dir: dir.to_path_buf(),
                // The approved pages (list 4); nobody answers in time: keep the data (`flow::run`).
                ask: Box::new(|| {
                    ask_person(std::env::var("PULSE_TEST_UNINSTALL_CHOICE").ok().as_deref(), || {
                        pulse_update::flow::run(&mut pulse_service::os::uninstall_dialog_win::UninstallPages::new(ask_seconds()))
                    })
                }),
            };
            pulse_update::hooks::exit_if_hook(Some(&mut hooks));
            return;
        }
    }
    let _ = dir;
    pulse_update::hooks::exit_if_hook(None);
}

/// "Remove Pulse" on the Mac. The person chooses what happens to the data (until the approved page exists nobody is
/// asked and the data is kept, as on Windows: `ask_person`), the service is asked to stop, then the entries, the data that the
/// choice names and the app bundle go. Returns the exit code: 0 when everything asked was removed.
#[cfg(target_os = "macos")]
fn remove_pulse(dir: &std::path::Path) -> i32 {
    use pulse_update::mac_remove;
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        eprintln!("pulse-app: HOME is not set");
        return 1;
    };
    // The pages of the Mac are not designed yet (the approved pages of list 4 are the Windows ones): nobody is asked, and the data is
    // kept, unless a development build is given a test choice. A data loss must never come from a missing page.
    let choice = pulse_update::hook_work::ask_person(std::env::var("PULSE_TEST_UNINSTALL_CHOICE").ok().as_deref(), || pulse_update::uninstall::Choice::Keep);
    stop_programs(dir);
    let report = mac_remove::remove_pulse(&home, &system_temp_dirs(), mac_remove::bundle_of(dir).as_deref(), choice);
    for (path, why) in &report.failed {
        eprintln!("pulse-app: could not remove {}: {why}", path.display());
    }
    i32::from(!report.failed.is_empty() || !report.data.failed.is_empty())
}

/// The per-user temp and cache folders of the system, where the system web view keeps files named by our bundle id.
#[cfg(target_os = "macos")]
fn system_temp_dirs() -> Vec<PathBuf> {
    ["DARWIN_USER_TEMP_DIR", "DARWIN_USER_CACHE_DIR"]
        .iter()
        .filter_map(|name| Command::new("/usr/bin/getconf").arg(name).output().ok())
        .filter(|o| o.status.success())
        .map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()))
        .filter(|p| p.is_absolute())
        .collect()
}

/// Stop the service (it ends its helper) and wait until it has gone, at most 15 s. A program that is not there is fine.
#[cfg(target_os = "macos")]
fn stop_programs(dir: &std::path::Path) {
    let cli = dir.join("pulse");
    if cli.is_file() {
        let _ = Command::new(cli).arg("stop").stdin(std::process::Stdio::null()).status();
    }
    let mut stopped = false;
    for _ in 0..30 {
        let running = Command::new("/usr/bin/pgrep").args(["-x", "pulse-service"]).stdout(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
        if !running {
            stopped = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    if !stopped {
        eprintln!("pulse-app: the service did not stop in 15 s");
    }
    end_window(dir);
}

/// End the open window (`pulse-shell` of this bundle): it does not end with the service, and it would keep running without its files.
/// Only the program of this bundle (the full path) is matched. Politely first, then forced after 5 s.
#[cfg(target_os = "macos")]
fn end_window(dir: &std::path::Path) {
    let pattern = format!("^{}/pulse-shell", dir.display().to_string().replace('.', "[.]"));
    let alive = || Command::new("/usr/bin/pgrep").args(["-f", &pattern]).stdout(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
    for signal in ["-TERM", "-KILL"] {
        if !alive() {
            return;
        }
        let _ = Command::new("/usr/bin/pkill").args([signal, "-f", &pattern]).status();
        for _ in 0..10 {
            if !alive() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    }
    eprintln!("pulse-app: the window did not end");
}

/// How long the uninstall pages wait. A development build can shorten it (`PULSE_TEST_ASK_SECONDS`) for the system test.
#[cfg(windows)]
fn ask_seconds() -> u64 {
    #[cfg(feature = "dev-feed")]
    if let Some(n) = std::env::var("PULSE_TEST_ASK_SECONDS").ok().and_then(|v| v.trim().parse().ok()) {
        return n;
    }
    pulse_update::flow::ASK_SECONDS
}
