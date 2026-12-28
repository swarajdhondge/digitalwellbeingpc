//! The page tests of the main screen (the Things pack, `ui/things`). The pure parts (dates, words, the keys that the pages ask for) run
//! in JavaScriptCore (`tests/page/run.js`, by the test script; a Windows test machine runs the same file in Edge). Here, in Rust, are
//! the checks of the files: what the pack may load and store, which calls it makes, what it ships.

use std::path::{Path, PathBuf};

fn things() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/things")
}

/// The files of the pack that run in the window (not the preview page, which carries sample answers).
fn pack_scripts() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(things()).expect("ui/things").flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".js") {
            out.push((name, std::fs::read_to_string(entry.path()).expect("page script")));
        }
    }
    assert!(out.len() >= 12, "the test found only {} scripts", out.len());
    out
}

/// The window title of the main window is "Pulse" (checklist row 1): the page title, and the title that the shell gives the window.
#[test]
fn the_main_window_title_is_pulse() {
    let crate_dir = env!("CARGO_MANIFEST_DIR");
    let page = std::fs::read_to_string(things().join("index.html")).expect("index.html");
    assert!(page.contains("<title>Pulse</title>"), "the page title is not Pulse");
    let app = std::fs::read_to_string(format!("{crate_dir}/src/app.rs")).expect("app.rs");
    assert!(app.contains(".title(\"Pulse\")"), "the shell does not title the main window Pulse");
    assert!(app.contains("\"things/index.html\""), "the shell does not open the Things pack as the main screen");
}

/// The page code never writes a style attribute (the content security policy of the shell has no `unsafe-inline`), never loads from
/// outside, never stores data in the web view and never polls; the preview page is not the window page.
#[test]
fn the_page_files_follow_the_content_security_policy() {
    let main_html = std::fs::read_to_string(things().join("index.html")).expect("index.html");
    assert!(!main_html.contains("preview"), "index.html must not load the preview scripts");
    assert!(!main_html.contains("<style") && !main_html.contains(" style="), "index.html has an inline style");
    assert!(main_html.contains("src=\"../bridge.js\""), "the pack must load the bridge of the shell");
    assert!(!things().join("bridge.js").exists(), "the pack must not ship its own copy of bridge.js");
    for (name, text) in pack_scripts() {
        let outside = text.replace("http://www.w3.org/2000/svg", "");
        assert!(!outside.contains("http://") && !outside.contains("https://"), "{name} names an outside address");
        assert!(!text.contains("localStorage") && !text.contains("sessionStorage") && !text.contains("indexedDB"), "{name} stores data in the web view (plan P13: no second copy)");
        assert!(!text.contains("setInterval"), "{name} polls: the page listens to events and counts a clock with timeouts");
        assert!(!text.contains("style=\""), "{name} writes an inline style");
    }
    for entry in std::fs::read_dir(things()).expect("ui/things").flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".css") {
            let css = std::fs::read_to_string(entry.path()).expect("css");
            assert!(!css.contains("http://") && !css.contains("https://") && !css.contains("@import"), "{name} loads from outside");
        }
    }
}

/// The preview page and its sample answers are for pictures and tests, not for the program: they are not part of this source tree, and must never be put
/// in `ui`, which the shell bundles.
#[test]
fn the_preview_files_do_not_ship() {
    assert!(!things().join("preview.html").exists() && !things().join("preview").exists(), "the preview files are in ui/things: they would ship");
}

/// The pack is one folder with `pulse-ui.json` and fits in 1 MB (docs: ui-packs, the bar every pack passes).
#[test]
fn the_pack_has_its_manifest_and_stays_under_one_megabyte() {
    let manifest: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(things().join("pulse-ui.json")).expect("pulse-ui.json")).expect("json");
    assert_eq!(manifest["name"], "Things");
    assert_eq!(manifest["level"], "read and change");
    fn size(dir: &Path) -> u64 {
        std::fs::read_dir(dir).expect("dir").flatten().map(|e| if e.path().is_dir() { size(&e.path()) } else { e.metadata().expect("meta").len() }).sum()
    }
    let total = size(&things());
    assert!(total < 1024 * 1024, "ui/things is {total} bytes");
}

