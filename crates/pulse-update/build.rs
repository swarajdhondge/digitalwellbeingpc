//! A release build for Windows or macOS must have the public update key (`PULSE_UPDATE_PUBKEY`, 64 hex digits, the project notes).
//! Without it the installed program could not check an update, so a release that shipped like that could never update itself:
//! the build stops with a plain error instead. A test setup that builds the release profile only to run tests names that with
//! `PULSE_UPDATE_ALLOW_NO_KEY=1`; a build for a person never sets it. Linux installs nothing by itself, so it needs no key.

fn main() {
    println!("cargo:rerun-if-env-changed=PULSE_UPDATE_PUBKEY");
    println!("cargo:rerun-if-env-changed=PULSE_UPDATE_ALLOW_NO_KEY");
    println!("cargo:rerun-if-changed=build.rs");
    let release = std::env::var("PROFILE").is_ok_and(|p| p == "release");
    let target = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if !release || !(target == "windows" || target == "macos") {
        return;
    }
    let key = std::env::var("PULSE_UPDATE_PUBKEY").unwrap_or_default();
    let key = key.trim();
    if key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return;
    }
    if std::env::var("PULSE_UPDATE_ALLOW_NO_KEY").is_ok_and(|v| v == "1") {
        println!("cargo:warning=release build without PULSE_UPDATE_PUBKEY (PULSE_UPDATE_ALLOW_NO_KEY=1): this build cannot take updates, do not ship it");
        return;
    }
    panic!(
        "a release build needs the public update key: set PULSE_UPDATE_PUBKEY to the 64 hex digits of the release key \
         (see BUILDING.md), or the program could never check an update. A release with no key must not ship."
    );
}
