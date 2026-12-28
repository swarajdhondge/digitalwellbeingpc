//! The service program. User mode (the default): it serves the door of the user who starts it. System mode (`--system`):
//! one service for the PC, started by the system as SYSTEM or root. On Windows `--service` is the same, started by the Service
//! Control Manager. The installer of the full version registers it.
//!
//! In the Velopack package the main program is `pulse-app`, not this one (`src/bin/pulse-app.rs`). This program is
//! still a window program in a release build on Windows, so that no console window opens when `pulse-app`, the helper's
//! parent or the login entry starts it.
#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

use pulse_service::config::{data_dir_for_system, data_dir_for_user, Config};
use pulse_service::StartError;

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    // The short child that writes an export as the caller (macOS and Linux, system mode, door E.3). It has the ids of the caller already,
    // and it touches nothing of the service: handled before anything else starts.
    #[cfg(unix)]
    if words.first().map(String::as_str) == Some(pulse_service::export_as::CHILD_WORD) {
        std::process::exit(pulse_service::export_as::child_main());
    }
    if let Some(code) = help_word(&words).or_else(|| family_reset_word(&words)).or_else(|| path_words(&words)).or_else(|| pulse_service::fullupdate::apply_update_word(&words)) {
        std::process::exit(code);
    }
    // Update.exe may send `--veloapp-*` words to every program of the package and kills it after 15 s: answer them first,
    // at once, before the data file or the door is touched. The work of the hooks is in `pulse-app`.
    pulse_update::hooks::exit_if_hook(None);
    let lookup = |name: &str| std::env::var(name).ok();
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The full version runs on this PC: a user-mode service beside it would write its own login entry and its own limits. End with
    // the code 3 ("another service runs"), as for a second start of the same user.
    // A person whose move to the full version did not pass keeps the light service (`tofull::light_may_run_beside_full`).
    if !args.iter().any(|a| a == "--system" || a == "--service") && pulse_service::tofull::full_version_takes_over(&lookup) {
        eprintln!("The full version of Pulse runs on this PC: no service of this user is started.");
        if !pulse_service::startup::is_startup_launch(args.iter().cloned()) {
            show_existing_window();
        }
        std::process::exit(3);
    }
    let as_service = cfg!(windows) && args.iter().any(|a| a == "--service");
    let system = as_service || args.iter().any(|a| a == "--system");
    let mut cfg = if system {
        Config::system_mode(data_dir_for_system(&lookup))
    } else {
        match data_dir_for_user(&lookup) {
            Ok(d) => Config::user_mode(d),
            Err(e) => {
                eprintln!("Pulse could not find its data folder: {e}");
                std::process::exit(1);
            }
        }
    };
    // The old Pulse 2.x folders of this person: imported on the first start, never changed. The service of the PC
    // (system mode) runs as SYSTEM and has no user folder to look in: a person's own sign-in imports.
    if cfg!(windows) && !system {
        if let Some(local) = lookup("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            cfg.import_sources = pulse_store::import::find_sources(std::path::Path::new(&local));
            // `import.start` and `data.delete_pulse_2` look at the same place again when a person asks.
            cfg.importer = Box::new(pulse_service::importer::StoreImporter::new().with_local_app_data(std::path::PathBuf::from(&local)));
        }
    }
    // The helper program sits next to the service program. The service starts it as its child.
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(std::path::Path::to_path_buf)) {
        let plain = dir.join(if cfg!(windows) { "pulse-helper.exe" } else { "pulse-helper" });
        // macOS: alerts need the helper inside an app bundle, so the bundle is preferred.
        let bundled = dir.join("Pulse Helper.app/Contents/MacOS/pulse-helper");
        let helper = if cfg!(target_os = "macos") && bundled.is_file() { bundled } else { plain };
        if helper.is_file() {
            cfg.helper_program = Some(helper);
        }
    }
    // The updater: an installed package with a feed folder updates itself; a development build says why not.
    if let Ok(exe) = std::env::current_exe() {
        cfg.updater = pulse_service::updater::PackageUpdater::for_program(&exe, update_feed(&lookup), update_test_url(&lookup));
        // The full install (system mode): the same release page, the tar package of its own channel, applied by the update step.
        #[cfg(any(windows, target_os = "macos"))]
        if system {
            cfg.updater = pulse_service::updater::PackageUpdater::for_system(&exe, &cfg.data_dir, update_test_url(&lookup));
        }
    }
    // Start at login: the Run value starts this program with `--startup`. The service keeps the value in step
    // with the setting. The login start shows no window: the helper that the service starts shows the tray icon.
    let startup_launch = pulse_service::startup::is_startup_launch(std::env::args().skip(1));
    #[cfg(windows)]
    if let (false, Ok(exe)) = (system, std::env::current_exe()) {
        // In the Store package the entry is the startup task of the manifest, which starts this program with no argument.
        cfg.login_entry = Some(if pulse_sys_windows::win::package::is_packaged() {
            Box::new(pulse_service::os::StartupTaskEntry)
        } else {
            Box::new(pulse_service::os::RunEntry::new(pulse_service::startup::run_command(&exe)))
        });
    }
    // Linux: in user mode the XDG autostart file is the login entry. The packages are files on the release page: the
    // updater only tells that a newer version exists, and Settings opens the release page.
    #[cfg(target_os = "linux")]
    {
        if let (false, Ok(exe)) = (system, std::env::current_exe()) {
            let lookup_env = |n: &str| std::env::var(n).ok();
            match pulse_service::os::XdgEntry::new(lookup_env("XDG_CONFIG_HOME").as_deref(), lookup_env("HOME").as_deref(), exe) {
                Ok(entry) => cfg.login_entry = Some(Box::new(entry)),
                Err(e) => eprintln!("Pulse cannot start at login: {e}"),
            }
        }
        cfg.updater = pulse_service::updater::PackageUpdater::notice_only(update_test_url(&lookup));
    }
    // macOS: a LaunchAgent file of the user starts this program at login.
    #[cfg(target_os = "macos")]
    if let (false, Ok(exe), Some(dir)) =
        (system, std::env::current_exe(), pulse_service::os::launch_agent::agents_dir(std::env::var("HOME").ok().as_deref()))
    {
        cfg.login_entry = Some(Box::new(pulse_service::os::launch_agent::LaunchAgentEntry::new(dir, exe)));
    }
    #[cfg(windows)]
    if as_service {
        if let Err(e) = pulse_service::winsvc::run(cfg) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(windows)]
    let light_dir = cfg.data_dir.clone();
    let data_dir = cfg.data_dir.clone();
    match pulse_service::start(cfg) {
        Ok(running) => {
            // launchd and systemd stop a system service with SIGTERM: ask the service to stop, so the file closes cleanly.
            #[cfg(unix)]
            if system {
                pulse_service::os::stop_on_terminate(running.stop_handle());
            }
            // The light version asks once whether to switch on the full version. The program must not end under a move
            // that runs: `finish` waits for it.
            #[cfg(windows)]
            let offering = if system { None } else { pulse_service::os::tofull_win::spawn_offer(running.stop_handle(), light_dir) };
            running.wait();
            #[cfg(windows)]
            if let Some(o) = offering {
                o.finish();
            }
        }
        Err(e) => {
            // One instance: a person who starts Pulse by hand while it runs gets the window that exists. A start at
            // login never does (the first one shows no window).
            if matches!(e, StartError::AlreadyRunning(_)) && !startup_launch {
                show_existing_window();
            }
            // The words say why. Exit code 3: another service of this user runs; 1: any other reason.
            eprintln!("{e}");
            // The program has no console: the person is told in a window (the reason is in the log already, `start` wrote it).
            pulse_service::diskfull::tell_person(&e, &data_dir);
            std::process::exit(if matches!(e, StartError::AlreadyRunning(_)) { 3 } else { 1 });
        }
    }
}

