//! The Tauri part of the shell: the windows, the commands that a page may call, and the start and close rules.
//! Everything that needs no web view is in the library (`pulse_shell`), so a test can run it without a window.

use pulse_shell::config;
use pulse_shell::dashboard;
use pulse_shell::dashboard_link;
use pulse_shell::open;
use pulse_shell::pick::{Action, Picker};
use pulse_shell::forwarder::{CallFailure, DoorState, Forwarder, Page, Sink};
use pulse_shell::single::{self, Claim};
use pulse_shell::window_state::{self, Screen, WindowState};
use pulse_shell::{AT_CLOSE, AtClose, is_click_target};
use serde_json::{Value, json};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri_plugin_dialog::DialogExt;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, RunEvent, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

#[cfg(feature = "selftest")]
mod selftest;

/// How long the shell waits for `settings.get` before it shows the window with the default place.
const RESTORE_WAIT: Duration = Duration::from_millis(1500);
/// How long a backup, a restore or an export may take (the service writes or checks the files on its own thread).
const DATA_ACTION_WAIT: Duration = Duration::from_secs(300);
/// How long the shell waits for `settings.set` when it saves the window at close.
const SAVE_WAIT: Duration = Duration::from_secs(2);

/// The scheme that serves the active dashboard to the frame of the locked box (`ui/box.html`).
const BOX_SCHEME: &str = "pulsebox";
/// A box page that has not said "I live" for this long is frozen (a script that never ends): the shell hides it and shows the main screen.
const BOX_BEAT_LIMIT: Duration = Duration::from_secs(15);
/// How often the watch looks.
const BOX_WATCH_EVERY: Duration = Duration::from_secs(2);

/// What the commands and the window events share.
pub struct Shared {
    forwarder: Arc<Forwarder>,
    /// A click target that no page has taken yet (from `--open`, or from a second start before the page was ready).
    open_target: Mutex<Option<String>>,
    /// The last place and size of the main window while it was neither maximized nor minimized.
    normal: Mutex<Option<WindowState>>,
    /// How many physical pixels one css pixel of the page is, as the page itself measured it (`devicePixelRatio`). It is not the scale of the
    /// screen: WebView2 also applies the "make text bigger" setting of Windows (150% screen and 114% text is 1.71), and the least and the first
    /// size are asked in css pixels, so the page tells it (action `css_scale`). None until the page has said it.
    css_scale: Mutex<Option<f64>>,
    /// The zoom that the shell set on the web view now (`PAGE_ZOOM`, corrected by what the page measured, see `window_control`).
    zoom: Mutex<f64>,
    /// When the box page last said that it lives.
    box_beat: Mutex<Option<Instant>>,
    /// The one dashboard that was downloaded from a link and waits for the person's yes. The page never holds the file.
    pending_link: Arc<Mutex<Option<dashboard_link::Fetched>>>,
    /// The box was hidden because it was frozen: a start shows the main screen until the person shows a dashboard again.
    box_failed: AtomicBool,
    /// The watch of the box runs.
    box_watch: AtomicBool,
    #[cfg(feature = "selftest")]
    selftest: Option<selftest::SelfTest>,
}

/// The sink of the forwarder: the events and the state go to the windows of the page.
struct TauriSink {
    app: OnceLock<AppHandle>,
}

impl Sink for TauriSink {
    fn event(&self, page: Page, method: &str, params: &Value) {
        if let Some(app) = self.app.get() {
            if let Err(e) = app.emit_to(page.label(), "door-event", json!({ "method": method, "params": params })) {
                eprintln!("an event could not be sent to the {} page: {e}", page.label());
            }
        }
    }

    fn state(&self, page: Page, state: DoorState) {
        if let Some(app) = self.app.get() {
            if let Err(e) = app.emit_to(page.label(), "door-state", json!({ "state": state.word() })) {
                eprintln!("the state could not be sent to the {} page: {e}", page.label());
            }
        }
    }
}

// ---- the commands of the pages -----------------------------------------------------------------------------------------

/// The forwarder. The page is known from the window label (Rust), never from the call.
#[tauri::command]
async fn door(window: WebviewWindow, shared: State<'_, Shared>, method: String, params: Option<Value>) -> Result<Value, CallFailure> {
    let Some(page) = Page::from_label(window.label()) else { return Err(CallFailure::unknown_window()) };
    let forwarder = shared.forwarder.clone();
    // The call waits for the door: not on the thread of the windows.
    tauri::async_runtime::spawn_blocking(move || forwarder.call(page, &method, params))
        .await
        .map_err(|_| CallFailure::io("the call was stopped"))?
}

/// The state of the door for this page, and whether the shell has tried the door already.
#[tauri::command]
fn door_state(window: WebviewWindow, shared: State<'_, Shared>) -> Result<Value, CallFailure> {
    let Some(page) = Page::from_label(window.label()) else { return Err(CallFailure::unknown_window()) };
    let (state, tried) = shared.forwarder.state(page);
    Ok(json!({ "state": state.word(), "tried": tried }))
}

