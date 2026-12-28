//!: checks on the source of the KWin scripts (`linux/kwin-script/`). They run on every system.
//! The scripts must not read window titles ("wrong way" of the card): they send the app id and the full-screen flag only.

use std::path::PathBuf;

const FILES: &[&str] = &["pulse-focus.js", "pulse-query.js", "pulse-minimize.js"];

fn read(name: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../linux/kwin-script").join(name);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("cannot read {}: {e}", p.display()))
}

/// The text of a script without its `//` comment lines (the comments say "no titles" in words).
fn code(name: &str) -> String {
    read(name).lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
}

#[test]
fn the_scripts_read_no_window_title() {
    for f in FILES {
        let js = code(f).to_lowercase();
        for word in ["caption", "title", ".pid", "executable", "commandline"] {
            assert!(!js.contains(word), "{f} mentions `{word}`: it must send the app id only");
        }
    }
}

#[test]
fn the_event_script_has_no_timer_and_keeps_no_file() {
    let js = code("pulse-focus.js");
    for word in ["QTimer", "setTimeout", "setInterval", "readConfig", "writeConfig", "XMLHttpRequest"] {
        assert!(!js.contains(word), "the event script uses `{word}`");
    }
}

#[test]
fn the_scripts_know_both_plasma_versions() {
    // Plasma 6: windowActivated, activeWindow, windowList. Plasma 5.27: clientActivated, activeClient, clientList.
    let focus = code("pulse-focus.js");
    for word in ["windowActivated", "clientActivated", "activeWindow", "activeClient"] {
        assert!(focus.contains(word), "pulse-focus.js lacks `{word}`");
    }
    let min = code("pulse-minimize.js");
    for word in ["windowList", "clientList"] {
        assert!(min.contains(word), "pulse-minimize.js lacks `{word}`");
    }
    assert!(code("pulse-query.js").contains("activeClient"));
}

#[test]
fn the_names_on_the_bus_are_the_ones_of_the_helper() {
    for (f, method) in [("pulse-focus.js", "Report"), ("pulse-query.js", "Answer"), ("pulse-minimize.js", "Minimized")] {
        let js = code(f);
        assert!(js.contains("\"dev.pulse.Kwin\", \"/dev/pulse/Kwin\", \"dev.pulse.Kwin\""), "{f}");
        assert!(js.contains(&format!("\"{method}\"")), "{f}");
    }
    assert!(read("pulse-minimize.js").contains("\"KEY_HERE\""), "the helper replaces KEY_HERE");
}
