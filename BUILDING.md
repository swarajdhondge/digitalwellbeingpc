# Building Pulse

Pulse is written in Rust. The same source builds for Windows, macOS and Linux.

## What you need

- The Rust toolchain named in [`rust-toolchain.toml`](rust-toolchain.toml). With [rustup](https://rustup.rs) installed,
  the right version is picked up by itself (run `rustup toolchain install` once inside the repository).
- A C compiler. Pulse builds the SQLite3 Multiple Ciphers library from the source in `vendor/sqlite3mc/` while it builds.
  - Windows: Visual Studio Build Tools (MSVC) with the "Desktop development with C++" part.
  - macOS: the Xcode command line tools (`xcode-select --install`).
  - Linux: `build-essential` and `pkg-config`.
- Linux only: the development files of the web view and the tray. On Debian and Ubuntu:

  ```sh
  sudo apt-get install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev \
    libayatana-appindicator3-dev librsvg2-dev libxdo-dev
  ```

  Windows and macOS use the web view of the system and need nothing more.

## Build and test

```sh
cargo build --release --locked
cargo test --workspace --locked
```

`--locked` makes the build use exactly the versions in `Cargo.lock`. The programs are in `target/release/`:
`pulse-service` (the tracker and the one local door), `pulse-helper` (one small helper for each signed-in user),
`pulse-shell` (the window), and `pulse` (the command line and the MCP server).

Some tests need a real desktop, a second user account or a second PC, and are marked `#[ignore]`. A plain
`cargo test --workspace --locked` runs everything else, and that is what CI runs on every pull request.

### Optional features

`pulse-service` has cargo features. `store` builds the light version for the Microsoft Store. `linking` and `accounts`
are parked for a later release and are off by default. A normal build needs none of them.

## Installers

The installers are scripts in [`installer/`](installer). Each one takes the folder with the release programs, so
run `cargo build --release --locked` first.

| System | Script | Tools |
|---|---|---|
| Linux (`.deb`) | `sh installer/linux/build-deb.sh target/release out` | `dpkg-deb` |
| Linux (`.rpm`) | `sh installer/linux/build-rpm.sh target/release out` | `rpmbuild` |
| macOS (full install, `.pkg`) | `sh installer/macos/full/build.sh target/release out` | Xcode command line tools |
| macOS (app and disk image) | `sh installer/macos/build.sh <version> out` | .NET SDK and Velopack `vpk` |
| Windows (full install, `.msi`) | `installer\windows\build.ps1 -Bin target\release -Out out` | WiX 5 |
| Windows (Microsoft Store package) | `sh installer/store/pack.sh <stage> <out> <version>` | `makemsix`, `osslsigncode` |

Read the first lines of each script: they say what the script needs and which environment variables it reads.
The package version defaults to `3.0.0`. Set `PULSE_PACKAGE_VERSION` for the Linux scripts to change it.

## Signing and releases

A build from this source works, and you can install and run it. Two things are the work of the maintainer and
cannot be done from a clone:

- **Update signature.** Pulse checks every update against a public key that is built into the program. A release build
  needs that key in `PULSE_UPDATE_PUBKEY` (64 hex digits). Without it a release build stops with a message. For a build of
  your own that never has to take updates, set `PULSE_UPDATE_ALLOW_NO_KEY=1`: that build cannot update and must not be
  shipped. The matching private key is held by the maintainer, and release files are signed by `tools/release/sign`
  with it. An update that you sign with your own key is not accepted by the official builds.
- **Code signing.** The official Windows and macOS builds are signed with the maintainer's certificates. A build of
  your own is unsigned (macOS: ad-hoc signed), so the system will ask you to confirm it the first time.

Google sign-in is built in only when `PULSE_GOOGLE_DESKTOP_SECRET` is set while building. A build without it works and has no
Google sign-in.

## Layout

| Path | What it is |
|---|---|
| `crates/` | The Rust workspace: the core rules and counting, the data store, the service, the helper, the window, the command line, the system parts for each system, the updater |
| `texts/` | The words of the app, one JSON file per language |
| `installer/` | Packaging for each system |
| `linux/` | The GNOME extension and the KDE scripts that tell the helper which window is in front |
| `ui/` | Pages shared by the window |
| `vendor/` | SQLite3 Multiple Ciphers, as one source file (see `vendor/sqlite3mc/SOURCE.txt`) |
| `spec/` | The door (the local API), the data format and the insight rules |
| `tools/release/` | Release scripts for the maintainer |

See [CONTRIBUTING.md](CONTRIBUTING.md) to send a change and [TESTING.md](TESTING.md) for what is tested and how.