/// The buttons of the window bar that the page draws (minimise, maximise or restore, close). Only the main window may ask. The window has no
/// system title bar on Windows (on the Mac and Linux the system's own bar is on and the page draws no buttons); closing goes the same way as the system's own close (the setting "close to tray").
/// `is_maximized` answers true or false: the page draws "restore" from it. The page cannot tell by the size alone: on GNOME (Wayland) the
/// screen it sees is the whole monitor, while a maximised window leaves out the top bar and the dock (measured 2026-12-27: window 1854 x 1168 of 1920 x 1200).
#[tauri::command]
fn window_control(window: WebviewWindow, shared: State<'_, Shared>, action: String, scale: Option<f64>) -> Result<Option<bool>, CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Main) {
        return Err(CallFailure::unknown_window());
    }
    if action == "css_scale" {
        let scale = scale.filter(|s| (0.5..=8.0).contains(s)).ok_or_else(|| CallFailure::new("bad_params", "The css scale must be between 0.5 and 8."))?;
        shared.css_scale.lock().expect("css scale lock").replace(scale);
        // WebView2 makes a css pixel bigger by more than the scale of the screen on a PC with "make text bigger" set in Windows (150% screen and 114%
        // text: 1.71 instead of 1.5, measured on a test machine; a plain Edge window shows the same 1.71, and `--force-device-scale-factor=1.5` brings it
        // to 1.5). 2.x (WPF) does not do that, so the size of the page would differ by PC. The zoom is corrected until a css pixel is exactly
        // the screen's scale times `PAGE_ZOOM`; the page reports the new ratio at its next resize and the loop ends. Text size set in Windows is
        // therefore not applied to Pulse (the same as 2.x); the 3.1 zoom takes its place.
        {
            let mut zoom = shared.zoom.lock().expect("zoom lock");
            let wanted = *zoom * (window.scale_factor().unwrap_or(1.0) * PAGE_ZOOM) / scale;
            if (wanted - *zoom).abs() > *zoom * 0.01 && (0.25..=5.0).contains(&wanted) {
                match window.set_zoom(wanted) {
                    Ok(()) => *zoom = wanted,
                    Err(e) => eprintln!("the page zoom was not corrected: {e}"),
                }
            }
        }
        set_least(&window, scale);
        return Ok(None);
    }
    let done = match action.as_str() {
        "is_maximized" => return Ok(Some(window.is_maximized().unwrap_or(false))),
        // The system's own title bar follows the theme of the page (Linux only: GTK "prefer dark"; `auto` follows the desktop). The Mac and
        // Windows keep what they do now.
        "theme_dark" | "theme_light" | "theme_auto" => {
            #[cfg(target_os = "linux")]
            {
                let theme = match action.as_str() {
                    "theme_dark" => Some(tauri::Theme::Dark),
                    "theme_light" => Some(tauri::Theme::Light),
                    _ => None,
                };
                return window.set_theme(theme).map(|()| None).map_err(|e| CallFailure::io(&format!("the window theme was not set: {e}")));
            }
            #[cfg(not(target_os = "linux"))]
            return Ok(None);
        }
        "minimize" => window.minimize(),
        "toggle_maximize" => if window.is_maximized().unwrap_or(false) { window.unmaximize() } else { window.maximize() },
        "close" => window.close(),
        _ => return Err(CallFailure::new("bad_params", "That is not one of the three window actions.")),
    };
    done.map(|()| None).map_err(|e| CallFailure::io(&format!("the window could not do that: {e}")))
}

/// "Start Pulse" and "Restart Pulse" (ticket N13): the service when nothing answers, the helper when only it is missing.
#[tauri::command]
fn start_pulse(window: WebviewWindow, shared: State<'_, Shared>) -> Result<(), CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Main) {
        return Err(CallFailure::unknown_window());
    }
    let running = shared.forwarder.state(Page::Main).0 == DoorState::Running;
    pulse_shell::launch::start(pulse_shell::launch::part_for(running)).map_err(|e| CallFailure::io(&e))
}

/// The click target that the shell was started with or handed by a second start. The main screen takes it once.
#[tauri::command]
fn take_open_target(window: WebviewWindow, shared: State<'_, Shared>) -> Result<Option<String>, CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Main) {
        return Err(CallFailure::unknown_window());
    }
    Ok(shared.open_target.lock().expect("open target lock").take())
}

/// The texts of the main screen: the texts of the language of the setting (an empty tag follows the system), English for a key
/// that the language lacks. The page never reads a text file: the files of `texts/` are inside the program (`pulse-texts`).
#[tauri::command]
fn texts(window: WebviewWindow, tag: String) -> Result<Value, CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Main) {
        return Err(CallFailure::unknown_window());
    }
    let tag = if tag.trim().is_empty() { pulse_texts::system_language() } else { tag };
    let language = pulse_texts::resolve(&tag);
    let english = pulse_texts::language("en").ok_or_else(|| CallFailure::io("the English texts are missing"))?;
    let mut map = serde_json::Map::new();
    for key in english.keys() {
        let text = language.lookup(key).or_else(|| english.lookup(key)).unwrap_or(key);
        map.insert(key.to_string(), Value::String(text.to_string()));
    }
    Ok(json!({ "tag": language.tag(), "texts": map }))
}

/// One text for a page that has no `texts` command (the box): the language of the setting, English when it lacks the key.
fn text_for(forwarder: &Forwarder, page: Page, key: &str) -> String {
    let tag = forwarder
        .call_with_timeout(page, "settings.get", None, RESTORE_WAIT)
        .ok()
        .and_then(|v| v.get("language").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default();
    let tag = if tag.trim().is_empty() { pulse_texts::system_language() } else { tag };
    let language = pulse_texts::resolve(&tag);
    let english = pulse_texts::language("en");
    language.lookup(key).or_else(|| english.and_then(|e| e.lookup(key))).unwrap_or(key).to_string()
}

/// Show the data folder or the log folder. The page sends a word (`data` or `logs`), never a path.
#[tauri::command]
fn open_folder(window: WebviewWindow, which: String) -> Result<(), CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Main) {
        return Err(CallFailure::unknown_window());
    }
    let path = open::folder_path(&which).ok_or_else(|| CallFailure::new("bad_params", "That folder is not one of the two that the page may open."))?;
    open::open_path(&path).map_err(|e| CallFailure::io(&format!("The folder could not be opened: {e}")))
}

/// Open one of the web addresses in the browser of the system. The page sends a word, never an address.
#[tauri::command]
fn open_link(window: WebviewWindow, which: String) -> Result<(), CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Main) {
        return Err(CallFailure::unknown_window());
    }
    let url = open::link_url(&which).ok_or_else(|| CallFailure::new("bad_params", "That address is not one that the page may open."))?;
    open::open_url(url).map_err(|e| CallFailure::io(&format!("The address could not be opened: {e}")))
}

/// The size of the data file in bytes ("Database size"). The page only formats it.
#[tauri::command]
fn data_size(window: WebviewWindow) -> Result<u64, CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Main) {
        return Err(CallFailure::unknown_window());
    }
    open::data_file_size().map_err(|e| CallFailure::io(&format!("The size of the data file could not be read: {e}")))
}

/// What the first screen says about the install.
#[tauri::command]
fn install_info(window: WebviewWindow) -> Result<open::InstallInfo, CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Main) {
        return Err(CallFailure::unknown_window());
    }
    Ok(open::install_info())
}