/// Every call that the page makes is a call of the main screen list (door E.7): the forwarder drops any other, so a call that is not on
/// the list would be a button that does nothing. The names are the single-quoted words of the shape `group.call` in the page scripts.
#[test]
fn every_call_of_the_page_is_on_the_main_screen_list() {
    use pulse_types::registry::{ForwarderProfile, forwarder_allows};
    let groups = [
        "usage", "focus", "rules", "settings", "status", "capabilities", "goal", "limit", "break", "winddown", "hearing", "category", "categories", "controls", "insights",
        "pin", "family", "confirm", "update", "import", "data", "backup", "logs", "apps",
    ];
    let mut names = std::collections::BTreeSet::new();
    for (_, text) in pack_scripts() {
        let chars: Vec<char> = text.chars().collect();
        for (at, _) in chars.iter().enumerate().filter(|(_, c)| **c == '\'') {
            let word: String = chars[at + 1..].iter().take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || **c == '.' || **c == '_').collect();
            if chars.get(at + 1 + word.chars().count()) != Some(&'\'') {
                continue;
            }
            // The door events that the page listens to have the shape of a call, but they are not calls.
            let events = ["usage.changed", "rules.changed", "settings.changed", "capabilities.changed", "import.progress", "update.changed"];
            if let Some((group, rest)) = word.split_once('.') {
                if !rest.is_empty() && groups.contains(&group) && !events.contains(&word.as_str()) {
                    names.insert(word.clone());
                }
            }
        }
    }
    for want in ["usage.today", "usage.days", "limit.put", "settings.set", "pin.open", "insights.act", "family.set", "focus.start"] {
        assert!(names.contains(want), "the test did not find {want} in {names:?}");
    }
    for name in &names {
        assert!(forwarder_allows(ForwarderProfile::MainScreen, name), "the page calls {name}, which the forwarder drops for the main screen");
    }
}

///: the box page holds the dashboard in a sandboxed frame with no way out. The frame has no `allow-same-origin` (an empty
/// origin: it cannot reach the box page or the commands of the shell), no popups, no forms, no top navigation. The policy of the
/// windows frames only the scheme of the dashboard. The box window may use only the commands that it needs.
#[test]
fn the_box_page_is_a_sandboxed_frame_and_the_box_has_the_smallest_set_of_commands() {
    let crate_dir = env!("CARGO_MANIFEST_DIR");
    let html = std::fs::read_to_string(format!("{crate_dir}/ui/box.html")).expect("box.html");
    assert!(html.contains("sandbox=\"allow-scripts\""), "the frame is sandboxed with scripts only");
    for bad in ["allow-same-origin", "allow-top-navigation", "allow-popups", "allow-forms", "allow-modals", "allow-downloads", "allow-pointer-lock"] {
        assert!(!html.contains(bad), "box.html allows {bad}");
    }
    assert!(!html.contains("<style") && !html.contains(" style="), "box.html has an inline style");
    let js = std::fs::read_to_string(format!("{crate_dir}/ui/box.js")).expect("box.js");
    assert!(!js.contains("http://") && !js.contains("https://"), "box.js names an outside address");
    assert!(js.contains("e.source !== frame.contentWindow"), "box.js must check that a message comes from the frame");
    let conf = std::fs::read_to_string(format!("{crate_dir}/tauri.conf.json")).expect("tauri.conf.json");
    assert!(conf.contains("frame-src pulsebox: http://pulsebox.localhost"), "the windows frame only the scheme of the dashboard");
    assert!(!conf.contains("unsafe-inline") && !conf.contains("unsafe-eval"), "the policy of the windows has no unsafe source");
    let caps: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(format!("{crate_dir}/capabilities/box.json")).expect("box.json")).expect("json");
    let got: Vec<&str> = caps["permissions"].as_array().expect("permissions").iter().map(|p| p.as_str().expect("text")).collect();
    let want = [
        "allow-door", "allow-door-state", "allow-box-beat", "allow-box-open-main", "allow-box-info", "allow-selftest-info", "allow-selftest-calls", "allow-selftest-report",
        "core:event:allow-listen", "core:event:allow-unlisten",
    ];
    assert_eq!(got, want, "the commands of the box window");
    // The main window has the three dashboard commands, the box window has none of them.
    assert!(!got.iter().any(|p| p.contains("dashboard")));
}
