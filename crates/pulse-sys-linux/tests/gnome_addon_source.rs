//!: checks on the source of the GNOME add-on (`linux/gnome-extension/`). They run on every system.
//! The add-on must not read window titles ("wrong way" of the card): the events carry the app id only.

use std::path::PathBuf;

fn addon_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../linux/gnome-extension/pulse@digitalwellbeingpc.com")
}

fn read(name: &str) -> String {
    let p = addon_dir().join(name);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("cannot read {}: {e}", p.display()))
}

#[test]
fn the_add_on_reads_no_window_title() {
    let js = read("extension.js").to_lowercase();
    for word in ["title", "get_description", "get_pid"] {
        assert!(!js.contains(word), "the add-on source mentions `{word}`: it must send the app id only");
    }
    // The window class is allowed for a window with no desktop file, and only for that.
    if js.contains("get_wm_class") {
        assert!(js.contains("startswith('window:')"), "get_wm_class is for `window:` ids only");
    }
}

#[test]
fn the_add_on_keeps_no_file_and_has_no_timer() {
    let js = read("extension.js");
    for word in ["Gio.File", "GLib.file_set_contents", "GLib.timeout_add", "GLib.idle_add", "setTimeout", "setInterval", "Main.panel"] {
        assert!(!js.contains(word), "the add-on source uses `{word}`");
    }
}

#[test]
fn the_add_on_declares_only_the_gnome_version_that_a_room_proved() {
    // GNOME Shell 46 (Ubuntu 24.04) is the one proven: the project notes Add a version here only
    // with the result of a room that ran it.
    let meta = read("metadata.json");
    assert!(meta.contains("\"uuid\": \"pulse@digitalwellbeingpc.com\""));
    assert!(meta.contains("\"shell-version\": [\"46\"]"), "{meta}");
}

#[test]
fn the_names_on_the_bus_are_the_ones_of_the_helper() {
    let js = read("extension.js");
    assert!(js.contains("'dev.pulse.Addon'") && js.contains("'/dev/pulse/Addon'"));
    for member in ["FocusChanged", "Focused", "Minimize"] {
        assert!(js.contains(member), "{member}");
    }
}