/// Back up, restore or export. The page sends a word (`backup_create`, `backup_restore` or `export`) and the title of
/// the dialog; the shell opens its own folder or file dialog and makes the door call with the path that the dialog returned.
/// The page never names a path. The answer is `{ "cancelled": true }` when the person closed the dialog, else
/// `{ "cancelled": false, "result": <the door answer> }`.
#[tauri::command]
async fn data_action(window: WebviewWindow, shared: State<'_, Shared>, app: AppHandle, action: String, title: String) -> Result<Value, CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Main) {
        return Err(CallFailure::unknown_window());
    }
    let action = Action::from_word(&action).ok_or_else(|| CallFailure::new("bad_params", "That is not one of the data actions."))?;
    let forwarder = shared.forwarder.clone();
    // The dialog and the call wait: not on the thread of the windows.
    tauri::async_runtime::spawn_blocking(move || {
        let dialog = app.dialog().file().set_title(title).set_parent(&window);
        let picked = match action.picker() {
            Picker::Folder => dialog.blocking_pick_folder(),
            Picker::BackupFile => dialog.add_filter("Pulse backup", &["zip"]).blocking_pick_file(),
        };
        let Some(picked) = picked else { return Ok(json!({ "cancelled": true })) };
        let path = picked.into_path().map_err(|e| CallFailure::io(&format!("The place that you chose is not a path on this PC: {e}")))?;
        let result = forwarder.call_with_timeout(Page::Main, action.method(), Some(action.params(&path)), DATA_ACTION_WAIT)?;
        Ok(json!({ "cancelled": false, "result": result }))
    })
    .await
    .map_err(|_| CallFailure::io("the call was stopped"))?
}

// ---- own dashboards ------------------------------------------------------------------------------------------

/// The ready prompt of "Make my own dashboard": built from `door.describe` and the examples of the spec. It holds no data of the person.
#[tauri::command]
async fn dashboard_prompt(window: WebviewWindow, shared: State<'_, Shared>) -> Result<String, CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Main) {
        return Err(CallFailure::unknown_window());
    }
    let forwarder = shared.forwarder.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let describe = forwarder.call(Page::Main, "door.describe", None)?;
        Ok(dashboard::prompt(&describe, dashboard::SPEC))
    })
    .await
    .map_err(|_| CallFailure::io("the call was stopped"))?
}

/// Add a dashboard file: the shell opens its own file dialog and makes `dashboards.add` with the path that the dialog returned (the
/// page never names a path). The answer is `{ "cancelled": true }` or `{ "cancelled": false, "result": <the dashboard> }`.
#[tauri::command]
async fn dashboard_add(window: WebviewWindow, shared: State<'_, Shared>, app: AppHandle, title: String) -> Result<Value, CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Main) {
        return Err(CallFailure::unknown_window());
    }
    let forwarder = shared.forwarder.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let picked = app.dialog().file().set_title(title).set_parent(&window).add_filter("Dashboard", &["html", "htm"]).blocking_pick_file();
        let Some(picked) = picked else { return Ok(json!({ "cancelled": true })) };
        let path = picked.into_path().map_err(|e| CallFailure::io(&format!("The place that you chose is not a path on this PC: {e}")))?;
        // The shell reads the file as the person and sends the text: a service that runs as SYSTEM or root never opens a path.
        let html = {
            use std::io::Read;
            let mut bytes = Vec::new();
            std::fs::File::open(&path)
                .and_then(|f| f.take(pulse_types::dashboards::MAX_DASHBOARD_BYTES as u64 + 1).read_to_end(&mut bytes))
                .map_err(|e| CallFailure::io(&format!("The file could not be read: {e}")))?;
            String::from_utf8(bytes).map_err(|_| CallFailure::io("The file is not text."))?
        };
        let result = forwarder.call(Page::Main, "dashboards.add", Some(json!({ "path": path.to_string_lossy(), "html": html })))?;
        Ok(json!({ "cancelled": false, "result": result }))
    })
    .await
    .map_err(|_| CallFailure::io("the call was stopped"))?
}

/// "Link a dashboard", step 1: download the file once and keep it in the shell. The answer holds only where it comes
/// from and how big it is: `{ ok: true, host, bytes, name }` or `{ ok: false, reason }`. The page then asks the person. A second
/// call replaces the one that waits. Nothing is kept by the service until `dashboard_link_add`.
#[tauri::command]
async fn dashboard_link_fetch(window: WebviewWindow, shared: State<'_, Shared>, url: String) -> Result<Value, CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Main) {
        return Err(CallFailure::unknown_window());
    }
    let pending = shared.pending_link.clone();
    tauri::async_runtime::spawn_blocking(move || {
        *pending.lock().expect("pending link lock") = None;
        match dashboard_link::fetch(&dashboard_link::client(), &url) {
            Ok(f) => {
                let answer = json!({ "ok": true, "host": f.host, "bytes": f.bytes, "name": f.name });
                *pending.lock().expect("pending link lock") = Some(f);
                Ok(answer)
            }
            Err(e) => {
                eprintln!("a dashboard link did not give a dashboard: {}", e.name());
                Ok(json!({ "ok": false, "reason": e.name() }))
            }
        }
    })
    .await
    .map_err(|_| CallFailure::io("the call was stopped"))?
}

/// "Link a dashboard", step 2: the person said yes. The shell hands the file that it holds to the service (`dashboards.add_link`).
/// The file is never downloaded again.
#[tauri::command]
async fn dashboard_link_add(window: WebviewWindow, shared: State<'_, Shared>, name: Option<String>) -> Result<Value, CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Main) {
        return Err(CallFailure::unknown_window());
    }
    let (pending, forwarder) = (shared.pending_link.clone(), shared.forwarder.clone());
    tauri::async_runtime::spawn_blocking(move || {
        let f = pending.lock().expect("pending link lock").take().ok_or_else(|| CallFailure::new("bad_params", "No dashboard waits for a yes."))?;
        let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or(f.name);
        forwarder.call(Page::Main, "dashboards.add_link", Some(json!({ "name": name, "html": f.html, "from": f.host })))
    })
    .await
    .map_err(|_| CallFailure::io("the call was stopped"))?
}

/// "Link a dashboard": the person said no. The downloaded file is dropped.
#[tauri::command]
fn dashboard_link_cancel(window: WebviewWindow, shared: State<'_, Shared>) -> Result<(), CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Main) {
        return Err(CallFailure::unknown_window());
    }
    *shared.pending_link.lock().expect("pending link lock") = None;
    Ok(())
}