/// The folder of the update feed. Only a development build (feature `dev-feed`) has one: `PULSE_TEST_MODE=1` with
/// `PULSE_TEST_UPDATE_FEED=<folder>`. A release build has no feed yet: no release exists ("must not change").
#[allow(unused_variables)]
fn update_feed(lookup: &dyn Fn(&str) -> Option<String>) -> Option<std::path::PathBuf> {
    #[cfg(feature = "dev-feed")]
    {
        return pulse_update::feed::test_feed(lookup("PULSE_TEST_MODE").as_deref(), lookup("PULSE_TEST_UPDATE_FEED").as_deref());
    }
    #[cfg(not(feature = "dev-feed"))]
    None
}

/// The test address of the release feed (a development build with `dev-feed` and `PULSE_TEST_MODE=1` only; a release build has none).
fn update_test_url(lookup: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    #[cfg(feature = "dev-feed")]
    {
        return pulse_update::feed::test_url(lookup("PULSE_TEST_MODE").as_deref(), lookup("PULSE_TEST_UPDATE_URL").as_deref());
    }
    #[cfg(not(feature = "dev-feed"))]
    {
        let _ = lookup;
        None
    }
}

/// Start the screen shell, which is one instance for each user: a second start hands over to the window that is open.
/// The file name is the one of `pulse-helper::shell` (the helper opens the same program for a tray click).
fn show_existing_window() {
    let name = if cfg!(windows) { "pulse-shell.exe" } else { "pulse-shell" };
    let Some(shell) = std::env::current_exe().ok().map(|e| e.with_file_name(name)).filter(|p| p.is_file()) else {
        return;
    };
    // The second start runs under a caller that waits for the end of its pipes (a test, `x=$(pulse)`): keep them out of the
    // window, which lives on (on Windows `Stdio::null` alone leaves the inheritable handles open).
    pulse_update::detach::no_inherit_std_handles();
    if let Err(e) = std::process::Command::new(shell)
        .arg("--open")
        .arg("show_only")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn() {
        eprintln!("Pulse is running; the window could not be opened: {e}");
    }
}

