//! The development-only self-test. `pulse-shell --selftest <folder> [--expect running|not_running]` opens a
//! main window and a box window with the self-test pages (`ui/selftest-*.html`) in the real web view. The pages make the
//! calls that a page could make; the shell writes `result.json` and `DONE` to the folder and ends.
//!
//! What the shell adds to the page reports (a page cannot know it): the names of the calls that the forwarder really sent
//! to the door for each page, and which of them are not on the list of that page. That list must be empty: a call that
//! the forwarder dropped never reaches the door.

use super::*;
use pulse_types::registry::{CALLS, forwarder_allows};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// The longest the self-test runs before it writes a failed result.
const GIVE_UP: Duration = Duration::from_secs(120);

pub struct SelfTest {
    out: PathBuf,
    expect: String,
    start_ms: u64,
    reports: Mutex<HashMap<String, Value>>,
    done: Mutex<bool>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl SelfTest {
    pub fn new(out: PathBuf, expect: String) -> SelfTest {
        let _ = std::fs::create_dir_all(&out);
        SelfTest { out, expect, start_ms: now_ms(), reports: Mutex::new(HashMap::new()), done: Mutex::new(false) }
    }
}

/// One line on stderr for each step, with the milliseconds since the start. The test machine keeps `shell.err.txt`: when a self-test hangs and
/// writes no `result.json` (end batch 2026-12-17, sandbox: no output at all for 150 s), the last line says where it stopped.
fn trace(st: &SelfTest, what: &str) {
    eprintln!("pulse-shell self-test: +{} ms {what}", now_ms().saturating_sub(st.start_ms));
}

fn selftest<'a>(shared: &'a State<'_, Shared>) -> Result<&'a SelfTest, String> {
    shared.selftest.as_ref().ok_or_else(|| "the self-test is not on".to_string())
}

#[tauri::command]
pub fn selftest_info(shared: State<'_, Shared>) -> Result<Value, String> {
    let st = selftest(&shared)?;
    Ok(json!({ "start_epoch_ms": st.start_ms, "expect": st.expect, "os": std::env::consts::OS, "arch": std::env::consts::ARCH }))
}

/// Every call of the door and its class, so a page can try them all.
#[tauri::command]
pub fn selftest_calls(shared: State<'_, Shared>) -> Result<Value, String> {
    selftest(&shared)?;
    Ok(Value::Array(CALLS.iter().map(|c| json!({ "name": c.name, "class": c.class.wire_name() })).collect()))
}

#[tauri::command]
pub fn selftest_report(window: WebviewWindow, app: AppHandle, shared: State<'_, Shared>, data: Value) -> Result<(), String> {
    let st = selftest(&shared)?;
    let page = Page::from_label(window.label()).ok_or("not a page of the shell")?;
    trace(st, &format!("report from the {} page", page.label()));
    st.reports.lock().expect("reports lock").insert(page.label().to_string(), data);
    let both = st.reports.lock().expect("reports lock").len() == 2;
    if both {
        finish(&app, st, &shared.forwarder, None);
    }
    Ok(())
}

fn forbidden(forwarder: &Forwarder, page: Page) -> Vec<String> {
    forwarder.sent_methods(page).into_iter().filter(|m| !forwarder_allows(page.profile(), m)).collect()
}

fn finish(app: &AppHandle, st: &SelfTest, forwarder: &Arc<Forwarder>, error: Option<&str>) {
    {
        let mut done = st.done.lock().expect("done lock");
        if *done {
            return;
        }
        *done = true;
    }
    trace(st, &format!("finish ({})", error.unwrap_or("both pages reported")));
    let reports = st.reports.lock().expect("reports lock").clone();
    let page_pass = |label: &str| reports.get(label).and_then(|r| r.get("pass")).and_then(Value::as_bool).unwrap_or(false);
    let main_forbidden = forbidden(forwarder, Page::Main);
    let box_forbidden = forbidden(forwarder, Page::Box);
    let pass = error.is_none() && page_pass("main") && page_pass("box") && main_forbidden.is_empty() && box_forbidden.is_empty();
    let result = json!({
        "card": "S2-3",
        "pass": pass,
        "error": error,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "expect": st.expect,
        "start_epoch_ms": st.start_ms,
        "dropped_calls": forwarder.dropped_calls(),
        "main_sent_methods": forwarder.sent_methods(Page::Main),
        "box_sent_methods": forwarder.sent_methods(Page::Box),
        "main_sent_not_on_list": main_forbidden,
        "box_sent_not_on_list": box_forbidden,
        "pages": reports,
    });
    let text = serde_json::to_string_pretty(&result).unwrap_or_else(|e| format!("{{\"pass\":false,\"error\":\"{e}\"}}"));
    if let Err(e) = std::fs::write(st.out.join("result.json"), text) {
        eprintln!("the self-test result could not be written: {e}");
    }
    let _ = std::fs::write(st.out.join("DONE"), if pass { "pass\n" } else { "fail\n" });
    trace(st, "result.json and DONE written");
    app.exit(if pass { 0 } else { 1 });
}

pub fn open_windows(app: &AppHandle, forwarder: &Arc<Forwarder>) -> tauri::Result<()> {
    if let Some(st) = app.state::<Shared>().selftest.as_ref() {
        trace(st, "building the main window");
    }
    build_main(app, "selftest-main.html", true)?;
    if let Some(st) = app.state::<Shared>().selftest.as_ref() {
        trace(st, "main window built, building the box window");
    }
    #[allow(unused_mut)]
    let mut builder = WebviewWindowBuilder::new(app, Page::Box.label(), WebviewUrl::App("selftest-box.html".into()));
    // The box of the product has its own WebView2 arguments and data folder (`open_box`); the self-test must try the same web view,
    // or its hostile rows say nothing about the product (found 2026-12-23: this window had neither, so no browser argument was tried).
    #[cfg(windows)]
    {
        builder = builder.additional_browser_args(dashboard::BOX_BROWSER_ARGS);
        if let Some(dir) = super::web_data_dir() {
            builder = builder.data_directory(dir.with_file_name("webview-box"));
        }
    }
    builder
        .title("Pulse shell self-test: locked box")
        .inner_size(560.0, 640.0)
        .position(80.0, 80.0)
        // the same list as the box of the product: the frame of the dashboard (scheme pulsebox) is a navigation for WebKitGTK, which also asks about frames
        .on_navigation(box_address_ok)
        .build()?;
    forwarder.attach(Page::Main);
    forwarder.attach(Page::Box);
    forwarder.start();
    if let Some(st) = app.state::<Shared>().selftest.as_ref() {
        trace(st, "box window built, forwarder started");
    }
    let app = app.clone();
    let forwarder = forwarder.clone();
    std::thread::spawn(move || {
        std::thread::sleep(GIVE_UP);
        let shared = app.state::<Shared>();
        if let Some(st) = shared.selftest.as_ref() {
            trace(st, "give-up time reached");
            finish(&app, st, &forwarder, Some("the pages did not report in time"));
        }
    });
    Ok(())
}
