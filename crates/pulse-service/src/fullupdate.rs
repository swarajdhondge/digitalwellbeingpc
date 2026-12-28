//! The update step of the full install: `pulse-service --apply-update <package> <signature> <version>`, run by an admin or by SYSTEM.
//!
//! The package is copied into the staging folder of the machine data (admin only), the signature is checked against the key built into this program
//! (`pulse_update::sign::built_in_key`), the version must be newer than the installed one, and only then are the files replaced one by one with a way
//! back. If the new service does not answer `hello` with the new version within 30 s, the old files come back. The logic and its tests are in
//! `pulse_update::sysupdate` and `pulse_update::folder_swap`; this file only joins them to the system (the service entry and the door).
//! Windows and macOS (the other systems answer "built for Windows and macOS only so far").
//!
//! Windows: the step does not run from the folder that it replaces: it copies its own program into the staging folder and runs the copy
//! (`--program-dir` names the folder to replace). So no file of the program folder is open when the old files are removed after the update.
//!
//! macOS: the step must run as root (`sudo pulse-service --apply-update...`). A running program file can be renamed on macOS, so the step runs from
//! the folder that it replaces and needs no copy of itself (`--program-dir` is optional: the default is the folder of this program, the
//! `Contents/MacOS` folder of `Pulse.app`). The launch daemon `com.digitalwellbeingpc.pulse.service` and the LaunchAgent `com.digitalwellbeingpc.pulse.helper` of the person in front are
//! stopped with `launchctl bootout` and started again with `launchctl bootstrap` (the same calls as the installer script). The data folder and the
//! program folder must belong to root and be closed to others, or the step refuses.

/// The word of the command line. `None`: the words are not there and the service starts as usual. `Some(code)`: the exit code.
pub fn apply_update_word(args: &[String]) -> Option<i32> {
    let at = args.iter().position(|a| a == "--apply-update")?;
    let rest = &args[at + 1..];
    let (payload, signature, version, program_dir) = match rest {
        [p, s, v] => (p, s, v, None),
        [p, s, v, flag, dir] if flag == "--program-dir" => (p, s, v, Some(std::path::PathBuf::from(dir))),
        _ => {
            eprintln!("usage: pulse-service --apply-update <package> <signature> <version>");
            return Some(2);
        }
    };
    #[cfg(windows)]
    if program_dir.is_none() {
        return Some(relaunch_from_staging(payload, signature, version));
    }
    Some(match run(std::path::Path::new(payload), std::path::Path::new(signature), version, program_dir) {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(e) => {
            eprintln!("{e}");
            1
        }
    })
}

