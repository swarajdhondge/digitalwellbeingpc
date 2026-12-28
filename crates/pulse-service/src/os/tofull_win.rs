//! The Windows steps of the move from the light version to the full version. The order of the steps and the answer that
//! is remembered are in `crate::tofull` (a test proves them on any system); this file asks the question, shows the one admin prompt,
//! runs the installer, and talks to the door of the PC. Raw calls from `windows-sys`, as the rest of this crate; no library.

use crate::tofull::{InstallFault, installer_hash_ok, Notice, Steps, notice_text, offer_text, run_offer};
use pulse_texts::Language;
use pulse_types::change::ImportLightResult;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError};
use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows_sys::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MessageBoxW, SW_SHOWNORMAL,
};

/// The installer of the full version, beside the program of the light version.
pub const FULL_MSI: &str = "Pulse-full.msi";
/// The SHA-256 of `Pulse-full.msi`, written by the package build (the test script) into the same build that carries the MSI.
/// A build without it (a development build) never offers the full version.
const BUILT_IN_MSI_SHA256: Option<&str> = option_env!("PULSE_FULL_MSI_SHA256");
/// How long the person is given to finish the installer and its admin prompt.
const INSTALL_LIMIT: Duration = Duration::from_secs(30 * 60);
/// How long the service of the PC is given to answer after the install.
const SERVICE_LIMIT: Duration = Duration::from_secs(90);
/// How long the full service is given to remove itself after a failed move.
const REMOVE_LIMIT: Duration = Duration::from_secs(120);
/// How long the move may take (a big history is read and compared in one go).
const MOVE_LIMIT: Duration = Duration::from_secs(15 * 60);
/// How long the offer waits after the service started before it asks: the person is at work in Pulse or at the PC by then, and the
/// start of the PC and of the window are over. (The program that starts the service passes `--startup` for a click as well as for a
/// login, so the service cannot tell the two apart.)
const ASK_DELAY: Duration = Duration::from_secs(120);
/// The longest wait of the program at its end for a move that is running.
const FINISH_LIMIT: Duration = Duration::from_secs(45 * 60);
/// The exit codes of `msiexec` that are a success (3010: done, a restart is needed) and a cancel by the person (1602).
const MSI_OK: [u32; 2] = [0, 3010];
const MSI_CANCELLED: u32 = 1602;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A question or a notice in a box of the system. True when the person pressed Yes.
fn message_box(title: &str, body: &str, question: bool) -> bool {
    let (t, b) = (wide(title), wide(body));
    let kind = if question { MB_YESNO | MB_ICONQUESTION } else { MB_OK | MB_ICONINFORMATION };
    let style = kind | MB_SETFOREGROUND | MB_TOPMOST;
    // SAFETY: two NUL-terminated strings that live until the call returns; no parent window.
    unsafe { MessageBoxW(null_mut(), b.as_ptr(), t.as_ptr(), style) == IDYES }
}

/// What `finish` needs to know about the offer that runs on its own thread.
pub struct Offering {
    stopped: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
}