/// The sign-in of the paid sync: open the page of the running sign-in in the browser. The shell asks the service for it
/// and opens it only if it is an address on the account host of this build (spec/sync-server.md 3.2); the page names no address.
#[tauri::command]
async fn account_open_page(window: WebviewWindow, shared: State<'_, Shared>) -> Result<(), CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Main) {
        return Err(CallFailure::unknown_window());
    }
    let forwarder = shared.forwarder.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let status = forwarder.call(Page::Main, "account.status", None)?;
        let page = status["sign_in"]["page"].as_str().ok_or_else(|| CallFailure::new("bad_params", "No sign-in runs."))?;
        if !pulse_http::account_page_ok(page) {
            eprintln!("the sign-in page is not an address of the account host of this build; it is not opened");
            return Err(CallFailure::new("not_allowed", "That address is not the account page of this build."));
        }
        open::open_url(page).map_err(|e| CallFailure::io(&format!("The address could not be opened: {e}")))
    })
    .await
    .map_err(|_| CallFailure::io("the call was stopped"))?
}

/// The person chose a dashboard (or our main screen) with `dashboards.activate`: show it now. With a dashboard the box opens and the
/// main window hides; without one the box hides. A person who chooses again clears the "frozen" mark. A window is made on a thread
/// of its own, never inside the handler of a command.
#[tauri::command]
async fn dashboard_apply(window: WebviewWindow, app: AppHandle) -> Result<bool, CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Main) {
        return Err(CallFailure::unknown_window());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let shared = app.state::<Shared>();
        shared.box_failed.store(false, Ordering::SeqCst);
        if active_dashboard(&shared) {
            open_box(&app).map_err(|e| CallFailure::io(&format!("The dashboard window could not be opened: {e}")))?;
            let _ = window.hide();
            Ok(true)
        } else {
            hide_box(&app);
            Ok(false)
        }
    })
    .await
    .map_err(|_| CallFailure::io("the call was stopped"))?
}

/// The box says that its page lives (every two seconds).
#[tauri::command]
fn box_beat(window: WebviewWindow, shared: State<'_, Shared>) -> Result<(), CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Box) {
        return Err(CallFailure::unknown_window());
    }
    *shared.box_beat.lock().expect("box beat lock") = Some(Instant::now());
    Ok(())
}

/// The one button of the box page: bring our main screen back. A dashboard cannot press it or hide it (it is outside the frame).
#[tauri::command]
fn box_open_main(window: WebviewWindow, app: AppHandle) -> Result<(), CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Box) {
        return Err(CallFailure::unknown_window());
    }
    hide_box(&app);
    show_main(&app, None);
    Ok(())
}

/// What the box page needs to draw its frame: the address of the dashboard and the text of the one button.
#[tauri::command]
async fn box_info(window: WebviewWindow, shared: State<'_, Shared>) -> Result<Value, CallFailure> {
    if Page::from_label(window.label()) != Some(Page::Box) {
        return Err(CallFailure::unknown_window());
    }
    let forwarder = shared.forwarder.clone();
    tauri::async_runtime::spawn_blocking(move || Ok::<Value, CallFailure>(json!({ "back": text_for(&forwarder, Page::Box, "Dash_BackToPulse") })))
        .await
        .map_err(|_| CallFailure::io("the call was stopped"))?
}

/// Does the person have an active dashboard? Any fault says no: our main screen shows.
fn active_dashboard(shared: &Shared) -> bool {
    match shared.forwarder.call_with_timeout(Page::Main, "dashboards.list", None, RESTORE_WAIT) {
        Ok(v) => v.get("active_id").is_some_and(Value::is_string),
        Err(_) => false,
    }
}

/// The page of the active dashboard for the frame of the box, as the scheme `pulsebox` serves it. The box has the list of the
/// forwarder for a dashboard (read calls only), so the file comes through `dashboards.list` and `dashboards.get`.
fn box_page_body(forwarder: &Forwarder) -> String {
    let fail = |why: &str| format!("<p>{why}</p>");
    let list = match forwarder.call(Page::Box, "dashboards.list", None) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("the dashboard could not be listed: {}", e.name);
            return dashboard::wrap(&fail("-"));
        }
    };
    let Some(id) = list.get("active_id").and_then(Value::as_str) else { return dashboard::wrap(&fail("-")) };
    match forwarder.call(Page::Box, "dashboards.get", Some(json!({ "id": id }))) {
        Ok(v) => dashboard::wrap(v.get("html").and_then(Value::as_str).unwrap_or("")),
        Err(e) => {
            eprintln!("the dashboard could not be read: {}", e.name);
            dashboard::wrap(&fail("-"))
        }
    }
}

/// Open the box window (or load it again, so it shows the dashboard that is active now) and watch that its page lives.
fn open_box(app: &AppHandle) -> tauri::Result<()> {
    let shared = app.state::<Shared>();
    *shared.box_beat.lock().expect("box beat lock") = Some(Instant::now());
    if let Some(window) = app.get_webview_window(Page::Box.label()) {
        let _ = window.eval("window.location.reload()");
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    } else {
        #[allow(unused_mut)]
        let mut builder = WebviewWindowBuilder::new(app, Page::Box.label(), WebviewUrl::App("box.html".into()));
        #[cfg(target_os = "linux")]
        if let Some(dir) = web_data_dir() {
            builder = builder.data_directory(dir);
        }
        // WebRTC off for the box: `connect-src 'none'` does not stop a peer connection with a STUN address.
        // WebView2 browser arguments; a window with other arguments needs its own data folder. The two default features that wry
        // would pass stay disabled. macOS has no public switch: only `dashboard::NO_WEBRTC_SCRIPT` holds there. Linux: WebKit settings below.
        #[cfg(windows)]
        {
            builder = builder.additional_browser_args(dashboard::BOX_BROWSER_ARGS);
            if let Some(dir) = web_data_dir() {
                builder = builder.data_directory(dir.with_file_name("webview-box"));
            }
        }
        let window = builder
            .title("Pulse")
            .inner_size(f64::from(window_state::DEFAULT.width), f64::from(window_state::DEFAULT.height))
            .center()
            .initialization_script(dashboard::NO_WEBRTC_SCRIPT)
            .on_navigation(box_address_ok)
            .build()?;
        // Linux: WebKitGTK has a switch for WebRTC and for the media stream. macOS has no public switch (WKWebView), so there only the
        // script `dashboard::NO_WEBRTC_SCRIPT` and the hostile test rows hold it.
        #[cfg(target_os = "linux")]
        if let Err(e) = window.with_webview(|view| {
            use webkit2gtk::{SettingsExt, WebViewExt};
            if let Some(settings) = view.inner().settings() {
                settings.set_enable_webrtc(false);
                settings.set_enable_media_stream(false);
            }
        }) {
            eprintln!("could not turn WebRTC off in the box web view: {e}");
        }
        let w = window.clone();
        window.on_window_event(move |event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                // As the main window: the shell stays, the window hides.
                if AT_CLOSE == AtClose::StaysHidden {
                    api.prevent_close();
                    let _ = w.hide();
                }
            }
        });
        shared.forwarder.attach(Page::Box);
    }
    if !shared.box_watch.swap(true, Ordering::SeqCst) {
        let handle = app.clone();
        std::thread::spawn(move || watch_box(&handle));
    }
    Ok(())
}

