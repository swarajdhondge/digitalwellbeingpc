//! The updater of Pulse 3. Plain Rust with no system call except the start of `Update.exe`.
//!
//! - `version`: version texts, their order, and the version of the installed package (`current\sq.version`).
//! - `schedule`: the first check after 60 s, then every 24 h, and no check in the background in manual mode.
//! - `feed`: the feed of a folder (`releases.<channel>.json`), the newest package, the test feed rule.
//! - `install`: where the install folder is, the pending package, and the words that `Update.exe apply` takes.
//! - `detach`: keep the standard handles of this program out of a started child (Windows).
//! - `engine`: check, download (a copy that is checked with its SHA-256), apply.
//! - `hooks`: the `--veloapp-*` words that Update.exe sends to a program (they must be answered at once).
//! - `hook_work`: what the main program does in a hook (the Run value, the uninstall), against a small trait.
//! - `flow`: the pages of the uninstaller and the way between them (the pages are in the service crate).
//! - `uninstall`: the three choices of the uninstaller and the lists of what each removes.
//! - `mac_remove`: "Remove Pulse" on the Mac: the three choices, the login item, the bundle.
//! - `pathvar`: removing one folder from a PATH text and nothing else.
//! - `folder_swap`: the file by file replacement of a program folder with a way back (the `Swap` of the full install).
//! - `sign`: the Ed25519 check of a package of the full install, the key built into the service, and the signing used by `pulse-sign` and the tests.
//! - `sysupdate`: the own update step of a full install: stage, check, replace, answer `hello` or roll back.

pub mod detach;
pub mod engine;
pub mod feed;
pub mod folder_swap;
pub mod flow;
pub mod hook_work;
pub mod hooks;
pub mod install;
pub mod mac_remove;
pub mod pathvar;
pub mod schedule;
pub mod sha256;
pub mod sign;
pub mod sysupdate;
pub mod uninstall;
pub mod version;

/// The id of the package. Pulse 2.6.0 has the same one, so 2.6.0 takes a 3.0 package as its own update.
pub const PACKAGE_ID: &str = "DigitalWellbeingPC";
/// The channel of the feed file of this system's package (`releases.win.json`; `releases.osx.json` on a Mac).
pub const CHANNEL: &str = if cfg!(target_os = "macos") { "osx" } else { "win" };
/// The channel of the feed file of the full install (system mode): `releases.syswin.json` (`releases.sysosx.json` on a Mac). It is the
/// same JSON as the feed of the light version; its package is a tar file `DigitalWellbeingPC-<version>-<channel>-full.tar` with a `.sig`
/// beside it, which the update step of the service (`--apply-update`) takes as it is. No hyphen in the name: the version is read before it.
pub const SYSTEM_CHANNEL: &str = if cfg!(target_os = "macos") { "sysosx" } else { "syswin" };