impl Offering {
    /// The service has ended (its door and its file are closed). Wait for a move that runs: the program must not end under it.
    pub fn finish(self) {
        self.stopped.store(true, Ordering::SeqCst);
        let end = Instant::now() + FINISH_LIMIT;
        while self.busy.load(Ordering::SeqCst) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

/// Start the offer on a thread of its own. `data_dir` is the light data folder. The Store package is the light version for good
/// (the website version is the full one), so it is never asked. The Store build (`--features store`) also carries no installer and
/// never starts one (Store policy 10.2.9 and 10.2.10.1): the Settings page sends the person to the download page instead.
pub fn spawn_offer(stop: crate::StopHandle, data_dir: PathBuf) -> Option<Offering> {
    if !crate::tofull::offer_runs_installer() || pulse_sys_windows::win::package::is_packaged() {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    let stopped = Arc::new(AtomicBool::new(false));
    let busy = Arc::new(AtomicBool::new(false));
    let (s2, b2) = (stopped.clone(), busy.clone());
    let spawned = std::thread::Builder::new().name("full-offer".into()).spawn(move || {
        std::thread::sleep(ASK_DELAY);
        if s2.load(Ordering::SeqCst) {
            return;
        }
        let lang = pulse_texts::resolve(&pulse_texts::system_language());
        let mut steps = WindowsSteps { exe, data_dir: data_dir.clone(), lang, stop: Some(stop), token: String::new(), stopped: s2 };
        let set_busy = |on: bool| b2.store(on, Ordering::SeqCst);
        let _ = run_offer(&data_dir, &mut steps, &set_busy);
    });
    match spawned {
        Ok(_) => Some(Offering { stopped, busy }),
        Err(e) => {
            eprintln!("Pulse could not start the offer of the full version: {e}");
            None
        }
    }
}

struct WindowsSteps {
    exe: PathBuf,
    data_dir: PathBuf,
    lang: &'static Language,
    stop: Option<crate::StopHandle>,
    /// The one-time token of this move: handed to the elevated install, presented to the service. Never logged.
    token: String,
    /// Set by the program when its service has ended.
    stopped: Arc<AtomicBool>,
}

impl WindowsSteps {
    fn wait_for_stop(&self, limit: Duration) -> bool {
        let end = Instant::now() + limit;
        while !self.stopped.load(Ordering::SeqCst) {
            if Instant::now() >= end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        true
    }
}

impl Steps for WindowsSteps {
    fn full_installer(&self) -> Option<PathBuf> {
        if !crate::tofull::offer_runs_installer() {
            return None;
        }
        BUILT_IN_MSI_SHA256?;
        let msi = self.exe.parent()?.join(FULL_MSI);
        msi.is_file().then_some(msi)
    }

    fn installer_genuine(&mut self, msi: &Path) -> bool {
        match pulse_store::import::sha256_file(msi) {
            Ok(actual) => installer_hash_ok(BUILT_IN_MSI_SHA256, &actual),
            Err(e) => {
                self.log(&format!("the installer of the full version cannot be read: {e}"));
                false
            }
        }
    }

    fn ask(&mut self) -> bool {
        let (title, body) = offer_text(self.lang);
        message_box(&title, &body, true)
    }

    fn install_full(&mut self, msi: &Path) -> Result<(), InstallFault> {
        let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
        let msiexec = Path::new(&system).join("System32").join("msiexec.exe");
        let verb = wide("runas");
        let file = wide(&msiexec.display().to_string());
        // The installer shows its first page (what the admin rights are for, `installer/windows/license.rtf`) and does the rest.
        // The token goes to the install as a hidden property; the install keeps it where only SYSTEM and administrators can read it.
        self.token = match crate::os::random_hex(32) {
            Ok(t) => t,
            Err(e) => return Err(InstallFault::Failed(format!("no random token: {e}"))),
        };
        let params = wide(&format!("/i \"{}\" PULSE_MOVE_TOKEN={}", msi.display(), self.token));
        // SAFETY: a zeroed SHELLEXECUTEINFOW is the documented start; the fields that matter are set below.
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = params.as_ptr();
        info.lpDirectory = null();
        info.nShow = SW_SHOWNORMAL;
        // SAFETY: `info` is filled in; the strings it points to live until the call returns.
        let ok = unsafe { ShellExecuteExW(&mut info) };
        if ok == 0 {
            // SAFETY: reads the error code of this thread.
            let code = unsafe { GetLastError() };
            return if code == ERROR_CANCELLED { Err(InstallFault::Declined) } else { Err(InstallFault::Failed(format!("the installer did not start (Windows error {code})"))) };
        }
        let process = info.hProcess;
        if process.is_null() {
            return Err(InstallFault::Failed("the installer started but no process was returned".to_string()));
        }
        let end = Instant::now() + INSTALL_LIMIT;
        let mut exit = 0u32;
        let result = loop {
            // SAFETY: `process` is the handle that ShellExecuteExW gave and that is closed below.
            let w = unsafe { WaitForSingleObject(process, 500) };
            if w == 0 {
                // SAFETY: the process ended; `exit` is a valid out pointer.
                if unsafe { GetExitCodeProcess(process, &mut exit) } == 0 {
                    break Err(InstallFault::Failed("the exit code of the installer could not be read".to_string()));
                }
                break if MSI_OK.contains(&exit) {
                    Ok(())
                } else if exit == MSI_CANCELLED {
                    Err(InstallFault::Declined)
                } else {
                    Err(InstallFault::Failed(format!("the installer ended with the code {exit}")))
                };
            }
            if w != 0x102 {
                break Err(InstallFault::Failed(format!("waiting for the installer failed (code {w})")));
            }
            if Instant::now() >= end {
                break Err(InstallFault::Failed("the installer did not end in time".to_string()));
            }
        };
        // SAFETY: the handle is closed once.
        unsafe { CloseHandle(process) };
        result
    }

    fn full_service_answers(&mut self) -> bool {
        let end = Instant::now() + SERVICE_LIMIT;
        while Instant::now() < end {
            if pulse_door_client::system_door_answers() {
                return true;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        false
    }

    fn stop_light(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.stop();
        }
        // The program ends its service and tells us when its door and its file are closed (no row is open any more).
        if !self.wait_for_stop(Duration::from_secs(60)) {
            self.log("the light service did not report its end in 60 s; the move goes on");
        }
    }

    fn import_light(&mut self) -> Result<ImportLightResult, String> {
        let pipe = pulse_door_client::connect(pulse_door_client::system_address(), pulse_door_client::ServerMustBe::SystemService, Duration::from_secs(5))
            .map_err(|e| format!("the door of the PC cannot be opened: {e}"))?;
        let (mut reader, mut writer) = (pipe.reader().map_err(|e| e.to_string())?, pipe.writer().map_err(|e| e.to_string())?);
        reader.set_read_timeout(Some(MOVE_LIMIT)).map_err(|e| e.to_string())?;
        let version = pulse_update::version::app_version();
        let hello = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "hello", "params": {"door_version": 1, "client": "cli", "client_version": version}});
        writer.send(&format!("{hello}\n")).map_err(|e| e.to_string())?;
        read_answer(&mut reader, 1)?;
        let call = serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "import.light", "params": {"move_token": self.token}});
        writer.send(&format!("{call}\n")).map_err(|e| e.to_string())?;
        let result = read_answer(&mut reader, 2)?;
        serde_json::from_value(result).map_err(|e| format!("the answer of import.light is not understood: {e}"))
    }

    fn start_light_again(&mut self) {
        // The port of the door and the data folder must be free first: the program closes them when its service ends.
        if !self.wait_for_stop(Duration::from_secs(60)) {
            self.log("the light service was not reported ended; it is started again anyway");
        }
        use std::os::windows::process::CommandExt;
        let mut cmd = std::process::Command::new(&self.exe);
        cmd.arg(crate::startup::STARTUP_ARG).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        // DETACHED_PROCESS | CREATE_NO_WINDOW
        cmd.creation_flags(0x0000_0008 | 0x0800_0000);
        if let Err(e) = cmd.spawn() {
            self.log(&format!("the light service could not be started again: {e}"));
        }
    }

    fn full_removed(&mut self) -> bool {
        let end = Instant::now() + REMOVE_LIMIT;
        while Instant::now() < end {
            if !pulse_door_client::system_door_answers() {
                return true;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        false
    }

    fn tell(&mut self, notice: Notice) {
        message_box("Pulse", &notice_text(self.lang, notice), false);
    }

    fn log(&mut self, line: &str) {
        // The light service has its own log; this one is a plain file beside it for the steps of the move.
        use std::io::Write;
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let path = self.data_dir.join("full-move.log");
        match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            Ok(mut f) => {
                let _ = writeln!(f, "{stamp} {line}");
            }
            Err(e) => eprintln!("{}: {e}; {line}", path.display()),
        }
    }
}

/// Read lines until the answer to request `id`; its `result`, or the error as text.
fn read_answer(reader: &mut pulse_door_client::PipeReader, id: u64) -> Result<serde_json::Value, String> {
    loop {
        let line = reader.read_line().map_err(|e| format!("the door of the PC did not answer: {e}"))?.ok_or_else(|| "the door of the PC closed".to_string())?;
        let v: serde_json::Value = serde_json::from_str(&line).map_err(|e| format!("a line of the door is not JSON: {e}"))?;
        if v["id"].as_u64() != Some(id) {
            continue;
        }
        if let Some(err) = v.get("error") {
            return Err(format!("the door answered with an error: {}", err["message"].as_str().unwrap_or("no message")));
        }
        return Ok(v["result"].clone());
    }
}