fn hide_box(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(Page::Box.label()) {
        let _ = window.hide();
    }
}

/// A box page that stops saying "I live" is frozen. A script of a dashboard can do that. The watch hides the box and shows our main
/// screen, so the person is never left with a dead window. It runs as long as the shell runs.
fn watch_box(app: &AppHandle) {
    loop {
        std::thread::sleep(BOX_WATCH_EVERY);
        let Some(window) = app.get_webview_window(Page::Box.label()) else { continue };
        if !window.is_visible().unwrap_or(false) {
            continue;
        }
        let shared = app.state::<Shared>();
        let late = shared.box_beat.lock().expect("box beat lock").is_none_or(|t| t.elapsed() > BOX_BEAT_LIMIT);
        if late {
            eprintln!("the dashboard window did not answer for {} s: it is hidden and the main screen is shown", BOX_BEAT_LIMIT.as_secs());
            shared.box_failed.store(true, Ordering::SeqCst);
            let _ = window.hide();
            show_main(app, None);
        }
    }
}

/// The first window of a start, and the window of "show": the active dashboard, or our main screen.
fn show_front(app: &AppHandle) {
    let shared = app.state::<Shared>();
    if !shared.box_failed.load(Ordering::SeqCst) && active_dashboard(&shared) && open_box(app).is_ok() {
        if let Some(main) = app.get_webview_window(Page::Main.label()) {
            let _ = main.hide();
        }
        return;
    }
    show_main(app, None);
}

// ---- the main window ----------------------------------------------------------------------------------------------------

/// Only the addresses of the program itself may be loaded (the page comes from files inside the program).
fn app_address_only(url: &tauri::Url) -> bool {
    matches!(url.scheme(), "tauri" | "ipc" | "asset") || url.host_str() == Some("tauri.localhost") || url.host_str() == Some("ipc.localhost")
}

fn screens(window: &WebviewWindow) -> Vec<Screen> {
    window
        .available_monitors()
        .unwrap_or_default()
        .iter()
        .map(|m| Screen { left: m.position().x, top: m.position().y, width: m.size().width, height: m.size().height })
        .collect()
}

/// Remember the place and size while the window is a normal one (not maximized, not minimized).
fn remember(window: &WebviewWindow, shared: &Shared) {
    if window.is_maximized().unwrap_or(false) || window.is_minimized().unwrap_or(false) {
        return;
    }
    if let (Ok(p), Ok(s)) = (window.outer_position(), window.outer_size()) {
        *shared.normal.lock().expect("normal lock") = Some(WindowState { left: p.x, top: p.y, width: s.width, height: s.height, maximized: false });
    }
}

/// Save the window state through `settings.set` (the service keeps it; there is no second settings file).
fn save_window_state(window: &WebviewWindow, shared: &Shared) {
    let Some(normal) = *shared.normal.lock().expect("normal lock") else { return };
    let state = WindowState { maximized: window.is_maximized().unwrap_or(false), ..normal };
    let params = json!({ "window_state": state.to_text() });
    if let Err(e) = shared.forwarder.call_with_timeout(Page::Main, "settings.set", Some(params), SAVE_WAIT) {
        // The text of the state is not logged (it is no usage data, but the rule of the forwarder is: no content).
        eprintln!("the window state was not saved: {}", e.name);
    }
}

/// The box window may load the pages of the program and the page of its own scheme (the dashboard), nothing else.
fn box_address_ok(url: &tauri::Url) -> bool {
    app_address_only(url) || url.scheme() == BOX_SCHEME || url.host_str() == Some("pulsebox.localhost")
}

/// What the shell applies from the saved state. 2.x applies only the maximized flag and always opens the window in the middle
/// (the project notes, "Saved at quit"); the card says "restored as 2.x does", so this is `false`. With `true`
/// the shell also puts the window at the saved place and size (kept on a screen by `WindowState::fit`).
const RESTORE_PLACE_AND_SIZE: bool = false;

/// The first size of the window: the same as 2.x (`MainWindow.xaml`: Width 1220, Height 870), in logical units, that is the scale of the screen
/// only (not the text size of Windows and not the page zoom). The least size is the narrow layout of the design, in css pixels (the page's units).
const WINDOW_LOGICAL: (f64, f64) = (1220.0, 870.0);
/// The one knob for how big the whole page is: the zoom of the web view (1.0 is the 16 px text of build.md). The maintainer asked on 2026-12-26 for
/// about 10% smaller, so 0.9. Text and spacing scale together because the pack is drawn in css pixels. The Ctrl+ and Ctrl- zoom of 3.1 turns this
/// same knob. The page reads the result through `devicePixelRatio` and tells the shell (`css_scale`), so the sizes in css pixels stay right.
const PAGE_ZOOM: f64 = 0.9;
const LEAST_CSS: (f64, f64) = (380.0, 480.0);

/// The css scale that the page told, else the scale of the screen.
fn css_scale(window: &WebviewWindow, shared: &Shared) -> f64 {
    shared.css_scale.lock().expect("css scale lock").unwrap_or_else(|| window.scale_factor().unwrap_or(1.0))
}