/// The words `--path-add` and `--path-remove`: put the folder of this program on the PATH of the user, or take it
/// off. The install and update hooks of an earlier step run the first, the uninstaller the second. Both change nothing when the
/// PATH is already right, never rewrite another entry, and end with code 0 (a hook that fails would break the install; the
/// reason goes to the error output). `None`: the words are not there and the service starts as usual.
fn path_words(args: &[String]) -> Option<i32> {
    let add = args.iter().any(|a| a == "--path-add");
    let remove = args.iter().any(|a| a == "--path-remove");
    if !add && !remove {
        return None;
    }
    #[cfg(windows)]
    {
        let folder = std::env::current_exe().ok().and_then(|e| e.parent().map(std::path::Path::to_path_buf));
        let Some(folder) = folder else {
            eprintln!("Pulse could not find the folder of its programs, so the PATH was not changed.");
            return Some(0);
        };
        let done = if remove { pulse_service::os::path_env::remove(&folder) } else { pulse_service::os::path_env::add(&folder) };
        match done {
            Ok(changed) => println!("PATH {}: {}", if remove { "remove" } else { "add" }, if changed { "changed" } else { "nothing to do" }),
            Err(e) => eprintln!("The PATH could not be changed: {e}"),
        }
    }
    #[cfg(not(windows))]
    eprintln!("The PATH words are for Windows. This system has its own entry (stage 3).");
    Some(0)
}

/// The word `--help` (or `-h`): what this program does and its words. Not for the light version, which an ordinary person starts
/// from the Start menu; the words are for the installer and for an administrator.
fn help_word(args: &[String]) -> Option<i32> {
    if !args.iter().any(|a| a == "--help" || a == "-h") {
        return None;
    }
    let lang = pulse_texts::resolve(&pulse_texts::system_language());
    println!("{}", pulse_texts::get_in(lang, "Service_Help"));
    Some(0)
}

/// The word `--family-reset <user>`: an administrator resets family mode of one user whose PIN is lost. The service
/// must be stopped. Exit code 0: done, or family mode was off; 1: refused or failed; 2: no user named. The words are in the language
/// of the system.
fn family_reset_word(args: &[String]) -> Option<i32> {
    use pulse_service::family_reset::{reset, Done, Fault};
    let at = args.iter().position(|a| a == "--family-reset")?;
    let lang = pulse_texts::resolve(&pulse_texts::system_language());
    let format_in_system = |key: &str, a: &[&str]| pulse_texts::format_in(lang, key, a);
    let Some(user) = args.get(at + 1).filter(|u| !u.is_empty() && !u.starts_with("--")) else {
        eprintln!("{}", format_in_system("Family_Reset_NeedUser", &[]));
        return Some(2);
    };
    let lookup = |name: &str| std::env::var(name).ok();
    let data_dir = data_dir_for_system(&lookup);
    let who = match pulse_service::os::own_identity() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("{}", format_in_system("Family_Reset_Failed", &[&e.to_string()]));
            return Some(1);
        }
    };
    let clock = pulse_service::clock::SystemClock;
    let utc = pulse_service::clock::Clock::utc_ms(&clock);
    let open_log = || {
        pulse_service::log::Logger::open(&data_dir, Box::new(|| {
            let now = pulse_service::clock::Clock::utc_ms(&pulse_service::clock::SystemClock);
            (now, pulse_service::os::local_offset_min(now))
        }))
    };
    let params = pulse_store::OpenParams::new(utc, pulse_service::os::os_code(), &pulse_update::version::app_version());
    match reset(&data_dir, user, &who, &params, open_log) {
        Ok(Done::Reset) => {
            println!("{}", format_in_system("Family_Reset_Done", &[user]));
            Some(0)
        }
        Ok(Done::WasOff) => {
            println!("{}", format_in_system("Family_Reset_WasOff", &[user]));
            Some(0)
        }
        Err(fault) => {
            let text = match &fault {
                Fault::NotAdmin => format_in_system("Family_Reset_NotAdmin", &[]),
                Fault::ServiceRuns => format_in_system("Family_Reset_Running", &[]),
                Fault::NoData => format_in_system("Family_Reset_NoData", &[&data_dir.display().to_string()]),
                Fault::UnknownUser(u) => format_in_system("Family_Reset_UnknownUser", &[u]),
                Fault::Store(e) => format_in_system("Family_Reset_Failed", &[&e.to_string()]),
            };
            eprintln!("{text}");
            Some(1)
        }
    }
}