/// Copy this program into the staging folder and run the copy with the same words and `--program-dir`. Returns the exit code of the copy.
#[cfg(windows)]
fn relaunch_from_staging(payload: &str, signature: &str, version: &str) -> i32 {
    let go = || -> Result<i32, String> {
        let exe = std::env::current_exe().map_err(|e| format!("update refused: cannot find this program: {e}"))?;
        let program_dir = exe.parent().ok_or("update refused: this program has no folder")?.to_path_buf();
        let data = crate::config::data_dir_for_system(&|n| std::env::var(n).ok());
        // A normal user may have made the data folder first: move such a folder aside (never delete it) before anything goes in.
        crate::os::move_aside_if_untrusted(&data).map_err(|e| format!("update refused: cannot check {}: {e}", data.display()))?;
        let staging = data.join("update-staging");
        std::fs::create_dir_all(&staging).map_err(|e| format!("update refused: cannot make {}: {e}", staging.display()))?;
        // The data folder must be closed to normal users (and owned by SYSTEM) before anything is put in it.
        crate::os::lock_data_dir(&data).map_err(|e| format!("update refused: cannot close {} to normal users: {e}", data.display()))?;
        // A new folder for each update, made by this call (it fails if the name is taken), so no file that was there before is loaded
        // by the copy (a planted DLL). It takes the closed access list of its parent.
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let step_dir = staging.join(format!("step-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&step_dir).map_err(|e| format!("update refused: cannot make {}: {e}", step_dir.display()))?;
        crate::os::lock_data_dir(&data).map_err(|e| format!("update refused: {} is not safe: {e}", step_dir.display()))?;
        let copy = step_dir.join("pulse-service.exe");
        std::fs::copy(&exe, &copy).map_err(|e| format!("update refused: cannot copy this program to {}: {e}", copy.display()))?;
        let status = std::process::Command::new(&copy)
            .args(["--apply-update", payload, signature, version, "--program-dir"])
            .arg(&program_dir)
            .status()
            .map_err(|e| format!("update refused: cannot start {}: {e}", copy.display()))?;
        let code = status.code().unwrap_or(1);
        if code == 0 {
            // The update went through: the folders of earlier updates are not needed. The one that ran now stays until the next start.
            crate::os::remove_old_update_steps(&staging, Some(&step_dir), std::time::Duration::ZERO);
        }
        Ok(code)
    };
    go().unwrap_or_else(|e| {
        eprintln!("{e}");
        1
    })
}

#[cfg(windows)]
fn run(payload: &std::path::Path, signature: &std::path::Path, version: &str, program_dir: Option<std::path::PathBuf>) -> Result<String, String> {
    use pulse_update::folder_swap::FolderSwap;
    use pulse_update::sysupdate::{update_step, Outcome, HELLO_WAIT};
    use pulse_update::version::Version;
    use std::time::Duration;

    let verifier = match pulse_update::sign::built_in_key() {
        Some(Ok(v)) => v,
        Some(Err(e)) => return Err(format!("update refused: the key built into this program is not good: {e}")),
        None => return Err("update refused: this build has no update key".to_string()),
    };
    let program_dir = program_dir.ok_or("update refused: no program folder")?;
    let installed = pulse_update::version::installed_version(&program_dir)
        .and_then(|t| Version::parse(&t))
        .ok_or("update refused: the installed version is not a version")?;
    let data = crate::config::data_dir_for_system(&|n| std::env::var(n).ok());
    let staging = data.join("update-staging");
    let wanted = version.to_string();
    let dir_stop = program_dir.clone();
    let mut swap = FolderSwap::new(
        program_dir,
        staging.join("work"),
        // The helpers and windows of the old files must end too: a running program keeps its file, so it could not be removed (the new service starts the helpers again).
        Box::new(move || {
            service_control("stop")?;
            end_programs_in(&dir_stop)
        }),
        Box::new(|| service_control("start")),
        Box::new(move || hello_has_version(&wanted)),
    );
    let outcome = update_step(payload, signature, version, &installed, &staging, &verifier, &mut swap, HELLO_WAIT, Duration::from_millis(500))
        .map_err(|r| r.to_string())?;
    match outcome {
        Outcome::Updated => Ok(format!("updated to {version}")),
        Outcome::RolledBack(why) => Err(format!("update failed, the old version runs again: {why}")),
        Outcome::RollbackFailed(why) => Err(format!("update failed and the old files could not be put back: {why}")),
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
fn run(_payload: &std::path::Path, _signature: &std::path::Path, _version: &str, _program_dir: Option<std::path::PathBuf>) -> Result<String, String> {
    Err("update refused: the update step of the full install is built for Windows and macOS only so far".to_string())
}

/// The steps 1 to 5 of the update for a system that replaces the files one by one (`FolderSwap`), with the system parts as closures:
/// `stop` ends the service, `start` starts it, `hello` is true once the new service answers with the new version. The macOS step and its tests use it.
#[cfg(any(target_os = "macos", all(test, unix)))]
#[allow(clippy::too_many_arguments)]
fn apply_with(
    payload: &std::path::Path,
    signature: &std::path::Path,
    version: &str,
    program_dir: std::path::PathBuf,
    staging: &std::path::Path,
    verifier: &dyn pulse_update::sysupdate::Verifier,
    stop: Box<dyn FnMut() -> Result<(), String>>,
    start: Box<dyn FnMut() -> Result<(), String>>,
    hello: Box<dyn FnMut() -> bool>,
    wait: std::time::Duration,
    poll: std::time::Duration,
) -> Result<String, String> {
    use pulse_update::folder_swap::FolderSwap;
    use pulse_update::sysupdate::{update_step, Outcome};
    use pulse_update::version::Version;

    let installed = pulse_update::version::installed_version(&program_dir)
        .and_then(|t| Version::parse(&t))
        .ok_or("update refused: the installed version is not a version")?;
    let mut swap = FolderSwap::new(program_dir, staging.join("work"), stop, start, hello);
    match update_step(payload, signature, version, &installed, staging, verifier, &mut swap, wait, poll).map_err(|r| r.to_string())? {
        Outcome::Updated => Ok(format!("updated to {version}")),
        Outcome::RolledBack(why) => Err(format!("update failed, the old version runs again: {why}")),
        Outcome::RollbackFailed(why) => Err(format!("update failed and the old files could not be put back: {why}")),
    }
}

/// What is wrong with a folder that holds programs or the staging, or `None`. `mode` is the permission bits; `uid` the owner.
/// The folder must be a real folder (not a link), owned by root, and not writable by the group or by others.
#[cfg(any(target_os = "macos", all(test, unix)))]
fn dir_problem(is_dir: bool, uid: u32, mode: u32) -> Option<&'static str> {
    if !is_dir {
        Some("it is not a folder (or it is a link)")
    } else if uid != 0 {
        Some("it does not belong to root")
    } else if mode & 0o022 != 0 {
        Some("the group or others may write in it")
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
fn run(payload: &std::path::Path, signature: &std::path::Path, version: &str, program_dir: Option<std::path::PathBuf>) -> Result<String, String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    use std::time::Duration;

    if pulse_door_client::own_uid() != 0 {
        return Err("update refused: the update step needs an administrator (run it as root)".to_string());
    }
    let verifier = match pulse_update::sign::built_in_key() {
        Some(Ok(v)) => v,
        Some(Err(e)) => return Err(format!("update refused: the key built into this program is not good: {e}")),
        None => return Err("update refused: this build has no update key".to_string()),
    };
    let program_dir = match program_dir {
        Some(d) => d,
        None => std::env::current_exe()
            .map_err(|e| format!("update refused: cannot find this program: {e}"))?
            .parent()
            .ok_or("update refused: this program has no folder")?
            .to_path_buf(),
    };
    let closed = |p: &std::path::Path, what: &str| -> Result<(), String> {
        let m = std::fs::symlink_metadata(p).map_err(|e| format!("update refused: cannot check the {what} {}: {e}", p.display()))?;
        match dir_problem(m.is_dir(), m.uid(), m.mode()) {
            Some(why) => Err(format!("update refused: the {what} {} is not safe: {why}", p.display())),
            None => Ok(()),
        }
    };
    closed(&program_dir, "program folder")?;
    let data = crate::config::data_dir_for_system(&|n| std::env::var(n).ok());
    closed(&data, "data folder")?;
    // The staging folder is root's alone (0700): nobody else can put a file in it between the copy and the check.
    let staging = data.join("update-staging");
    match std::fs::DirBuilder::new().mode(0o700).create(&staging) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("update refused: cannot make {}: {e}", staging.display())),
    }
    let m = std::fs::symlink_metadata(&staging).map_err(|e| format!("update refused: cannot check {}: {e}", staging.display()))?;
    if let Some(why) = dir_problem(m.is_dir(), m.uid(), m.mode()).or(if m.mode() & 0o077 != 0 { Some("others may read it") } else { None }) {
        return Err(format!("update refused: the staging folder {} is not safe: {why}", staging.display()));
    }
    let dir_for_stop = program_dir.clone();
    let dir_for_start = program_dir.clone();
    let wanted = version.to_string();
    apply_with(
        payload,
        signature,
        version,
        program_dir,
        &staging,
        &verifier,
        Box::new(move || mac::stop(&dir_for_stop)),
        Box::new(move || mac::start(&dir_for_start)),
        Box::new(move || hello_has_version(&wanted)),
        pulse_update::sysupdate::HELLO_WAIT,
        Duration::from_millis(500),
    )
}

/// The launchd side of the macOS step.
#[cfg(target_os = "macos")]
mod mac {
    use std::path::Path;
    use std::process::Command;
    use std::time::{Duration, Instant};

    const SERVICE: &str = "system/com.digitalwellbeingpc.pulse.service";
    const DAEMON_PLIST: &str = "/Library/LaunchDaemons/com.digitalwellbeingpc.pulse.service.plist";
    const AGENT_PLIST: &str = "/Library/LaunchAgents/com.digitalwellbeingpc.pulse.helper.plist";

    fn launchctl(args: &[&str]) -> Result<std::process::Output, String> {
        Command::new("/bin/launchctl").args(args).output().map_err(|e| format!("cannot start launchctl: {e}"))
    }

    fn service_loaded() -> bool {
        launchctl(&["print", SERVICE]).map(|o| o.status.success()).unwrap_or(false)
    }

    /// The user who sits in front of the Mac (the owner of `/dev/console`), when it is not root.
    fn console_uid() -> Option<u32> {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata("/dev/console").ok().map(|m| m.uid()).filter(|u| *u != 0)
    }

    /// Stop the service and the helper of the person in front, and end every program that runs from `dir` (but not this step).
    pub fn stop(dir: &Path) -> Result<(), String> {
        // The exit codes are not checked: "not loaded" is a code too. The state after the wait is the proof.
        let _ = launchctl(&["bootout", SERVICE]);
        if let Some(uid) = console_uid() {
            let agent = format!("gui/{uid}/com.digitalwellbeingpc.pulse.helper");
            let _ = launchctl(&["bootout", agent.as_str()]);
        }
        let begin = Instant::now();
        while service_loaded() {
            if begin.elapsed() > Duration::from_secs(30) {
                return Err("the service did not stop in 30 s".to_string());
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        end_programs_in(dir)
    }

    /// End the programs of this install that still run (a helper of another user, a window). Politely first, then forced.
    fn end_programs_in(dir: &Path) -> Result<(), String> {
        let me = std::process::id();
        let mine = |dir: &Path| -> Vec<u32> {
            crate::os::processes().into_iter().filter(|p| p.pid != me && Path::new(&p.exe).starts_with(dir)).map(|p| p.pid).collect()
        };
        for force in [false, true] {
            let pids = mine(dir);
            if pids.is_empty() {
                return Ok(());
            }
            for pid in &pids {
                let _ = crate::os::end_process(*pid, force);
            }
            let begin = Instant::now();
            while !mine(dir).is_empty() && begin.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        let left = mine(dir);
        if left.is_empty() { Ok(()) } else { Err(format!("programs of {} could not be ended: {left:?}", dir.display())) }
    }

    /// Make the program folder root's again, load the service and the helper of the person in front.
    pub fn start(dir: &Path) -> Result<(), String> {
        for tool in [("/usr/sbin/chown", ["-R", "root:wheel"]), ("/bin/chmod", ["-R", "go-w"])] {
            let out = Command::new(tool.0).args(tool.1).arg(dir).output().map_err(|e| format!("cannot start {}: {e}", tool.0))?;
            if !out.status.success() {
                return Err(format!("{} failed: {}", tool.0, String::from_utf8_lossy(&out.stderr).trim()));
            }
        }
        // A job that was just removed can answer "Input/output error" for a moment: try again for 10 s.
        let begin = Instant::now();
        loop {
            let out = launchctl(&["bootstrap", "system", DAEMON_PLIST])?;
            if out.status.success() || service_loaded() {
                break;
            }
            if begin.elapsed() > Duration::from_secs(10) {
                return Err(format!("launchctl bootstrap failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        if let Some(uid) = console_uid() {
            // The helper is not needed for the answer of the service: a failure here is told, and the helper starts at the next sign-in.
            let domain = format!("gui/{uid}");
            match launchctl(&["bootstrap", domain.as_str(), AGENT_PLIST]) {
                Ok(o) if o.status.success() => {}
                Ok(o) => eprintln!("pulse: the helper of user {uid} will start at the next sign-in: {}", String::from_utf8_lossy(&o.stderr).trim()),
                Err(e) => eprintln!("pulse: the helper of user {uid} will start at the next sign-in: {e}"),
            }
        }
        Ok(())
    }
}

/// `sc.exe stop|start PulseService`, then wait (at most 30 s) until the manager shows the state. A service that is already in that state is fine.
#[cfg(windows)]
fn service_control(verb: &str) -> Result<(), String> {
    use std::process::Command;
    let want = if verb == "stop" { "STOPPED" } else { "RUNNING" };
    let sc = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string())).join("System32").join("sc.exe");
    let state = || -> String { Command::new(&sc).args(["query", crate::winsvc::SERVICE_NAME]).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default() };
    if !state().contains(want) {
        // The exit code is not checked: "already stopped" and "already running" are codes too. The state after the wait is the proof.
        Command::new(&sc).args([verb, crate::winsvc::SERVICE_NAME]).output().map_err(|e| format!("cannot start sc.exe: {e}"))?;
        let start = std::time::Instant::now();
        while !state().contains(want) {
            if start.elapsed() > std::time::Duration::from_secs(30) {
                return Err(format!("the service did not reach {want} in 30 s"));
            }
            // A service that was told to start and is stopped again after 3 s will not start: do not wait for the rest of the 30 s.
            if want == "RUNNING" && start.elapsed() > std::time::Duration::from_secs(3) && state().contains("STOPPED") {
                return Err("the service stopped at its start".to_string());
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
    }
    Ok(())
}

/// End every program that runs from `dir` (the helpers of the users, the windows). Only programs of this install match: the path must start with `dir`.
#[cfg(windows)]
fn end_programs_in(dir: &std::path::Path) -> Result<(), String> {
    let ps = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string())).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let script = format!("Get-Process | Where-Object {{ $_.Path -and $_.Path.StartsWith('{}\\', [StringComparison]::OrdinalIgnoreCase) }} | Stop-Process -Force", dir.display().to_string().replace('\'', "''"));
    let out = std::process::Command::new(ps).args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script]).output().map_err(|e| format!("cannot start powershell to end the programs of {}: {e}", dir.display()))?;
    if out.status.success() { Ok(()) } else { Err(format!("ending the programs of {} failed: {}", dir.display(), String::from_utf8_lossy(&out.stderr).trim())) }
}

/// True when the service on the system door answers `hello` and says it has version `version`.
#[cfg(any(windows, target_os = "macos"))]
fn hello_has_version(version: &str) -> bool {
    let Ok(pipe) = pulse_door_client::connect(pulse_door_client::system_address(), pulse_door_client::ServerMustBe::SystemService, std::time::Duration::ZERO) else {
        return false;
    };
    let (Ok(mut reader), Ok(mut writer)) = (pipe.reader(), pipe.writer()) else {
        return false;
    };
    let _ = reader.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    let hello = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "hello", "params": {"door_version": 1, "client": "cli", "client_version": version}});
    if writer.send(&format!("{hello}\n")).is_err() {
        return false;
    }
    let Ok(Some(line)) = reader.read_line() else {
        return false;
    };
    serde_json::from_str::<serde_json::Value>(&line).ok().and_then(|v| v["result"]["service_version"].as_str().map(|s| s == version)).unwrap_or(false)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use pulse_update::sign::{self, Ed25519Verifier};
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::rc::Rc;
    use std::time::Duration;

    fn seed(n: u8) -> [u8; 32] {
        [n; 32]
    }

    struct Rig {
        base: PathBuf,
        program: PathBuf,
        tar: PathBuf,
        log: Rc<RefCell<Vec<&'static str>>>,
    }

    /// A program folder with an old service file and `sq.version` 3.0.0, and a package that holds a new service file and `sq.version` `new_version`.
    fn rig(name: &str, new_version: &str) -> Rig {
        let base = std::env::temp_dir().join(format!("pulse-fullupdate-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&base).ok();
        let program = base.join("MacOS");
        std::fs::create_dir_all(&program).unwrap();
        std::fs::write(program.join("pulse-service"), "old service").unwrap();
        std::fs::write(program.join("sq.version"), "<package><metadata><version>3.0.0</version></metadata></package>").unwrap();
        let src = base.join("pack-src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("pulse-service"), "new service").unwrap();
        std::fs::write(src.join("sq.version"), format!("<package><metadata><version>{new_version}</version></metadata></package>")).unwrap();
        let tar = base.join("pack.tar");
        assert!(std::process::Command::new("tar").arg("-cf").arg(&tar).arg("-C").arg(&src).arg(".").status().unwrap().success());
        Rig { base, program, tar, log: Rc::new(RefCell::new(Vec::new())) }
    }

    fn sig_file(r: &Rig, seed: &[u8; 32], version: &str, name: &str) -> PathBuf {
        let p = r.base.join(name);
        std::fs::write(&p, sign::sign(seed, version, &std::fs::read(&r.tar).unwrap())).unwrap();
        p
    }

    /// The step as the macOS entry calls it, with the right key `seed(1)`. `hello` is what the new service answers.
    fn step(r: &Rig, sig: &Path, version: &str, hello: bool) -> Result<String, String> {
        let (l1, l2) = (r.log.clone(), r.log.clone());
        let v = Ed25519Verifier::from_public_bytes(&sign::public_key(&seed(1))).unwrap();
        apply_with(
            &r.tar,
            sig,
            version,
            r.program.clone(),
            &r.base.join("staging"),
            &v,
            Box::new(move || { l1.borrow_mut().push("stop"); Ok(()) }),
            Box::new(move || { l2.borrow_mut().push("start"); Ok(()) }),
            Box::new(move || hello),
            Duration::from_millis(60),
            Duration::from_millis(5),
        )
    }

    fn read(p: &Path) -> String {
        std::fs::read_to_string(p).unwrap()
    }

    #[test]
    fn a_good_newer_package_replaces_the_files() {
        let r = rig("good", "3.1.0");
        let sig = sig_file(&r, &seed(1), "3.1.0", "good.sig");
        assert_eq!(step(&r, &sig, "3.1.0", true).unwrap(), "updated to 3.1.0");
        assert_eq!(read(&r.program.join("pulse-service")), "new service");
        assert!(read(&r.program.join("sq.version")).contains("3.1.0"));
        assert!(!r.program.join("pulse-service.pulse-old").exists(), "the old file is cleared after hello");
        assert_eq!(*r.log.borrow(), ["stop", "start"]);
    }

    /// A package of another key, an empty signature and a signature of a changed package are refused before the service is stopped.
    #[test]
    fn a_bad_signature_is_refused_and_nothing_changes() {
        let r = rig("badsig", "3.1.0");
        let other = sig_file(&r, &seed(2), "3.1.0", "other.sig");
        let empty = r.base.join("empty.sig");
        std::fs::write(&empty, b"").unwrap();
        for (sig, what) in [(&other, "another key"), (&empty, "no signature")] {
            let e = step(&r, sig, "3.1.0", true).unwrap_err();
            assert!(e.starts_with("update refused") && e.contains("signature"), "{what}: {e}");
        }
        // A lie about the version: signed as 3.1.0, offered as 9.9.9.
        let good = sig_file(&r, &seed(1), "3.1.0", "good.sig");
        assert!(step(&r, &good, "9.9.9", true).unwrap_err().contains("signature"));
        assert_eq!(read(&r.program.join("pulse-service")), "old service");
        assert!(read(&r.program.join("sq.version")).contains("3.0.0"));
        assert!(r.log.borrow().is_empty(), "the service was not stopped");
    }

    #[test]
    fn an_older_or_equal_version_is_refused_even_when_rightly_signed() {
        for v in ["2.9.0", "3.0.0"] {
            let r = rig(&format!("old-{v}"), v);
            let sig = sig_file(&r, &seed(1), v, "low.sig");
            let e = step(&r, &sig, v, true).unwrap_err();
            assert!(e.starts_with("update refused") && e.contains("not newer"), "{v}: {e}");
            assert_eq!(read(&r.program.join("pulse-service")), "old service");
            assert!(r.log.borrow().is_empty(), "the service was not stopped");
        }
    }

    /// The forced bad update: rightly signed and newer, but the new service never answers `hello`. The old files and the old service come back.
    #[test]
    fn a_new_service_that_does_not_answer_puts_the_old_version_back() {
        let r = rig("rollback", "3.1.0");
        let sig = sig_file(&r, &seed(1), "3.1.0", "good.sig");
        let e = step(&r, &sig, "3.1.0", false).unwrap_err();
        assert!(e.contains("old version runs again"), "{e}");
        assert_eq!(read(&r.program.join("pulse-service")), "old service");
        assert!(read(&r.program.join("sq.version")).contains("3.0.0"), "the version file is the old one");
        assert!(!r.program.join("pulse-service.pulse-old").exists());
        assert_eq!(*r.log.borrow(), ["stop", "start", "stop", "start"], "stopped and started for the update, and again for the way back");
    }

    #[test]
    fn only_a_closed_folder_of_root_is_safe() {
        assert_eq!(dir_problem(true, 0, 0o755), None);
        assert_eq!(dir_problem(true, 0, 0o711), None);
        assert!(dir_problem(true, 0, 0o775).is_some(), "group write");
        assert!(dir_problem(true, 0, 0o757).is_some(), "others write");
        assert!(dir_problem(true, 501, 0o755).is_some(), "a user's folder");
        assert!(dir_problem(false, 0, 0o755).is_some(), "a file or a link");
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn another_system_refuses_with_a_clear_text() {
        let r = rig("other-os", "3.1.0");
        let e = run(&r.tar, &r.tar, "3.1.0", None).unwrap_err();
        assert!(e.contains("Windows and macOS only"), "{e}");
    }
}