/// The first size of the window in physical pixels: the 2.x size scaled to this screen, kept inside the work area (the screen without the task
/// bar) and never under the least size.
fn first_size(window: &WebviewWindow, least_scale: f64) -> PhysicalSize<u32> {
    let scale = window.scale_factor().unwrap_or(1.0);
    let (mut w, mut h) = (WINDOW_LOGICAL.0 * scale, WINDOW_LOGICAL.1 * scale);
    if let Ok(Some(monitor)) = window.current_monitor().or_else(|_| window.primary_monitor()) {
        let area = monitor.work_area();
        w = w.min(f64::from(area.size.width) * 0.92);
        h = h.min(f64::from(area.size.height) * 0.92);
    }
    let least = least_for(least_scale);
    PhysicalSize::new((w as u32).max(least.width), (h as u32).max(least.height))
}

/// Put the window where the saved state says, then show it. Without a saved state the window opens in the middle with the
/// 2.x size.
fn restore_and_show(window: &WebviewWindow, shared: &Shared) {
    let saved = match shared.forwarder.call_with_timeout(Page::Main, "settings.get", None, RESTORE_WAIT) {
        Ok(v) => v.get("window_state").and_then(Value::as_str).and_then(WindowState::from_text),
        Err(_) => None,
    };
    let state = match saved {
        Some(s) if RESTORE_PLACE_AND_SIZE => s.fit(&screens(window)),
        Some(s) => WindowState { left: window_state::DEFAULT.left, top: window_state::DEFAULT.top, width: window_state::DEFAULT.width, height: window_state::DEFAULT.height, maximized: s.maximized },
        None => window_state::DEFAULT,
    };
    let first = first_size(window, css_scale(window, shared));
    let (width, height) = if RESTORE_PLACE_AND_SIZE && saved.is_some() { (state.width, state.height) } else { (first.width, first.height) };
    let _ = window.set_size(PhysicalSize::new(width, height));
    if RESTORE_PLACE_AND_SIZE && saved.is_some() {
        let _ = window.set_position(PhysicalPosition::new(state.left, state.top));
    } else {
        let _ = window.center();
    }
    *shared.normal.lock().expect("normal lock") = Some(WindowState { maximized: false, ..state });
    if state.maximized {
        let _ = window.maximize();
    }
    let _ = window.show();
    let _ = window.set_focus();
}

/// Linux: the web view keeps its data (cache, storage) in the data folder of Pulse, not under the Tauri id in the home folder,
/// so "remove everything" takes it away with the rest. Windows: the box window needs its own data folder for its
/// own browser arguments (`webview-box` next to it). macOS keeps the default folder.
#[cfg(any(target_os = "linux", windows))]
fn web_data_dir() -> Option<std::path::PathBuf> {
    config::data_dir().ok().map(|d| d.join("webview"))
}

/// The least size in physical pixels, from the css pixels of the page and the scale it told.
fn least_for(scale: f64) -> PhysicalSize<u32> {
    PhysicalSize::new((LEAST_CSS.0 * scale) as u32, (LEAST_CSS.1 * scale) as u32)
}

/// Tell the window its least size. Only at the start and when the page tells a new scale: on a window that is maximized this call makes
/// the window system place the window again (checked on a real Windows 11 screen: a maximized window stayed at its old corner), so it is
/// not made at each resize.
fn set_least(window: &WebviewWindow, scale: f64) {
    if !window.is_maximized().unwrap_or(false) {
        let _ = window.set_min_size(Some(least_for(scale)));
    }
}

/// A window smaller than the least size is put back to it. True when it was. The least size asked in the builder is not kept by this window
/// without its own bar (checked on a real Windows 11 screen: the window went down to 300 pixels).
fn clamp_to_least(window: &WebviewWindow, scale: f64) -> bool {
    let least = least_for(scale);
    match window.inner_size() {
        Ok(now) if !window.is_maximized().unwrap_or(false) && !window.is_minimized().unwrap_or(false) && (now.width < least.width || now.height < least.height) => {
            let _ = window.set_size(PhysicalSize::new(now.width.max(least.width), now.height.max(least.height)));
            true
        }
        _ => false,
    }
}

fn build_main(app: &AppHandle, page_file: &str, visible: bool) -> tauri::Result<WebviewWindow> {
    #[allow(unused_mut)]
    let mut builder = WebviewWindowBuilder::new(app, Page::Main.label(), WebviewUrl::App(page_file.into()));
    #[cfg(target_os = "linux")]
    if let Some(dir) = web_data_dir() {
        builder = builder.data_directory(dir);
    }
    // The pack draws the window bar (minimise, maximise, close) on Windows only, so the system's own bar is off there. The Mac and Linux keep the
    // system's own bar (on GNOME and KDE it has the shadow and the round corners; a bar drawn by the page was a flat square there). The least size
    // is the narrow layout of the pack (380 wide).
    #[cfg(windows)]
    {
        builder = builder.decorations(false);
    }
    // On the Mac and Linux the page must not draw a second set of the three buttons (frame.js `titleEl` reads this flag).
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        builder = builder.initialization_script("window.PULSE_NATIVE_BAR = true;");
    }
    let window = builder
        .title("Pulse")
        .inner_size(f64::from(window_state::DEFAULT.width), f64::from(window_state::DEFAULT.height))
        .min_inner_size(380.0, 480.0)
        .visible(visible)
        .on_navigation(app_address_only)
        .build()?;
    // The least size asked in the builder is not kept by this window without its own bar (checked on a real Windows 11 screen: the window
    // went down to 300 pixels), so it is set again here in physical pixels, and a resize below it is put back.
    if let Err(e) = window.set_zoom(PAGE_ZOOM) {
        eprintln!("the page zoom was not set: {e}");
    }
    set_least(&window, css_scale(&window, &app.state::<Shared>()));
    let handle = app.clone();
    let w = window.clone();
    window.on_window_event(move |event| {
        let shared = handle.state::<Shared>();
        match event {
            WindowEvent::Moved(_) => remember(&w, &shared),
            WindowEvent::Resized(_) => {
                if !clamp_to_least(&w, css_scale(&w, &shared)) {
                    remember(&w, &shared);
                }
            }
            WindowEvent::CloseRequested { api, .. } => {
                save_window_state(&w, &shared);
                if AT_CLOSE == AtClose::StaysHidden {
                    api.prevent_close();
                    let _ = w.hide();
                }
            }
            _ => {}
        }
    });
    Ok(window)
}

/// A start with an argument, or a second start: show the window and give the page the click target.
fn show_main(app: &AppHandle, target: Option<String>) {
    let shared = app.state::<Shared>();
    if let Some(t) = &target {
        *shared.open_target.lock().expect("open target lock") = Some(t.clone());
    }
    let Some(window) = app.get_webview_window(Page::Main.label()) else { return };
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
    if let Some(t) = target {
        if let Err(e) = app.emit_to(Page::Main.label(), "open-target", json!({ "target": t })) {
            eprintln!("the click target could not be sent to the main page: {e}");
        }
    }
}

/// What a second start says.
#[derive(Debug, PartialEq, Eq)]
enum Message {
    /// `show`: show the window (the active dashboard, or our main screen).
    Show,
    /// `main`: show our main screen, also when a dashboard is active.
    Main,
    /// `open <target>`: show the window and give the page the click target.
    Open(String),
    /// `due <overlay>`: the helper says that an overlay is due. This shell runs and has the door events, so it shows the
    /// overlay itself, only while its window is open and in front (door E.5). Nothing is shown.
    Due(String),
}

/// The message of a second start: `open <target>`, `due <target>` or `show`. Anything else is ignored.
fn parse_message(message: &str) -> Option<Message> {
    if message == "show" {
        return Some(Message::Show);
    }
    if message == "main" {
        return Some(Message::Main);
    }
    if let Some(target) = message.strip_prefix("due ") {
        return (target == "break_overlay" || target == "focus_overlay").then(|| Message::Due(target.to_string()));
    }
    let target = message.strip_prefix("open ")?;
    is_click_target(target).then(|| Message::Open(target.to_string()))
}

struct Args {
    open: Option<String>,
    /// `--main`: show our main screen, not the active dashboard (the way back that needs no window).
    main: bool,
    /// `--due <overlay>`: the helper starts the shell for an overlay that is due (door E.5).
    due: Option<String>,
    selftest: Option<std::path::PathBuf>,
    #[cfg(feature = "selftest")]
    expect: String,
}

fn parse_args() -> Result<Args, String> {
    let mut args = Args {
        open: None,
        main: false,
        due: None,
        selftest: None,
        #[cfg(feature = "selftest")]
        expect: "running".to_string(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--open" => {
                let t = it.next().ok_or("--open needs a click target")?;
                if !is_click_target(&t) {
                    return Err("--open: this is not a click target of the door".to_string());
                }
                args.open = Some(t);
            }
            "--main" => args.main = true,
            "--due" => {
                let t = it.next().ok_or("--due needs an overlay target")?;
                if t != "break_overlay" && t != "focus_overlay" {
                    return Err("--due: this is not an overlay target of the door".to_string());
                }
                args.due = Some(t);
            }
            #[cfg(feature = "selftest")]
            "--selftest" => args.selftest = Some(it.next().ok_or("--selftest needs a folder")?.into()),
            #[cfg(feature = "selftest")]
            "--expect" => args.expect = it.next().ok_or("--expect needs running or not_running")?,
            _ => return Err(format!("unknown argument {a}")),
        }
    }
    Ok(args)
}

pub fn run() -> ExitCode {
    use pulse_shell::opened::life;
    // The window's app id on Wayland (and its class on X11) is the program name, which is the file name `pulse-shell`. GNOME and KDE find the
    // desktop file by that id, so the dock and the app list showed "pulse-shell" with a plain letter. The desktop file is `pulse.desktop`: the
    // name is set to `pulse` before GTK starts so the window belongs to it and gets its name and its logo.
    #[cfg(target_os = "linux")]
    webkit2gtk::glib::set_prgname(Some("pulse"));
    // Why the shell ends is written to `shell-life.log` (the click that opens a shell which then ends within a second, room `alerts` C1 and C2).
    let argv: Vec<String> = std::env::args().skip(1).collect();
    life("start", &format!("args [{}] cwd [{}]", argv.join(" "), std::env::current_dir().map_or_else(|e| format!("?{}", e.kind()), |d| d.display().to_string())));
    std::panic::set_hook(Box::new(|info| {
        let place = info.location().map_or_else(String::new, |l| format!("{}:{}", l.file(), l.line()));
        life("panic", &format!("{place} {info}"));
    }));
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            life("return", &format!("2 arguments: {e}"));
            eprintln!("pulse-shell: {e}");
            return ExitCode::from(2);
        }
    };
    let address = match config::door_address() {
        Ok(a) => a,
        Err(e) => {
            life("return", &format!("2 no door address: {e}"));
            eprintln!("pulse-shell: the door of this user could not be found: {e}");
            return ExitCode::from(2);
        }
    };
    // One shell for each user. The self-test is a test of the forwarder and takes no part in it.
    let _server;
    let (msg_tx, msg_rx) = std::sync::mpsc::channel::<String>();
    if args.selftest.is_none() {
        let message = match (&args.open, &args.due) {
            (Some(t), _) => format!("open {t}"),
            (None, Some(t)) => format!("due {t}"),
            (None, None) if args.main => "main".to_string(),
            (None, None) => "show".to_string(),
        };
        let claim = config::shell_address().and_then(|a| single::claim(&a, &message, move |m| drop(msg_tx.send(m))));
        match claim {
            Ok(Claim::Second) => {
                life("return", "0 another shell runs and took the message");
                return ExitCode::SUCCESS;
            }
            Ok(Claim::First(server)) => _server = Some(server),
            // A fault of the lock must not keep the window from opening: this shell runs without the lock.
            Err(e) => {
                life("lock", &format!("failed ({}); runs without it", e.kind()));
                eprintln!("pulse-shell: the one-shell lock failed ({}); the shell runs without it", e.kind());
                _server = None;
            }
        }
    } else {
        _server = None;
    }

    let sink = Arc::new(TauriSink { app: OnceLock::new() });
    let forwarder = Forwarder::new(address, sink.clone());
    let shared = Shared {
        css_scale: Mutex::new(None),
        zoom: Mutex::new(PAGE_ZOOM),
        forwarder: forwarder.clone(),
        // A start for a due overlay (no shell ran) opens on the overlay, as for a click.
        open_target: Mutex::new(args.open.clone().or_else(|| args.due.clone())),
        normal: Mutex::new(None),
        box_beat: Mutex::new(None),
        box_failed: AtomicBool::new(false),
        box_watch: AtomicBool::new(false),
        pending_link: Arc::new(Mutex::new(None)),
        #[cfg(feature = "selftest")]
        selftest: args.selftest.clone().map(|out| selftest::SelfTest::new(out, args.expect.clone())),
    };
    let selftest_mode = args.selftest.is_some();
    let main_only = args.main;
    if !selftest_mode {
        if let Some(t) = args.open.as_ref().or(args.due.as_ref()) {
            pulse_shell::opened::note("opened", t);
        }
    }
    let box_forwarder = forwarder.clone();
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(shared)
        .register_asynchronous_uri_scheme_protocol(BOX_SCHEME, move |_ctx, request, responder| {
            // The self-test build also serves one hostile dashboard (`ui/selftest-hostile.html`), so every system's web view can be tried with it.
            #[cfg(feature = "selftest")]
            let hostile = request.uri().path().contains("hostile");
            #[cfg(not(feature = "selftest"))]
            let _ = &request;
            // Any address of the scheme gives the active dashboard (the person's file, wrapped with the policy of the box). The page
            // is made on a thread of its own: the door may take a moment.
            let forwarder = box_forwarder.clone();
            std::thread::spawn(move || {
                #[cfg(feature = "selftest")]
                let body = if hostile { dashboard::wrap(include_str!("../ui/selftest-hostile.html")) } else { box_page_body(&forwarder) };
                #[cfg(not(feature = "selftest"))]
                let body = box_page_body(&forwarder);
                let response = tauri::http::Response::builder()
                    .status(200)
                    .header("Content-Type", "text/html; charset=utf-8")
                    .header("Content-Security-Policy", dashboard::BOX_POLICY)
                    .header("Cache-Control", "no-store")
                    .body(body.into_bytes())
                    .expect("a response of fixed parts");
                responder.respond(response);
            });
        });
    #[cfg(feature = "selftest")]
    let builder = builder.invoke_handler(tauri::generate_handler![
        door,
        door_state,
        window_control,
        start_pulse,
        take_open_target,
        texts,
        open_folder,
        open_link,
        data_size,
        install_info,
        data_action,
        dashboard_prompt,
        dashboard_add,
        dashboard_apply,
        dashboard_link_fetch,
        dashboard_link_add,
        dashboard_link_cancel,
        account_open_page,
        box_beat,
        box_open_main,
        box_info,
        selftest::selftest_info,
        selftest::selftest_calls,
        selftest::selftest_report
    ]);
    #[cfg(not(feature = "selftest"))]
    let builder = builder.invoke_handler(tauri::generate_handler![door, door_state, take_open_target, window_control, start_pulse, texts, open_folder, open_link, data_size, install_info, data_action, dashboard_prompt, dashboard_add, dashboard_apply, dashboard_link_fetch, dashboard_link_add, dashboard_link_cancel, account_open_page, box_beat, box_open_main, box_info]);
    let built = builder
        .setup(move |app| {
            let handle = app.handle().clone();
            let _ = sink.app.set(handle.clone());
            if selftest_mode {
                #[cfg(feature = "selftest")]
                selftest::open_windows(&handle, &forwarder)?;
            } else {
                let window = build_main(&handle, "things/index.html", false)?;
                forwarder.attach(Page::Main);
                forwarder.start();
                let h = handle.clone();
                std::thread::spawn(move || {
                    let shared = h.state::<Shared>();
                    // A start with a click target or with `--main` shows our main screen. Any other start shows the active dashboard.
                    let target = shared.open_target.lock().expect("open target lock").is_some();
                    if !main_only && !target && active_dashboard(&shared) && open_box(&h).is_ok() {
                        return;
                    }
                    restore_and_show(&window, &shared);
                });
            }
            // The messages of later starts (a click target of an alert).
            let h = handle.clone();
            std::thread::spawn(move || {
                for message in msg_rx {
                    match parse_message(&message) {
                        Some(Message::Show) => show_front(&h),
                        Some(Message::Main) => show_main(&h, None),
                        Some(Message::Open(target)) => {
                            pulse_shell::opened::note("opened", &target);
                            show_main(&h, Some(target));
                        }
                        Some(Message::Due(target)) => pulse_shell::opened::note("due", &target),
                        None => eprintln!("pulse-shell: a message of a second start was not understood"),
                    }
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!());
    let app = match built {
        Ok(app) => app,
        Err(e) => {
            life("return", &format!("1 the shell could not be built: {e}"));
            eprintln!("pulse-shell: the shell could not be built: {e}");
            return ExitCode::from(1);
        }
    };
    life("running", "the event loop starts");
    app.run(|_app, event| {
        match &event {
            RunEvent::ExitRequested { code, .. } => life("exit_requested", &format!("code {code:?}")),
            RunEvent::Exit => life("exit", "the event loop ended"),
            RunEvent::WindowEvent { label, event: WindowEvent::Destroyed, .. } => life("window_destroyed", label),
            _ => {}
        }
        if let RunEvent::ExitRequested { api, code, .. } = event {
            // The shell that stays hidden ends only by an exit that somebody asked for (a tray entry), never
            // because its last window closed.
            if AT_CLOSE == AtClose::StaysHidden && code.is_none() {
                api.prevent_exit();
            }
        }
    });
    life("return", "0 the event loop returned");
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_start_says_show_open_or_due() {
        assert_eq!(parse_message("show"), Some(Message::Show));
        assert_eq!(parse_message("main"), Some(Message::Main));
        assert_eq!(parse_message("open limits"), Some(Message::Open("limits".to_string())));
        assert_eq!(parse_message("open break_overlay"), Some(Message::Open("break_overlay".to_string())));
        assert_eq!(parse_message("due break_overlay"), Some(Message::Due("break_overlay".to_string())));
        assert_eq!(parse_message("due focus_overlay"), Some(Message::Due("focus_overlay".to_string())));
    }

    #[test]
    fn a_due_start_names_an_overlay_only_and_other_words_are_ignored() {
        assert_eq!(parse_message("due limits"), None);
        assert_eq!(parse_message("due"), None);
        assert_eq!(parse_message("open nowhere"), None);
        assert_eq!(parse_message(""), None);
    }
}
