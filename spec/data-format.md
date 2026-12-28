# Data format 2: the file, the lock, the import

Written 2026-12-13.

This is the one document that says what Pulse 3 stores, where it stores it, how the file is locked, and how old data comes in and goes back. It has no code. an earlier step (the store), an earlier step (the import) and an earlier step (the parity run) build on it.

## 0. How to read this document

Marks used in every section:
- `[S1]` to `[S20]`: **checked**. The source is in the list at the end of this section. I read it on 2026-12-13.
- `(from memory)`: **not checked**. It is what I know, but I did not read it today. Do not build on it without a check.
- `PROPOSED`: the choice is not settled and waits. After the stage 0 review only three points keep the mark, each with the words "waits for stage 2 or 5" (the Store uninstall, the light uninstaller, the text when a key is lost). Every other proposal is settled: section 11 gives the verdict of the review for each one.
- "Unproven": I did not build or run it. A test in a test setup must show it.

The three words:
- **format 1** is the 2.x file (`user_version` 1, local time with no zone). **format 2** is the Pulse 3 file (`user_version` 2).
- **the person** is the human. **user** is the row in the `user` table.
- **ms** means milliseconds since 1970-01-01 00:00:00 UTC.

The short answer, so that a reader can stop here:
1. Folders: the plan's table holds, with two changes. Windows light version: `%LocalAppData%\Pulse3` (the plan's name is the 2.x data folder). Linux full install: data in `/var/opt/pulse` (the plan's `/var/lib/pulse` breaks the Linux rule for `/opt` packages). Section 1.
2. Lock: SQLite3 Multiple Ciphers, built by Pulse itself and set to write the SQLCipher 4 file layout. SQLCipher through rusqlite cannot be built for Windows in the Mac test setup, because its OpenSSL needs `nmake`. This changed the library list of, and the maintainer said. Section 2.
3. Format 2 has 21 tables. Rows use small integer ids. Every usage row has a row id from a device number (local to the file) and a counter. Section 3.
4. The 5 MB per year bar holds only up to about 45 app switches per hour. At 60 per hour the file grows 6.4 MB per year. Section 9.
5. Every 2.x table, column and settings key is listed in section 10: 147 entries, none missing.

Sources (all read on 2026-12-13):
- `[S1]` rusqlite 0.44.0 and libsqlite3-sys 0.41.0: `Cargo.toml` and `libsqlite3-sys/build.rs` on `https://github.com/rusqlite/rusqlite` (master).
- `[S2]` sqlcipher-src crate: README, `Cargo.toml`, crates.io page `https://crates.io/crates/sqlcipher-src`.
- `[S3]` SQLCipher design page `https://www.zetetic.net/sqlcipher/design/`.
- `[S4]` SQLCipher API page `https://www.zetetic.net/sqlcipher/sqlcipher-api/`.
- `[S5]` SQLCipher performance page `https://www.zetetic.net/sqlcipher/performance/`.
- `[S6]` SQLCipher 5 beta note `https://www.zetetic.net/blog/2026/10/22/sqlcipher-5.0.0-beta.1/`; releases and licence at `https://github.com/sqlcipher/sqlcipher`.
- `[S7]` SQLite3 Multiple Ciphers: `https://github.com/utelle/SQLite3MultipleCiphers` (readme, releases) and `https://utelle.github.io/SQLite3MultipleCiphers/` (pages: Overview, SQLCipher cipher, sqleet cipher, SQL pragmas, Temporary files).
- `[S8]` `sqlite3mc-src` crate `https://crates.io/crates/sqlite3mc-src` and its README on GitHub.
- `[S9]` rusqlite pull request 1726 "Added sqlite3mc (bundled) support" `https://github.com/rusqlite/rusqlite/pull/1726`.
- `[S10]` `aws-lc-sqlcipher` crate README `https://crates.io/crates/aws-lc-sqlcipher`.
- `[S11]` `openssl-src` crate: README and `src/lib.rs` on `https://github.com/alexcrichton/openssl-src-rs`.
- `[S12]` SQLite documents on `https://sqlite.org`: `wal.html`, `backup.html`, `stricttables.html`, `fileformat2.html`, `partialindex.html`, `withoutrowid.html`.
- `[S13]` Microsoft Learn: Known Folder IDs `https://learn.microsoft.com/en-us/windows/win32/shell/knownfolderid`; "How packaged desktop apps run on Windows" `https://learn.microsoft.com/en-us/windows/msix/desktop/desktop-to-uwp-behind-the-scenes`; the pages of `TzSpecificLocalTimeToSystemTime` and `GetTimeZoneInformationForYear` under `https://learn.microsoft.com/en-us/windows/win32/api/timezoneapi/`.
- `[S14]` Filesystem Hierarchy Standard 3.0: `https://refspecs.linuxfoundation.org/FHS_3.0/fhs/ch03s13.html` (/opt), `ch05s12.html` (/var/opt), `ch05s08.html` (/var/lib).
- `[S15]` XDG Base Directory Specification `https://specifications.freedesktop.org/basedir/latest/`.
- `[S16]` Apple, File System Programming Guide, "Library directory details" `https://developer.apple.com/library/archive/documentation/FileManagement/Conceptual/FileSystemProgrammingGuide/MacOSXDirectories/MacOSXDirectories.html`.
- `[S17]` sqlite-net source `https://github.com/praeclarum/sqlite-net/blob/master/src/SQLite.cs` (master; the 2.x repo pins sqlite-net-pcl 1.11.285, I did not read that exact tag).
- `[S18]` The 2.x code, read-only, in `digital-wellbeing-app` of the 2.6.0 tag (file names given where used).
- `[S19]` Arch wiki, PulseAudio page `https://wiki.archlinux.org/title/PulseAudio`.
- `[S20]` My own runs today: the SQL of section 3 ran without error in SQLite 3.54.1; the size test of section 9 ran in the same version; the time examples of section 7 were computed with Python's `zoneinfo` (Europe/Berlin, 2026 rules).

## 1. Where things live

### 1.1 The folders

gives one program folder and one data folder per system. I checked each against the rules of that system.

| System | Full install: program | Full install: data | Light version (no admin rights): everything |
|--------|----------------------|--------------------|---------------------------------------------|
| Windows | `C:\Program Files\Pulse` | `C:\ProgramData\Pulse` | `%LocalAppData%\Pulse3` (the first plan text said `%LocalAppData%\Pulse`) |
| macOS | `/Applications/Pulse.app` | `/Library/Application Support/Pulse` | `~/Library/Application Support/Pulse` |
| Linux | `/opt/pulse` | `/var/opt/pulse` (the first plan text said `/var/lib/pulse`) | `$XDG_DATA_HOME/pulse`, which is `~/.local/share/pulse` when the variable is empty |

Checks, one per path:

| Path | What the system's own rule says | Result |
|------|---------------------------------|--------|
| `C:\Program Files\Pulse` | Windows names this folder `FOLDERID_ProgramFiles`; the default path is `%ProgramFiles%` [S13]. Standard users cannot write there (from memory). | Keep. The code must ask Windows for the folder (`SHGetKnownFolderPath`) and never write `C:\` in code, because `%SystemDrive%` can differ [S13]. For a 64-bit program use `FOLDERID_ProgramFilesX64` [S13]. |
| `C:\ProgramData\Pulse` | `FOLDERID_ProgramData`, default `%ProgramData%`, "for data of all users" [S13: display name and path; the purpose is from memory]. A new folder there inherits an access list that lets every user read it and create files (from memory). | Keep the path. The service makes the folder with its own protected access list: full control for SYSTEM and Administrators, nothing inherited, nothing for other users. an earlier step already tests that a session user cannot open the file. |
| `%LocalAppData%\Pulse` (first plan text, light version) | `FOLDERID_LocalAppData`, per user [S13]. But **Pulse 2.x already uses `%LocalAppData%\Pulse` for its own data** (`DatabaseService.cs:22, 44-46`) [S18]. | **Change.** `%LocalAppData%\Pulse3`. Reason: with the plan's name, Pulse 3 would write its file, key and logs into the 2.x folder. That breaks P14 ("unchanged"), makes the check "the old folder has the same hashes" fail, and makes "remove everything" in the uninstaller delete the 2.x data. an earlier step must also print the folder where the 2.x program is installed: Velopack may install into `%LocalAppData%\Pulse` too (unknown). |
| `/Applications/Pulse.app` | Normal place for an app bundle (from memory). | Keep. |
| `/Library/Application Support/Pulse` | `Application Support` is for "app-specific data and support files... that your app creates and manages". Apple says: by convention use a subfolder named after the bundle identifier [S16]. The top-level `/Library` is the folder for all users of the Mac (from memory). | Keep, with a note. The convention is a convention, not a rule. Keep `Pulse`, because the plan wants one folder with the product's name. A bundle identifier name would also work. Decide before the first installer. |
| `~/Library/Application Support/Pulse` | Same page [S16]. | Keep. |
| `/opt/pulse` | `/opt` is "reserved for the installation of add-on application software packages"; static files go in `/opt/<package>` [S14, ch03s13]. | Keep. |
| `/var/lib/pulse` (first plan text) | `/opt` rule: "Package files that are variable (change in normal operation) must be installed in /var/opt." [S14, ch03s13 and ch05s12]. `/var/lib/<name>` is "the location that must be used for all distribution packaging support" [S14, ch05s08]; our `deb` and `rpm` come from our own source, not from the distribution. | **Change.** `/var/opt/pulse`. The other valid pair is program in `/usr/lib/pulse` and data in `/var/lib/pulse`. I prefer `/opt` plus `/var/opt` because the plan already says `/opt`. The systemd setting `StateDirectory=` only makes folders under `/var/lib` (from memory), so the package script makes `/var/opt/pulse` itself. |
| `~/.local/share/pulse` | `$XDG_DATA_HOME` for "user-specific data files"; if it is empty or not set, use `$HOME/.local/share` [S15]. | Keep, but read `$XDG_DATA_HOME` first. XDG says logs and history belong in `$XDG_STATE_HOME` [S15]. P13 says one folder, so logs stay in the data folder (wins; XDG says "should"). The name `pulse` is also the name of PulseAudio's folders `~/.config/pulse` and `/etc/pulse` [S19]. They are in other base folders, so there is no clash, but a person who searches for "pulse" will find both. Decide in stage 3 if the package name needs a longer name. |

The folders are made by the installer (full install) or by the first start (light version). The service is the only writer in both. The light version on Windows sets a protected access list too (current user only), as 2.x does (`DatabaseService.cs:80-114`) [S18]. macOS and Linux: folder mode 0700 and file mode 0600 for the owner. Full install: owner is SYSTEM or root.

The data folder must be on a local disk. SQLite's WAL mode needs shared memory, so it "does not work over a network filesystem" [S12 wal.html]. The store refuses a network path: on Windows a path with `\\` or a drive of type remote; on macOS and Linux a file system of type `nfs`, `smbfs`, `cifs`, `afpfs` or a FUSE network type (from memory, the exact list is for an earlier step).

### 1.2 The Microsoft Store package (light version, Store)

- A packaged desktop app has its writes under the user's `AppData` redirected "to a private per-user, per-app location; but merged at runtime to appear in the real AppData location". The system removes those files when the app is uninstalled [S13, MSIX page]. `data.md` section 1 gives the 2.x path: `%LocalAppData%\Packages\SwarajDhondge.DigitalWellbeingPC_h295br46hdej4\LocalCache\Local\Pulse\` (from the 2.x package README, not read by me).
- So in the Store version the code still asks for `%LocalAppData%\Pulse3` and Windows redirects it. Another program of the same user (a script, a dashboard tool) that reads the real `%LocalAppData%\Pulse3` sees an empty folder. All faces go through the door, so this is fine for Pulse. The door must say it in the "where is my data" answer.
- **The uninstaller choice "keep my data" cannot work for the Store version**: Windows removes the package's data. Stage 2 must offer "back up before you uninstall" there instead. PROPOSED, waits for stage 2 or 5 (the decides there).
- If the Pulse 3 Store listing is an update of the same package, its data folder is the same private folder in which 2.x keeps `digital_wellbeing.db`. The folder is then shared: the new file sits next to the old one. The rule "never change the old data" then means "never change the old files". If the listing is a new package, the old private folder cannot be read at all, and the only way in is the backup zip (section 6.1). This waits for stage 2 or 5: it needs the maintainer's decision before stage 2 ships.

### 1.3 The files in the data folder

Names are fixed here. `pulse3.db` comes. All other names were proposed and the review accepted them.

| File | What it is | Full install: who may read it | Light version: who may read it |
|------|-----------|-------------------------------|--------------------------------|
| `pulse3.db` | The data file (format 2), encrypted. | SYSTEM and Administrators (Windows); root (macOS, Linux). Only the service opens it. | The person, and only the service of that person opens it. |
| `pulse3.db-wal` | The write-ahead log. Holds recent changes. Pages in it are encrypted with the same key [S3 design page, "Write Ahead Log Files"]. | Same as `pulse3.db`. | Same. |
| `pulse3.db-shm` | The shared-memory index of the WAL. It holds page numbers and counters, no row data (from memory). | Same. | Same. |
| `pulse.key` | The key: 8 bytes `PULSEK01`, then 32 random bytes. Written once, before the data file exists, by writing `pulse.key.new`, flushing it, and renaming it. | Same as `pulse3.db`. | Same. |
| `pulse.key.bak` | An identical second copy of the key. Reason: if the key file is damaged or deleted, **everything is unreadable, including the safety copies** (they use the same key). A second copy in the same folder costs nothing in safety, because the first copy is already next to the data. | Same. | Same. |
| `safety/pulse3-YYYY-MM-DD.db` | The daily safety copy of P14 (last 7). Made with SQLite's online backup call. Encrypted with the same key. | Same. | Same. |
| `logs/pulse-YYYY-MM-DD.log` | Logs, 7 days. No app names, sites or times of use (D7). | Same. A person may ask the service for the logs to send them with a crash note (P15). | Same. |
| `safety/before-restore-<ms>.db` | The data from before a restore (section 5.7), the newest 3. Online backup, same key. | Same. | Same. |
| `dashboards/u<user>/` | The own dashboards of one user: `index.json` (the list and the id of the active one) and one `<id>.html` for each. Plain files, written by the service only; a dashboard holds no usage data, only the HTML that the person added. The backup of section 5.7 does not hold them. | Same as `pulse3.db`. | Same. |
| `backup-tmp/`, `restore-tmp/` | Exist only while a backup or a restore runs (section 5.7); removed at the end and at the next start. | Same. | Same. |
| `import-tmp/` | Exists only while an import runs. A private working copy of an old file that has `-wal` or `-journal` files next to it (section 6.2), or an in-progress copy of a very large old file. Removed when the import ends. | Same. | Same. |

What is not in the data folder:
- The settings. They are inside the data file (P13).
- Any temporary file. SQLite keeps temporary data in memory (`temp_store = MEMORY`, section 2.5). The only plain copies of old data are the short-lived working copy in `import-tmp/` (section 6.2) and the undo copy that the way-back command puts in the old folder (section 8).
- The door. The pipe or socket lives where the system wants runtime objects (fixes the name). It is not a file that stays.
- Backup zips and exports. The person chooses the folder.

A lock file is not needed. One service per PC (system mode) or one per person (user mode) starts only if it can open the door address, and SQLite's own file locks stop a second writer.

The uninstall test of P13 ("after install, one hour of use and uninstall, no Pulse file exists outside these places") stays as the plan says.

## 2. The lock

### 2.1 What the design asks for

From P12 and P13:
1. Fewest moving parts, and the fewest outside security updates, for one maintainer. "No second large library with its own security updates, if such a choice exists."
2. Works on Windows, macOS and Linux, and builds in the test test machines (R8: Windows programs are built in a macOS test machine with `cargo xwin`).
3. A raw 256-bit key, no password step.
4. WAL mode, and SQLite's online backup.
5. File size and speed cost, if published.
6. Used through rusqlite (lists rusqlite).

### 2.2 The options

| | A. SQLCipher through rusqlite `bundled-sqlcipher` | B. SQLCipher with a custom crypto provider (libtomcrypt or AWS-LC) | C. SQLite3 Multiple Ciphers, built by Pulse | D. Others |
|--|--|--|--|--|
| What crypto it brings | SQLCipher uses the crypto of the system: OpenSSL libcrypto, or Apple CommonCrypto, or libtomcrypt [S3]. The rusqlite feature links OpenSSL (or LibreSSL) or macOS CommonCrypto [S10, S1 build.rs]. On Windows that means OpenSSL: either from a folder named by `OPENSSL_DIR`, or built from source with the feature `bundled-sqlcipher-vendored-openssl` [S1 build.rs]. | The provider hook exists: `-DSQLCIPHER_CRYPTO_CUSTOM=<function>` in `LIBSQLITE3_FLAGS` makes libsqlite3-sys skip OpenSSL and CommonCrypto [S1 build.rs]. `sqlcipher-src` carries libtomcrypt as C source, but only builds it for wasm [S2]. A provider would be new code of ours. The crate `aws-lc-sqlcipher` (AWS-LC provider) is 2 days old, from a third person, with 62 downloads [S10 and crates.io]. | None. The ciphers are inside one C file (code from libsodium, libaegis, ascon-c, Argon2, BearSSL, miniz and its own AES) [S7 readme]. | SEE: closed source and paid (from memory). Turso: a Rust rewrite of SQLite with its own encryption; not usable through rusqlite and young (from memory). Encrypting in the application: loses SQL on the data. All three are out. |
| Licence | SQLCipher BSD-3-Clause [S6]. The notice must be reproduced in the documentation of a binary (text of the licence [S6]). OpenSSL 3: Apache-2.0 (from memory). | SQLCipher BSD-3; libtomcrypt public domain or WTFPL [S2]. | MIT; the third-party parts keep their own notices [S7]. The crate metadata says `MIT AND CC0-1.0 AND Unlicense AND (CC0-1.0 OR Apache-2.0)` [S8]. |
| Builds in a macOS test machine for Windows | **No.** For a Windows target the OpenSSL source build runs `perl./Configure VC-WIN64A` and then looks for `nmake.exe` through the MSVC registry [S11 `src/lib.rs`, lines 648-657]. `cargo xwin` has no `nmake`. A prebuilt OpenSSL folder (`OPENSSL_DIR`) would have to come from a Windows host, as a binary that we keep. On Windows the build also needs Perl, and NASM for assembly [S11 README]. | Plain C. Should build. Unproven. | Plain C, one file. Should build. Unproven. |
| rusqlite support | Built in. | Built in for the hook, but the provider is ours. | Not supported. The rusqlite maintainers said they will not bundle SQLite forks. They said to "link to your own SQLite fork" [S9]. libsqlite3-sys can link a library that we build, when `SQLITE3_LIB_DIR`, `SQLITE3_INCLUDE_DIR` and `SQLITE3_STATIC` are set [S1 build.rs]. No fork of rusqlite is needed. |
| Raw 256-bit key | `PRAGMA key = "x'<64 hex>'"` is used directly, with no key derivation [S4]. | Same. | The same notation is accepted for the `sqlcipher` and `chacha20` ciphers [S7 pragmas page]. |
| WAL | Pages in the WAL are encrypted with the database key [S3]. | Same. | Supported. The project's fuzz tests include `journal_mode=WAL` [S8]. Unproven by me. |
| Online backup | Works between databases with the same settings (from memory). | Same. | The project's fuzz tests include the `sqlite3_backup_*` calls [S8]. Unproven by me. |
| Cost in size and speed | Per page: 16 byte IV and 64 byte HMAC, 80 bytes of 4096, about 2 % (from memory; the design page names the IV and the HMAC but gives no number [S3]). Zetetic: "as little as 5-15% overhead" [S5]. | Same file, same cost. | In the `sqlcipher` cipher: the same 80 bytes [S7: "16, 48 or 80 reserved bytes"]. In the `chacha20` cipher: 32 bytes per page [S7]. No speed numbers read. |
| Moving parts for one maintainer | SQLCipher releases (4.20 on 2026-10-27, 4.21 on 2026-12-01, and a 5.0.0 release candidate on 2026-12-01 [S6]); the `sqlcipher-src` crate (one person; libsqlite3-sys pins it to `=421.0.0` [S1, S2]); OpenSSL on Windows and Linux; Perl, NASM, nmake for the Windows build. | SQLCipher, `sqlcipher-src`, libtomcrypt (last release 1.18.2, 2018, from the version string [S2]), and our provider code. | One source file with a pinned version and SHA-256, one build script (a C compile), three environment variables. Releases: 2.6.1 (2026-10-12), 2.7.0 (11-13), 2.7.1 (11-15), 2.8.0 (12-10). One maintainer. [S7] |
| Known problems | OpenSSL CVEs mostly concern TLS and certificates, not AES, HMAC and random numbers (from memory). | New, untested code of ours. | A security fix in 2.8.0: "symbol collision of the ChaCha20/Poly1305 code with libsodium when linked statically", versions 2.6.0 to 2.7.1 [S7]. Pulse links no libsodium, so it is not affected. `sqlite3mc-src` was at 2.7.1 on 2026-11-19 [S8]; Pulse pins its own file, not the crate. The 2.8.0 feature "SQLCipher 5" is marked "DO NOT USE FOR PRODUCTION" [S7]; Pulse does not use it. |

### 2.3 The recommendation

**Use SQLite3 Multiple Ciphers (option C), built by Pulse from the unchanged source file, linked into rusqlite, with the cipher `sqlcipher` and default parameters.** The maintainer said.

Why:
1. It is the only option that brings no second crypto library and builds as plain C in every test setup. It meets the P12 rule: "no second large library, if such a choice exists". Option A fails the build rule of R8 on Windows, and brings OpenSSL (Windows, Linux) and Perl, NASM and nmake. Option B means we write and keep the crypto glue.
2. The `sqlcipher` cipher writes the SQLCipher 4 file layout: AES-256-CBC, HMAC-SHA512 per page, a 16 byte salt at the start of the file, 4096 byte pages [S7 SQLCipher page, S3]. If SQLite3 Multiple Ciphers is ever abandoned, the same file opens with SQLCipher itself. The lock-in is one library, not one file format. This is the way out for one maintainer. Unproven: the test in 2.4 (U2).
3. No change of the data format or of the lock's promise. P4 asked for "SQLCipher, a random 256-bit key used directly". This is the SQLCipher format with that key.
4. Updates are one file: the monthly batch (P12) swaps the source file, runs the test machines, and writes one line. No daily noise.

Cost:
- The library list of plan section 10 said "rusqlite with SQLCipher". Option C replaces SQLCipher with another library. Rule D9 says that needs the, and he gave it on 2026-12-13. Fallback, if an earlier step or an earlier step shows that option C fails: option A for macOS and Linux, and for Windows an OpenSSL folder (`OPENSSL_DIR`) made once on a Windows host and kept in the repo as a checked binary. The build script links it as a dynamic library (`libcrypto`) [S1 build.rs], so a DLL would ship too. I do not like that fallback.
- Our own build step. About one `cc` call per target. Pin the file by version and SHA-256. The compile flags come from the project's install page (`https://utelle.github.io/SQLite3MultipleCiphers/the project notes`), which I did not read. an earlier step records them.
- A single maintainer upstream, with 4 releases in 2 months.

### 2.4 What stays unproven

| # | Unproven | How it is shown | If it fails |
|---|----------|----------------|-------------|
| U1 | SQLite3 Multiple Ciphers 2.8.0 builds as a static library for `x86_64-pc-windows-msvc` (cargo-xwin in a macOS test machine), macOS arm64 and x86_64, and Linux, and rusqlite 0.44 links it with `SQLITE3_STATIC=1`. | Add to: build the small service for both test machines with this link mode. | Option B, or option A with a prebuilt OpenSSL. Maintainer decides. |
| U2 | A file written by Pulse opens with the real SQLCipher 4.x program (the way out). | an earlier step test on a test machine that has the `sqlcipher` tool: open with the raw key and read a table. | Then the `sqlcipher` cipher is not the SQLCipher layout: change to `chacha20` (smaller, 32 bytes per page) and drop the way out; tell the. |
| U3 | `PRAGMA cipher = 'sqlcipher'` followed by `PRAGMA key = "x'...'"` gives raw-key mode with no key derivation. | an earlier step: open time of a new file is under 50 ms (a guess for the bar); a wrong key is refused. | Use `PRAGMA hexkey`. |
| U4 | SQLite's backup call works between two keyed files (daily safety copy), and from a keyed live file under WAL while the writer commits. | an earlier step test. | Use `VACUUM INTO` with an attached keyed target (from memory), or stop writes for the copy. |
| U5 | The size cost (about 2 %) and speed cost on the three systems. | an earlier step: the synthetic year (section 9) and the an earlier step budgets. | Report to the maintainer. |
| U6 | No plain text reaches disk: not in the file, the WAL, or temp files. SQLite3 Multiple Ciphers encrypts temp files too since 2.6.0 [S7]; Pulse also sets `temp_store = MEMORY`. | an earlier step: write a known string, search `pulse3.db`, `-wal` and the folder. The an earlier step test "open with plain SQLite must fail" stays. | Block the release. |
| U7 | A file made on one system opens on another (a backup of the folder opens on any PC, P13). | an earlier step on Mac and Windows test machines: make on one, open on the other. | Block the release. |
| U8 | The key bytes from the system's random source (`/dev/urandom` through the standard library on macOS and Linux, `BCryptGenRandom` through `windows-sys` on Windows) are good on all three systems (section 2.6). | an earlier step test: two new files get two different keys; the key file has 40 bytes. | None needed: neither call needs a new library. |

### 2.5 The exact open settings

Every connection runs these statements in this order. `PRAGMA cipher` and `PRAGMA key` must come before anything else [S7, S4].

```
-- 1. choose the cipher, then the key (64 hex digits from pulse.key; never log it)
PRAGMA cipher = 'sqlcipher';
PRAGMA key = "x'0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef'";

-- 2. prove the key fits. A wrong key or a plain file fails here with
--    "file is not a database" (SQLCipher prints "file is encrypted or is not a database") [S3]
SELECT count(*) FROM sqlite_master;

-- 3. only when the file is new (before the first table)
PRAGMA page_size = 4096;
PRAGMA journal_mode = WAL;          -- the mode is kept in the file; the answer must be 'wal'

-- 4. every connection
PRAGMA synchronous = NORMAL;        -- WAL: a power cut can lose the last commits, never corrupt the file
PRAGMA temp_store = MEMORY;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;
PRAGMA journal_size_limit = 4194304;  -- the WAL file goes back to 4 MB after a checkpoint
PRAGMA wal_autocheckpoint = 1000;     -- the SQLite default, written down so it is not a surprise
```

Notes:
- Key text: the key is held as 32 bytes. The 64-digit text is built for the call and overwritten after it. Unproven that the compiler keeps the overwrite.
- Version check, after step 2: read `PRAGMA user_version`. 0 on a new file: create all tables of section 3 in one transaction, then set `user_version = 2` as the last statement. 2: open. A higher number: do not write, do not change, say so plainly. A number of 1 is not a Pulse 3 file.
- Connections: one writer connection, owned by one thread of the service. Up to 4 read connections for the door. All use the same statements. In WAL mode the readers do not block the writer [S12 wal.html].
- Not used: `locking_mode = EXCLUSIVE` (it would block the read connections and the safety copy; the extra protection is small because the file is encrypted), `secure_delete` (pages are encrypted, and deletes run `VACUUM` as 2.x does, section 5), `cipher_memory_security` (off by default; costs speed).
- If SQLCipher is used instead (fallback): add `PRAGMA cipher_compatibility = 4;` after the key. SQLCipher 5 changes the defaults (AES-256-GCM, 8192 byte pages) and "is NOT COMPATIBLE with SQLCipher 4 and earlier by default" [S6]. Pinning the compatibility level stops a library update from changing the file.
- Shutdown: `PRAGMA wal_checkpoint(TRUNCATE)`, then close. The next start sets `meta.running`.
- After an unclean stop (`meta.running = 1` at start): run `PRAGMA quick_check` once before use. If it fails, go to the P14 chain: safety copy, then rebuild from the 2.x folder. A lost key is different: see 2.6.

### 2.6 The key file

- `pulse.key` is 40 bytes: the 8 ASCII bytes `PULSEK01`, then 32 key bytes. `pulse.key.bak` is an identical copy.
- Made once, when no `pulse3.db` exists: 32 key bytes from the system's own random source. On macOS and Linux the code reads `/dev/urandom` through the standard library. On Windows it calls `BCryptGenRandom` through `windows-sys`, which is on the approved list. Neither needs a new library (the review rejected the earlier idea of `randomblob` and of the `getrandom` crate).
- Write `pulse.key.new`, flush it to disk, rename it to `pulse.key`, then do the same for the copy. Then make the data file.
- If the data file exists and both key files are missing or wrong: Pulse cannot open anything. The safety copies are encrypted with the same key, so they cannot be opened either. Pulse says so, and builds a new file from the 2.x folder (P14). The signal: the service does not exit. It keeps the door and answers `hello`, `status.get` (with `state` `key_lost`), `events.subscribe` and `service.stop`; every other call answers `data_not_ready`. It writes nothing to the data folder and tracks nothing. The screen shows the "key file lost" state from this answer. Days tracked only in Pulse 3 are lost, and the delete records of the safety copies are lost too, so days that were deleted may come back from the 2.x folder (6.8). P14's chain "safety copy first" only helps when the data file is damaged and the key is fine. The product text for this case waits for stage 2 or 5 (the decides it finding 6). PROPOSED, waits for stage 2 or 5. Plan note in section 12.
- Never rotate the key in stage 1. A later "set a password" option (P13) changes the key with `PRAGMA rekey`; the plan keeps that for later.

### 2.7 What the lock does and does not protect against

In the words of P13: the lock "stops a person from opening or editing the file with a normal database tool. It cannot get lost, and a backup is a plain copy of the folder that opens on any PC. Honest limit: it stops casual looking, not a skilled person, because the code is open. In the full install the real protection is the system-owned folder."

What that means in detail:
- It stops: a person who finds `pulse3.db` and opens it in a database program or a text editor, or edits a total. A copy of the data file alone (for example in a cloud backup that holds only the file) is unreadable without the key file. A byte changed in the file without the key is found, because every page has a check value (HMAC) [S3].
- It does not stop: a person who copies the data file and `pulse.key` together. A person who can read the program (it is open) and the key file. An administrator or root, who can read the folder and the memory of the service. Malware that runs as SYSTEM or root. A person with the key can change a page and make the check value right again.
- In user mode the folder belongs to the person, so the person can read the key. The lock then stops only casual looking and accidents. Real protection needs the full install (stage 5).
- The key is not secret from the folder. The lock is not a safe. Product texts must not call it "secure storage". They say "locked so that normal tools cannot open it".

## 3. Format 2, table by table

### 3.1 Conventions

- The SQL of this section ran without error in SQLite 3.54.1 [S20]. Appendix A holds the full SQL, made from the same list as the tables below, so the two cannot differ. Column names are proposed here and fixed by the.
- All tables are `STRICT` (SQLite 3.37.0 and later [S12]). The types are `INTEGER`, `REAL`, `TEXT`, `BLOB`, and `ANY` for a setting value.
- Most tables are `WITHOUT ROWID`, so the key columns are the table [S12]. Rows that are read in time order are close together in the file.
- Times are UTC ms. Durations are ms. A local day is a whole number: days since 1970-01-01 of the local calendar date (2026-12-12 is 20799; 2026-12-13 is 20800). An offset is minutes that local time is ahead of UTC.
- A flag is a bit in an integer. "Bit 1" means value 1, "bit 2" value 2, "bit 3" value 4, and so on.
- Foreign keys are on (`PRAGMA foreign_keys = ON`). A row of a small table is deleted only when nothing points to it (section 5.6).
- Text is UTF-8 and is stored as the system gives it. Names of apps and sites are kept exactly, except `app.key`, which is lower case.
- Small integer ids (`user.id`, `device.dev`, `app.id`, `site.id`, `audio_device.id`) are local to the file. They are never sent to another PC. Linking (stage 6) maps them by `user.uuid`, `device.uuid`, `app.key`, `site.host` and the audio device name and type. A row that comes in from another PC gets the local `dev` of its device on arrival.

### 3.2 The row id: how it is formed and how big it is

A usage row has no single id column. Its id is the pair `(dev, seq)`, which is also its primary key.
- `dev` is the **device number**: a small integer, **local to the file**, like `app.id`. This PC is `dev` 1 in a new file. A PC that links later gets the next free number in this file when its first row arrives. `device.dev` holds it. The global name of a device is `device.uuid` (16 random bytes), which never changes. `dev` is never sent to another PC: the sender names the device by its uuid and the receiver gives the incoming rows its own local `dev` on arrival. So two PCs can never clash, and no PC ever renumbers its keys. A row that another PC already holds, or a tombstone that a third PC holds, keeps its meaning.
- `seq` is the **counter**: an integer from 1 to 1,099,511,627,775 (40 bits). One counter serves all five usage tables and the tombstone table of this PC, so `(dev, seq)` is also unique across tables. It starts at 1 and is never used twice, not even after "delete all". `meta.seq_next` keeps the first number not yet handed out. The service reserves 64 numbers at a time and writes the new high mark before it uses them. After a crash it starts from the stored mark. A crash may skip numbers; it never repeats one. A row from another PC keeps its own `seq`; it is unique together with the local `dev` of its device.
- Size in the file: `dev` is 1 byte (a small number) and `seq` is 3 bytes until the counter passes 8,388,607, then 4 bytes (SQLite integer sizes: 1, 2, 3, 4, 6 or 8 bytes by value [S12 fileformat2.html]). At 400 rows a day the counter passes that after 57 years. The size estimate of section 9 was measured with a 3-byte `dev`, so the real rows are about 2 bytes smaller; it is not measured again (measures).
- One JSON form, in this document and in `spec/door.md`: the text `"<dev>:<seq>"`, for example `"1:41"`. JSON numbers lose digits above 2^53, so it is text. The form is local to the file: it names a row in this PC's file only. The name of a row across PCs is the device uuid plus `seq`.
- Why a counter per device and not one counter for all: there is no server to hand out numbers (F13, F14), and two PCs that link later must not need to agree on one.
- The "device id" of the card is the `dev` column in each row. Other rows point to a PC by `dev` (1 byte).
- Config rows (`setting`, `app_limit`, `app_category`) are not rows of this kind. Their key is natural (person plus name), and they carry `changed_ms` and `changed_dev` for "last change wins".

### 3.3 The flags of a usage row

One bit field with the same meaning in `app_use`, `screen_seg`, `web_use`, `sound_use` and `focus_session`. Values of the bits:

| Value | Name | Meaning |
|-------|------|---------|
| 1 | OPEN | The row is not closed yet. `end_ms` is the last-seen time. At most one open row per person per table (a partial unique index). |
| 2 | CRASH | The row was closed after a crash or a kill, at its last-seen time (section 4.3). |
| 4 | CLOCK | The row was closed because the clock jumped, the zone changed, or the offset changed (section 4.5). |
| 8 | IMPORTED | The row came from an import. `pulse export --for-pulse-2` never writes these back (section 8). |
| 16 | OFFSET_ASSUMED | The local offset was computed from the PC's zone rules today, because the old file stores no zone (section 7). Set on every row of a 2.x import. |
| 32 | FOLD | The old local time happened twice (clocks went back). The importer picked one of the two (section 7.5). |
| 64 | GAP | The old local time never happened (clocks jumped forward). The importer moved it forward (section 7.6). |
| 128 | SPAN | An old row that crosses local midnight or a clock change. It is kept as 2.x counted it (section 4.4). |
| 256 | TRACKING_OFF | The service wrote this `app_use` row while no helper was heard for more than 60 s and the session was active. The time counts as use of an app with a Block limit; Pulse did not see what was in front (door E.5, the P2 rule). |

Typical values: a row tracked by Pulse 3 is 0. A row of a 2.x import is 24 (8 + 16). SQLite stores the integers 0 and 1 in no bytes at all [S12 fileformat2.html, serial types 8 and 9], so a plain row costs nothing for flags.

### 3.4 The tables

There are 21 tables. Groups: file facts (`meta`), small tables (`user`, `device`, `app`, `site`, `audio_device`), usage rows (`app_use`, `screen_seg`, `web_use`, `sound_use`, `focus_session`), daily totals (`day_total`, `day_app`, `day_site`), delete records (`tombstone`), configuration (`setting`, `app_category`, `app_limit`), later (`outbox`), import (`quarantine`, `import_log`).

#### `meta`

**One row means:** One fact about this file or this PC.

| Column | Type | Meaning |
|--------|------|---------|
| `key` | TEXT, not null | Fact name. Names in use: created_ms, seq_next, running, last_copy_day, last_copy_ms, app_version. A new file has last_copy_ms 0. The format number is `PRAGMA user_version` only, and this PC is the `device` row with flag 1 only (a value is stored once). |
| `value` | ANY, not null | The fact. created_ms = time the file was made. seq_next = first counter value not yet handed out (section 3.2). running = 1 while the service runs, 0 after a clean stop. last_copy_day = local day of the last daily safety copy. last_copy_ms = the UTC time of that copy (door `settings.get` `last_safety_copy`); 0 after "forget today" removed the copy of today; a file from before this key has no row, which reads as "no time known" until the next copy. A new key of `meta` needs no migration: `user_version` stays 2. app_version = Pulse version that last wrote the file. |

**Key:** primary key `key`. No other index.

**Example:** key `seq_next`, value 42: the next row of this PC gets counter 42.

#### `user`

**One row means:** One person who uses this PC (one Pulse user).

| Column | Type | Meaning |
|--------|------|---------|
| `id` | INTEGER, not null | Small number, local to this file, from 1. Other rows point to it. Primary key. |
| `uuid` | BLOB, not null | The Pulse id: 16 random bytes (UUID version 4). Unique. This is the identity that linking uses later. |
| `sys_kind` | INTEGER, not null | 1 = Windows SID text, 2 = macOS uid plus user name, 3 = Linux uid plus user name. |
| `sys_id` | TEXT | The stable system id of the user: SID text such as `S-1-5-21-...` (Windows), or the uid, a colon and the user name such as `501:anna` (macOS) or `1000:anna` (Linux). A bare uid is never used, because a uid can be given to a new user later, who would then get the data of the old one. This table is the only place in the file that holds it. NULL after Pulse learns that the system user is gone. Unique. |
| `created_ms` | INTEGER, not null | Time the row was made. |
| `flags` | INTEGER, not null, default 0 | Bit 1 = the system user no longer exists. |

**Key:** primary key `id`. Unique: `uuid`, `sys_id`. No other index.

**Example:** id 1, uuid `c0a8...`, sys_kind 1, sys_id `S-1-5-21-111-222-333-1001`: the person who signs in as that Windows user.

#### `device`

**One row means:** One PC. This PC for sure. Other PCs only after linking (stage 6).

| Column | Type | Meaning |
|--------|------|---------|
| `dev` | INTEGER, not null | Device number, local to this file, from 1. This PC is 1 in a new file. It is part of every row id (section 3.2) and it is never sent to another PC. Primary key. |
| `uuid` | BLOB, not null | 16 random bytes. Unique. The global name of the device; it never changes. Linking maps rows by it (section 3.2). |
| `label` | TEXT | A name the person gave. NULL means the screens say "this PC". Pulse never stores the host name by itself. |
| `os` | INTEGER, not null | 1 = Windows, 2 = macOS, 3 = Linux. |
| `created_ms` | INTEGER, not null | Time the row was made. |
| `flags` | INTEGER, not null, default 0 | Bit 1 = this PC (exactly one row has it; this is the only place that says which PC this is). Bit 2 = an earlier file of this same PC (a user-mode file that was imported, section 6.7). |

**Key:** primary key `dev`. Unique: `uuid`. No other index.

**Example:** dev 1, os 1, flags 1: this Windows PC.

#### `app`

**One row means:** One application, as 2.x groups them: one normalized key.

| Column | Type | Meaning |
|--------|------|---------|
| `id` | INTEGER, not null | Small number, local to this file, from 1. Primary key. |
| `key` | TEXT, not null | The key that 2.x computes with `AppIdentity.NormalizeKey(path, name)`: take the path, or the name if the path is blank; cut to the part after the last `\` or `/`; cut at the last `.` when it is not at position 0; trim; lower case with the invariant culture. Empty key is allowed (2.x keeps such rows but hides them from the reports). Unique. |
| `name` | TEXT, not null | Display name. For an app that was tracked by Pulse 3 it is the name that the helper read from the program file at the time of use. The name of the first sighting with a path stays. A row that has no path yet (made by a limit or a category, or an elevated program) takes the name of the first sighting with a path. |
| `path` | TEXT, not null, default '' | Last program path seen for this key. Empty when unknown (elevated programs). Used to read the display name and the icon. |
| `flags` | INTEGER, not null, default 0 | Bit 1 = `name` is still the raw 2.x process name. |

**Key:** primary key `id`. Unique: `key`. No other index.

**Example:** id 3, key `chrome`, name `Google Chrome`, path `C:\Program Files\Google\Chrome\Application\chrome.exe`.

#### `site`

**One row means:** One website host name (never a full address).

| Column | Type | Meaning |
|--------|------|---------|
| `id` | INTEGER, not null | Small number, local to this file. Primary key. |
| `host` | TEXT, not null | Host name reduced as 2.x does (`youtube.com`, no path, no query). Unique. |

**Key:** primary key `id`. Unique: `host`. No other index.

**Example:** id 7, host `github.com`.

#### `audio_device`

**One row means:** One sound output device that was used.

| Column | Type | Meaning |
|--------|------|---------|
| `id` | INTEGER, not null | Small number, local to this file. Primary key. |
| `name` | TEXT, not null | Friendly name from the system, such as `Sony WH-1000XM4`. |
| `type` | INTEGER, not null | 0 = unknown, 1 = Headphones, 2 = Earphones, 3 = Headsets, 4 = Speakers. Same four names as 2.x. |

**Key:** primary key `id`. Unique: `name, type`. No other index.

**Example:** id 2, name `Sony WH-1000XM4`, type 1.

#### `app_use`

**One row means:** One stretch in which one application was the front application. (2.x: AppUsageSession.)

| Column | Type | Meaning |
|--------|------|---------|
| `dev` | INTEGER, not null | Local device number of the PC that tracked the row. First half of the row id. |
| `seq` | INTEGER, not null | Counter value. Second half of the row id (section 3.2). |
| `user_id` | INTEGER, not null | The person. Points to `user.id`. |
| `app_id` | INTEGER, not null | The application. Points to `app.id`. |
| `day` | INTEGER, not null | Local day number of the start (days since 1970-01-01 of the local calendar date). A row never changes its day. |
| `start_ms` | INTEGER, not null | Start, UTC milliseconds since 1970-01-01. |
| `end_ms` | INTEGER, not null | End, UTC milliseconds. While the row is open it holds the last-seen time (section 4.2). |
| `off_min` | INTEGER, not null | Minutes that local time is ahead of UTC at the start (+60 for Berlin in winter, -300 for New York in winter). The whole row uses this one offset. |
| `flags` | INTEGER, not null, default 0 | Bit field, same for every usage table (section 3.3). |

**Key:** primary key `(dev, seq)`. Indexes: `unique index app_use_open` on `app_use(user_id) WHERE flags & 1 = 1`. Check: `end_ms >= start_ms AND end_ms - start_ms <= 86400000`.

**Example:** Row (1, 41): person 1, app 3 (Chrome), day 20799 (2026-12-12), start 1797062400000 (08:00:00 UTC), end 1797062700000 (08:05:00 UTC), offset +60, flags 0. Meaning: Chrome was in front from 09:00 to 09:05 local time in Berlin.

#### `screen_seg`

**One row means:** One stretch of active screen time: from the first input after a break until idle, lock, sleep or sign-out. (2.x: ScreenTimeSession, but without the 30 s minimum.)

| Column | Type | Meaning |
|--------|------|---------|
| `dev` | INTEGER, not null | Local device number of the PC that tracked the row. First half of the row id. |
| `seq` | INTEGER, not null | Counter value. Second half of the row id (section 3.2). |
| `user_id` | INTEGER, not null | The person. Points to `user.id`. |
| `day` | INTEGER, not null | Local day number of the start (days since 1970-01-01 of the local calendar date). A row never changes its day. |
| `start_ms` | INTEGER, not null | Start, UTC milliseconds since 1970-01-01. |
| `end_ms` | INTEGER, not null | End, UTC milliseconds. While the row is open it holds the last-seen time (section 4.2). |
| `off_min` | INTEGER, not null | Minutes that local time is ahead of UTC at the start (+60 for Berlin in winter, -300 for New York in winter). The whole row uses this one offset. |
| `flags` | INTEGER, not null, default 0 | Bit field, same for every usage table (section 3.3). |

**Key:** primary key `(dev, seq)`. Indexes: `unique index screen_seg_open` on `screen_seg(user_id) WHERE flags & 1 = 1`. Check: `end_ms >= start_ms AND end_ms - start_ms <= 86400000`.

**Example:** Row (1, 40): person 1, day 20799, start 07:55:00 UTC, end 08:25:00 UTC, offset +60: the person worked from 08:55 to 09:25 local time.

#### `web_use`

**One row means:** One stretch on one website in a foreground browser. Written only when website tracking is on. (2.x: WebsiteUsageSession.)

| Column | Type | Meaning |
|--------|------|---------|
| `dev` | INTEGER, not null | Local device number of the PC that tracked the row. First half of the row id. |
| `seq` | INTEGER, not null | Counter value. Second half of the row id (section 3.2). |
| `user_id` | INTEGER, not null | The person. Points to `user.id`. |
| `app_id` | INTEGER, not null | The browser. Points to `app.id`. |
| `site_id` | INTEGER, not null | The site. Points to `site.id`. |
| `day` | INTEGER, not null | Local day number of the start (days since 1970-01-01 of the local calendar date). A row never changes its day. |
| `start_ms` | INTEGER, not null | Start, UTC milliseconds since 1970-01-01. |
| `end_ms` | INTEGER, not null | End, UTC milliseconds. While the row is open it holds the last-seen time (section 4.2). |
| `off_min` | INTEGER, not null | Minutes that local time is ahead of UTC at the start (+60 for Berlin in winter, -300 for New York in winter). The whole row uses this one offset. |
| `flags` | INTEGER, not null, default 0 | Bit field, same for every usage table (section 3.3). |

**Key:** primary key `(dev, seq)`. Indexes: `unique index web_use_open` on `web_use(user_id) WHERE flags & 1 = 1`. Check: `end_ms >= start_ms AND end_ms - start_ms <= 86400000`.

**Example:** Row (1, 52): person 1, browser app 8 (msedge), site 7 (github.com), day 20799, 10:00 to 10:12 local time.

#### `sound_use`

**One row means:** One listening session on one output device. (2.x: SoundUsageSession.)

| Column | Type | Meaning |
|--------|------|---------|
| `dev` | INTEGER, not null | Local device number of the PC that tracked the row. First half of the row id. |
| `seq` | INTEGER, not null | Counter value. Second half of the row id (section 3.2). |
| `user_id` | INTEGER, not null | The person. Points to `user.id`. |
| `audio_id` | INTEGER, not null | The output device. Points to `audio_device.id`. |
| `day` | INTEGER, not null | Local day number of the start (days since 1970-01-01 of the local calendar date). A row never changes its day. |
| `start_ms` | INTEGER, not null | Start, UTC milliseconds since 1970-01-01. |
| `end_ms` | INTEGER, not null | End, UTC milliseconds. While the row is open it holds the last-seen time (section 4.2). |
| `off_min` | INTEGER, not null | Minutes that local time is ahead of UTC at the start (+60 for Berlin in winter, -300 for New York in winter). The whole row uses this one offset. |
| `flags` | INTEGER, not null, default 0 | Bit field, same for every usage table (section 3.3). |
| `avg_vol` | REAL, not null | Average volume, 0.0 to 1.0, weighted by duration. Same number as 2.x `AvgVolume`. |
| `max_spl` | REAL, not null | Highest estimated level in dB. Same number as 2.x `EstimatedMaxSPL`. |
| `listen_ms` | INTEGER, not null | Time in which sound really played (peak above 0.01). 2.x `ActualListeningDuration`. |
| `harm_ms` | INTEGER, not null | Time above the harmful line. 2.x `HarmfulDuration`. |
| `was_harmful` | INTEGER, not null | 1 when any part was above the line. |

**Key:** primary key `(dev, seq)`. Indexes: `unique index sound_use_open` on `sound_use(user_id) WHERE flags & 1 = 1`. Check: `end_ms >= start_ms AND end_ms - start_ms <= 86400000`.

**Example:** Row (1, 44): person 1, device 2, day 20799, 19:00 to 20:00 UTC, listen_ms 1,200,000 (20 min), harm_ms 300,000 (5 min), was_harmful 1.

#### `focus_session`

**One row means:** One focus session. (2.x: FocusSession.)

| Column | Type | Meaning |
|--------|------|---------|
| `dev` | INTEGER, not null | Local device number of the PC that tracked the row. First half of the row id. |
| `seq` | INTEGER, not null | Counter value. Second half of the row id (section 3.2). |
| `user_id` | INTEGER, not null | The person. Points to `user.id`. |
| `day` | INTEGER, not null | Local day number of the start (days since 1970-01-01 of the local calendar date). A row never changes its day. |
| `start_ms` | INTEGER, not null | Start, UTC milliseconds since 1970-01-01. |
| `end_ms` | INTEGER, not null | End, UTC milliseconds. While the row is open it holds the last-seen time (section 4.2). |
| `off_min` | INTEGER, not null | Minutes that local time is ahead of UTC at the start (+60 for Berlin in winter, -300 for New York in winter). The whole row uses this one offset. |
| `flags` | INTEGER, not null, default 0 | Bit field, same for every usage table (section 3.3). |
| `planned_min` | INTEGER, not null | Planned length in minutes. |
| `level` | INTEGER, not null | 0 = Warn, 1 = Block, 2 = Hide (the 2.x values). |
| `completed` | INTEGER, not null | 1 when the session ran to its end or was ended as done. |
| `warnings` | INTEGER, not null | Number of distraction warnings. |
| `overrides` | INTEGER, not null | Number of times the person overrode a block. |

**Key:** primary key `(dev, seq)`. Indexes: `unique index focus_open` on `focus_session(user_id) WHERE flags & 1 = 1`. Check: `end_ms >= start_ms`.

**Example:** Row (1, 47): person 1, day 20799, 13:00 to 13:25 UTC, planned 25, level 0, completed 1, 2 warnings, 1 override.

#### `day_total`

**One row means:** The ready totals of one person for one local day, tracked by one PC.

| Column | Type | Meaning |
|--------|------|---------|
| `user_id` | INTEGER, not null | The person. |
| `day` | INTEGER, not null | Local day number. |
| `dev` | INTEGER, not null | The PC that tracked these rows (local device number). Stage 1 writes only the `dev` of this PC. A row that comes in from another PC (stage 6) is a row of its own, so a minute that is active on two PCs is not added twice: the screen total across PCs is computed in stage 6 from the union of the `screen_seg` intervals, and never by adding the `dev` rows. |
| `screen_ms` | INTEGER, not null, default 0 | Screen time of the day in ms. This is what every face shows. It is `imp_ms` plus the sum of the `screen_seg` rows of the day that Pulse 3 tracked itself (flag IMPORTED clear). Imported segments are not added again, because `imp_ms` already holds their time. |
| `imp_ms` | INTEGER, not null, default 0 | The part of `screen_ms` that came from a 2.x `ScreenTimePeriod` row (2.x counts seconds with no segments behind them). 0 for days that Pulse 3 tracked alone. |
| `segs` | INTEGER, not null, default 0 | Number of `screen_seg` rows of the day, imported rows included (the session count). |
| `app_ms` | INTEGER, not null, default 0 | Sum of all `app_use` rows of the day. It is not the screen time (as in 2.x). |
| `web_ms` | INTEGER, not null, default 0 | Sum of all `web_use` rows of the day. |
| `listen_ms` | INTEGER, not null, default 0 | Sum of `sound_use.listen_ms` of the day. |
| `harm_ms` | INTEGER, not null, default 0 | Sum of `sound_use.harm_ms` of the day. |
| `focus_n` | INTEGER, not null, default 0 | Number of completed focus sessions. |
| `focus_ms` | INTEGER, not null, default 0 | Sum of end minus start of the completed focus sessions. |

**Key:** primary key `(user_id, day, dev)`. No other index.

**Example:** Person 1, day 20799, dev 1: screen_ms 25,200,000 (7 h), imp_ms 0, segs 15, app_ms 24,900,000, web_ms 0, listen_ms 3,600,000, harm_ms 0, focus_n 1, focus_ms 1,500,000.

#### `day_app`

**One row means:** The time of one person in one application on one local day, tracked by one PC.

| Column | Type | Meaning |
|--------|------|---------|
| `user_id` | INTEGER, not null | The person. |
| `day` | INTEGER, not null | Local day number. |
| `dev` | INTEGER, not null | The PC that tracked these rows (local device number; stage 1 writes only this PC). |
| `app_id` | INTEGER, not null | The application. |
| `ms` | INTEGER, not null | Sum of end minus start of the `app_use` rows. Kept in ms so that a week sums to the same number as 2.x (2.x adds the raw durations and cuts to whole seconds once). |
| `n` | INTEGER, not null | Number of rows (stretches). |

**Key:** primary key `(user_id, day, dev, app_id)`. No other index.

**Example:** Person 1, day 20799, dev 1, app 3: ms 9,000,000 (2 h 30 min), n 120.

#### `day_site`

**One row means:** The time of one person on one site on one local day, tracked by one PC.

| Column | Type | Meaning |
|--------|------|---------|
| `user_id` | INTEGER, not null | The person. |
| `day` | INTEGER, not null | Local day number. |
| `dev` | INTEGER, not null | The PC that tracked these rows (local device number; stage 1 writes only this PC). |
| `site_id` | INTEGER, not null | The site. |
| `ms` | INTEGER, not null | Sum of the `web_use` rows. |
| `n` | INTEGER, not null | Number of rows. |

**Key:** primary key `(user_id, day, dev, site_id)`. No other index.

**Example:** Person 1, day 20799, dev 1, site 7: ms 1,800,000, n 14.

#### `tombstone`

**One row means:** The record that rows were deleted: one row, or a range of local days. The rows themselves are gone.

| Column | Type | Meaning |
|--------|------|---------|
| `dev` | INTEGER, not null | Local device number of the PC that deleted. Its own id uses the same counter as usage rows. |
| `seq` | INTEGER, not null | Counter value. |
| `user_id` | INTEGER, not null | Whose data. |
| `scope_dev` | INTEGER, not null | Whose rows the record deletes: 0 = the rows of every PC (a delete by the person: a range, all, forget today); otherwise one local device number, and only the rows of that PC go. Retention writes the `dev` of the PC that ran it, so one PC's retention never deletes the rows of another PC that syncs later. |
| `kind` | INTEGER, not null | 1 = one row (not written in stage 1; the shape is for stage 6). 2 = a range of local days. |
| `tbl` | INTEGER, not null | 0 = all usage tables. 1 app_use, 2 screen_seg, 3 web_use, 4 sound_use, 5 focus_session. |
| `row_dev` | INTEGER | Kind 1 only: local device number of the deleted row. |
| `row_seq` | INTEGER | Kind 1 only: counter of the deleted row. |
| `day_from` | INTEGER | Kind 2 only: first local day, inclusive. |
| `day_to` | INTEGER | Kind 2 only: last local day, inclusive. 2147483647 means "to the end of time" (delete all). |
| `made_ms` | INTEGER, not null | Time of the delete. |
| `reason` | INTEGER, not null | 1 = the person deleted a range, 2 = delete all, 3 = forget today, 4 = retention. |

**Key:** primary key `(dev, seq)`. No other index.

**Example:** Row (1, 90): person 1, scope_dev 1, kind 2, tbl 0, days 0 to 20450, reason 4: retention on this PC removed everything of this PC before local day 20451.

#### `setting`

**One row means:** One setting of one person, or of this PC (user_id 0). Goals and rule settings are settings too.

| Column | Type | Meaning |
|--------|------|---------|
| `user_id` | INTEGER, not null | The person, or 0 for a setting of this PC. |
| `key` | TEXT, not null | Setting name, from the catalogue in section 3.4. Names that start with `device.` are never sent to other PCs. |
| `value` | ANY | The value: INTEGER, REAL or TEXT. NULL means "back to the default"; the row stays so that a later sync can see the change. |
| `changed_ms` | INTEGER, not null | Time of the last change. |
| `changed_dev` | INTEGER, not null | Device number of the PC that made the last change. |

**Key:** primary key `(user_id, key)`. No other index.

**Example:** Person 1, key `goal.minutes`, value 240, changed 2026-12-12 08:00 UTC by device 1: the screen time goal is 4 hours.

#### `app_category`

**One row means:** The category of one application for one person. (2.x: AppCategory.)

| Column | Type | Meaning |
|--------|------|---------|
| `user_id` | INTEGER, not null | The person. |
| `app_id` | INTEGER, not null | The application. |
| `category` | INTEGER, not null | 0 = Uncategorized, 1 = Work, 2 = Entertainment. |
| `source` | INTEGER, not null | 0 = the person chose it, 1 = Pulse suggested it. |
| `changed_ms` | INTEGER, not null | Time of the last change. |
| `changed_dev` | INTEGER, not null | Device of the last change. |

**Key:** primary key `(user_id, app_id)`. No other index.

**Example:** Person 1, app 5 (devenv), category 1 (Work), source 1 (suggested).

#### `app_limit`

**One row means:** The daily limit of one application for one person. (2.x: AppLimit.)

| Column | Type | Meaning |
|--------|------|---------|
| `user_id` | INTEGER, not null | The person. |
| `app_id` | INTEGER, not null | The application. |
| `enabled` | INTEGER, not null, default 1 | 1 = the limit is on. |
| `daily_min` | INTEGER, not null, default 0 | Minutes per day. 0 means no cap. |
| `sched_on` | INTEGER, not null, default 0 | 1 = the limit applies only inside the time window below. |
| `sched_sh` | INTEGER, not null, default 9 | Window start, hour. |
| `sched_sm` | INTEGER, not null, default 0 | Window start, minute. |
| `sched_eh` | INTEGER, not null, default 17 | Window end, hour. |
| `sched_em` | INTEGER, not null, default 0 | Window end, minute. |
| `level` | INTEGER, not null, default 0 | 0 = Warn, 1 = Block, 2 = Hide. |
| `remind_min` | INTEGER | Minutes between reminders. NULL means the default of 15. |
| `changed_ms` | INTEGER, not null | Time of the last change. |
| `changed_dev` | INTEGER, not null | Device of the last change. |

**Key:** primary key `(user_id, app_id)`. No other index.

**Example:** Person 1, app 6 (discord), enabled 1, daily_min 60, no window, level 1 (Block), remind_min NULL.

**A limit on a category.** A row of `app_limit` whose `app` row has the key `category:work` or `category:entertainment` is the limit on a category: the same columns, the same one switch and one number. The `app` row is made when the limit is put, with the name `Work` or `Entertainment`, and holds no usage row. The limit adds up the time of all apps of that category today, and acts on the app in front when it is of the category. A key that starts with `category:` is never an application. No other table changes, and a file of 2.x has no such row.

#### `outbox`

**One row means:** One change that waits to be sent to another PC. Empty until stage 6; only the shape is fixed now.

| Column | Type | Meaning |
|--------|------|---------|
| `id` | INTEGER, not null | Order of the changes. AUTOINCREMENT, so an id is never used twice. Primary key. |
| `made_ms` | INTEGER, not null | Time the change was made. |
| `kind` | INTEGER, not null | 1 = row added, 2 = row closed, 3 = tombstone written, 4 = setting, limit or category changed. |
| `tbl` | INTEGER, not null | Table code: 1 app_use, 2 screen_seg, 3 web_use, 4 sound_use, 5 focus_session, 6 setting, 7 app_category, 8 app_limit, 9 tombstone. |
| `row_dev` | INTEGER | Row id, first half (kinds 1, 2, 3). |
| `row_seq` | INTEGER | Row id, second half. |
| `cfg_user` | INTEGER | Kind 4: person (0 = this PC). |
| `cfg_key` | TEXT | Kind 4: setting key, or `app:<key>` for a limit or category. |
| `peer_dev` | INTEGER, not null, default 0 | 0 = every linked PC. Otherwise one local device number. |

**Key:** primary key `id AUTOINCREMENT`. No other index.

**Example:** No example: the table stays empty in stage 1.

#### `quarantine`

**One row means:** One old 2.x row that the import keeps but format 2 does not use.

| Column | Type | Meaning |
|--------|------|---------|
| `id` | INTEGER, not null | Primary key. |
| `import_id` | INTEGER, not null | The import that found it. Points to `import_log.id`. |
| `user_id` | INTEGER, not null | The person whose import it was. |
| `src_table` | TEXT, not null | 2.x table name, for example `AppUsageSession`. |
| `src_id` | INTEGER, not null | The 2.x `Id`. For tables without an id (UserSettings, TrackerHeartbeat) it is 0 and `src_key` holds the key. |
| `src_key` | TEXT | 2.x key text, when there is one. |
| `reason` | INTEGER, not null | 1 = end before start. 2 = longer than 24 hours. 3 = second or later `ScreenTimePeriod` row for one date. 4 = time value that cannot be read (0, before 1970, NULL). 5 = number out of range. 6 = duplicate category or limit. 7 = overlaps rows that are already in the file: the other old folder (section 6.6), or a row that Pulse 3 tracked (section 6.1). 8 = date text that is not `yyyy-MM-dd`. |
| `day` | INTEGER | Day number of the row's own wall-clock date (no zone applied). NULL for rows with no date. Delete and retention use it, so that quarantined rows go away with the days they belong to. |
| `row_json` | TEXT, not null | The whole 2.x row as JSON with the 2.x column names. Times stay as the 2.x tick numbers. `WindowTitle` is left out (privacy). |

**Key:** primary key `id`. Indexes: `index quarantine_day` on `quarantine(user_id, day)`.

**Example:** id 12, src_table `AppUsageSession`, src_id 5531, reason 1: a row whose EndTime was before its StartTime. The JSON holds the original values.

#### `import_log`

**One row means:** One import: one source folder or file, one run.

| Column | Type | Meaning |
|--------|------|---------|
| `id` | INTEGER, not null | Primary key. |
| `user_id` | INTEGER, not null | The person the data was imported for. |
| `src_kind` | INTEGER, not null | 1 = a Pulse 2.x folder. 2 = a Pulse 3 user-mode file. |
| `src_label` | TEXT, not null | `Pulse`, `Digital Wellbeing`, `Store package`, `backup zip` or `user-mode file`. |
| `src_path` | TEXT, not null | Full path of the source folder. |
| `src_version` | INTEGER, not null | `user_version` of the source file (0 and 1 both mean a 2.x file). |
| `started_ms` | INTEGER, not null | Start of the run. |
| `finished_ms` | INTEGER | End of the run. NULL while running. |
| `result` | INTEGER, not null | 0 = running, 1 = ok, 2 = failed, 3 = ok with notes (some rows are in quarantine or were moved). |
| `counts` | TEXT, not null | JSON: for each source table `{read, carried, quarantined, merged, dropped_by_design}`. `read = carried + quarantined + merged + dropped_by_design` must hold. |
| `message` | TEXT | One plain sentence about the result. |

**Key:** primary key `id`. No other index.

**Example:** id 1, kind 1, label `Pulse`, path `C:\Users\Alex\AppData\Local\Pulse`, version 1, result 3, counts says AppUsageSession read 145000, carried 144996, quarantined 4.


### 3.5 The settings catalogue

The `setting` table holds these keys. The goal and the rule settings are in it too, so every one has the time and device of its last change. `Scope`: U = one row per person, M = one row for the PC (`user_id` 0). Keys that start with `device.` stay on this PC when linking starts. "Default" is what the program uses when no row exists. A key that 2.x did not write is not created. Stage 2 and later add their own keys (`device.ui.window_state` `device.weekly.last_shown_week`).

| Key | Type | Default | Scope | From 2.x | Note |
|-----|------|---------|-------|----------|------|
| `ui.theme` | TEXT | Dark | U | theme.json Mode | Light, Dark or Auto. 2.x reads the theme from theme.json, not from settings.json. |
| `ui.language` | TEXT | '' (follow the system) | U | settings.json Language | Language tag such as `zh-Hans`. |
| `ui.close_to_tray` | INTEGER 0/1 | 1 | U | settings.json CloseToTray | Kept so that stage 2 can decide what to do with it. |
| `ui.close_to_tray_hint_shown` | INTEGER 0/1 | 0 | U | settings.json CloseToTrayHintShown |  |
| `ui.first_run_done` | INTEGER 0/1 | 0 | U | settings.json FirstRunCompleted | A person who finished the 2.x welcome is not welcomed again unless stage 2 decides so. |
| `device.ui.window_state` | TEXT | '' (no state saved) | U | none (2.x kept `WindowLeft`, `WindowTop`, `WindowWidth`, `WindowHeight`, `WindowMaximized` in settings.json; they are not carried) | Added by. The place and size of the main window, as one text of the screen shell: `left=<n>;top=<n>;width=<n>;height=<n>;maximized=<0 or 1>` (whole pixels). Written through the door call `settings.set` (field `window_state`); the service keeps the text and does not read it. The key starts with `device.`, so it stays on this PC. At most 200 bytes. |
| `device.ui.import_notice_closed` | INTEGER 0/1 | 0 | U | none | Added by. 1 when the person closed the notice about the import of the old data, so that the notice shows once. A new import (`import.start`) sets it to 0. Door: `settings.get` and `settings.set` field `import_notice_closed`. The key starts with `device.`, so it stays on this PC. |
| `device.os.launch_at_login` | INTEGER 0/1 | 0 | U | settings.json LaunchAtStartup | The choice only. The system entry itself is made by stage 2. |
| `device.os.windows_focus_link` | INTEGER 0/1 | 1 | U | settings.json WindowsFocusIntegrationEnabled | Windows only. |
| `hearing.alerts` | INTEGER 0/1 | 1 | U | settings.json HearingAlertsEnabled |  |
| `hearing.threshold_db` | REAL | 75.0 | U | settings.json HarmfulThreshold |  |
| `hearing.device_type` | TEXT | NULL (detect) | U | settings.json HearingDeviceTypeOverride | Headphones, Earphones, Headsets or Speakers. An empty 2.x value is not carried. |
| `track.websites` | INTEGER 0/1 | 0 | U | settings.json WebsiteTrackingEnabled | Kept so that the 2.x import reads the field (no website time in 3.0). It has no effect. |
| `retention.months` | INTEGER | 12 | M | settings.json RetentionMonths | 0 = keep for ever. Scope M: one value for the PC, because retention runs on this PC (the tombstone of a retention names this PC, 5.1). Set by the import only if the PC has no value yet. |
| `device.retention.done_day` | INTEGER | 0 | U | settings.json LastRetentionPurgeDay | Day of the last purge. 2.x writes a.NET `DateOnly.DayNumber` (days since 0001-01-01). The import subtracts 719162 to get a Unix day. 0 = never. |
| `rule.break.enabled` | INTEGER 0/1 | 0 | U | settings.json BreakReminder_Enabled |  |
| `rule.break.interval_min` | INTEGER | 20 | U | settings.json BreakReminder_Interval |  |
| `rule.break.sound` | INTEGER 0/1 | 1 | U | settings.json BreakReminder_Sound |  |
| `rule.focus.level` | INTEGER | 0 | U | settings.json Focus_EnforcementLevel | 0 Warn, 1 Block, 2 Hide. |
| `rule.focus.default_min` | INTEGER | 25 | U | settings.json Focus_DefaultDuration |  |
| `rule.focus.block_entertainment` | INTEGER 0/1 | 1 | U | settings.json Focus_BlockEntertainment |  |
| `rule.focus.allow_work` | INTEGER 0/1 | 1 | U | settings.json Focus_AllowWorkApps |  |
| `rule.focus.sound_on_complete` | INTEGER 0/1 | 1 | U | settings.json Focus_SoundOnComplete |  |
| `rule.winddown.enabled` | INTEGER 0/1 | 0 | U | settings.json WindDown_Enabled |  |
| `rule.winddown.start_hour` | INTEGER | 21 | U | settings.json WindDown_StartHour |  |
| `rule.winddown.start_minute` | INTEGER | 0 | U | settings.json WindDown_StartMinute |  |
| `rule.winddown.end_hour` | INTEGER | 7 | U | settings.json WindDown_EndHour |  |
| `rule.winddown.end_minute` | INTEGER | 0 | U | settings.json WindDown_EndMinute |  |
| `rule.winddown.show_notification` | INTEGER 0/1 | 1 | U | settings.json WindDown_ShowNotification |  |
| `rule.winddown.show_visual_cue` | INTEGER 0/1 | 1 | U | settings.json WindDown_ShowVisualCue |  |
| `rule.winddown.visual_style` | INTEGER | 0 | U | settings.json WindDown_VisualStyle | 0 Amber, 1 Purple, 2 Dim. |
| `rule.winddown.visual_opacity` | REAL | 0.3 | U | settings.json WindDown_VisualOpacity |  |
| `rule.winddown.lock` | INTEGER 0/1 | 1 | U | none (set by the import, below) | Added by card. Bedtime acts at its start (warns, then locks or greys the screen) only when this is 1. The import writes 0 when `WindDown_Enabled` was true in 2.x (a 2.x bedtime never locked the screen), with the time of that 2.x row, and only if the PC has no newer row. It is not a 2.x key, so the import counts of 6.5 do not change. A bedtime made in Pulse 3 has no row, so the default 1 holds. It is a rule, so it travels in a link (no `device.` prefix). No new table or column: no migration, `user_version` stays 2. |
| `update.mode` | TEXT | DownloadAndAsk | M | settings.json UpdateMode | Automatic, DownloadAndAsk or Manual. Set by the import only if the PC has no value yet. In system mode only an admin may change it (door `settings.set`). |
| `device.update.last_notified` | TEXT | '' | M | settings.json LastNotifiedUpdateVersion | Set only if the PC has no value yet. |
| `device.update.auto_install` | TEXT | '' | M | settings.json AutoInstallVersion | Set only if the PC has no value yet. |
| `goal.minutes` | INTEGER | no row = no goal | U | UserSettings ScreenTimeGoal | 1 or more. No row, a non-integer or a value of 0 or less in 2.x means no goal, so no row is written. A value above 1440 is carried as it is (2.x reads it as it is). The door call `goal.set` cuts what a person sets at 1440. |
| `goal.notify` | INTEGER 0/1 | 1 | U | UserSettings GoalNotificationsEnabled | 2.x: on unless the text is exactly `False`. |
| `goal.remind_every_min` | INTEGER | 0 | U | UserSettings GoalRemindEveryMinutes | 0 = once a day. |
| `device.goal.last_reminder_ms` | INTEGER (UTC ms) | no row | U | UserSettings GoalLastReminder | 2.x stores a round-trip ISO text with an offset, so the exact UTC moment is known. |
| `device.insights.dismissed` | TEXT | '' (nothing dismissed) | U | none | Added by. The insights that the person dismissed or acted on, as `id=day;id=day`: the id of an insight (`spec/insights.md` section 4) and the local day number (days since 1970-01-01) of the dismissal. An insight is hidden for 7 days: dismissed on day D, hidden through day D + 6. Written by the door calls `insights.dismiss` and `insights.act`; the service drops an entry that has ended when it writes. The key starts with `device.`, so it stays on this PC. |
| `device.weekly.last_shown_week` | INTEGER (local day number) | no row | U | none (the weekly summary is new in Pulse 3) | Added by. The Monday (local day number, section 3.1) of the week in which the weekly summary alert was last raised. The service raises the summary at the first active minute after Monday 09:00 local time of a week that has a smaller value (or no row), and writes the Monday of that week, so a restart never shows it twice. The key starts with `device.`, so it stays on this PC. |
| `device.limits.more_time` | TEXT | '' (nothing taken) | U | none | Added by. The "more time" taken today, one line `day:ms key` for each limit: the local day number (days since 1970-01-01), a colon, the milliseconds taken (steps of 300000, at most 3600000), a space, and the key of the limit (an app key). A limit can take up to 1 hour in all for each local day (2026-12-25); the service writes only the lines of today. An older line `day key` (once a day) is read as one 5 minute step. Written by the door call `limit.more_time`. The key starts with `device.`, so it stays on this PC. |
| `device.goal.history` | TEXT | '' (no history) | U | none | Added by an earlier step (the design shows each day against the goal that was in force on it). The goal in force on each day, as `day=minutes;day=minutes`, oldest first: the local day number (days since 1970-01-01) from which the goal holds, an equals sign, and the goal in minutes (0 = no goal). The day 0 means "from the start": the first change of the goal writes it with the goal from before the change, so the days before the change keep that goal (and the days that the import carried from Pulse 2 keep the 2.x goal, which is the goal setting the import wrote). A change of the goal on the day D writes or replaces the entry D; a change back to the value of the entry before it removes the entry. With no row, every day has the goal setting `goal.minutes`; the last entry of the history is read from `goal.minutes`, so a goal that came by another way (a bundle of a linked PC) holds from the day of the last entry on. Read by the door calls `usage.range`, `usage.week` and `usage.days` (`goal_minutes` of each day); written by every change of `goal.minutes` through the door. No new table or column, so no migration: `user_version` stays 2. The key starts with `device.`, so it stays on this PC. |
| `device.insights.last_act` | TEXT (JSON) | '' (nothing to take back) | U | none | Added by. The last `insights.act` that can be taken back: `{"id":"limit_passed","week":20794,"call":"limit.put","params":{...}}`: the insight, the Monday (local day number) of the week of the act, and the change call with the parameters that put the old value back. `insights.undo` of that insight runs it in that week only, then clears the text. A new act replaces it. The key starts with `device.`, so it stays on this PC. |
| `device.backup.last_made_ms` | INTEGER (UTC ms) | no row | M | none | Added by. The time of the last backup that the person made with the door call `backup.create`. Shown as `last_backup` of `settings.get`. The daily safety copies are not backups of the person (their time is `meta.last_copy_ms`). The key starts with `device.`, so it stays on this PC. |
| `device.ai.last_used_ms` | INTEGER (UTC ms) | no row | U | none | Added by. The time of the last call of an `mcp` client (an AI) at the door of this person. Shown as `ai_last_used` of `settings.get`; null (no row) means no AI has used Pulse. The key starts with `device.`, so it stays on this PC. |
| `device.family.on` | INTEGER 0/1 | 0 | U | none | Added by. Family mode is on for this person (door `family.set`). The key starts with `device.`, so it stays on this PC and never travels in a link bundle. |
| `device.family.pin` | TEXT | '' (no PIN) | U | none | Added by. The PIN as a slow hash and never the PIN: `argon2id$v=19$m=<KiB>,t=<passes>,p=<lanes>$<salt>$<hash>`. Salt: 32 hex digits from the random source of the system. Hash: 32 bytes as 64 hex digits. The cost is read from the text, so a later release can raise it and still check an old PIN. Empty while family mode is off. |
| `device.family.wrong` | INTEGER | 0 | U | none | Added by. The wrong PINs in a row. From the fifth on, each one starts a wait (1 minute, doubling, at most 1 hour). A right PIN sets it to 0. Kept over a restart. |
| `device.family.wait_until_ms` | INTEGER (UTC ms) | 0 (no wait) | U | none | Added by. A try with the PIN before this moment is refused (`busy`, with `retry_after_ms`) and is not counted. Kept over a restart. |
| `device.family.last_wrong_ms` | INTEGER (UTC ms) | 0 (none) | U | none | Added 2026-12-25. When the last wrong PIN was typed. With `device.family.wrong` it is what `pin.open` tells the parent after a right PIN; the right PIN sets both to 0, and so do a new PIN, switching family mode off and `--family-reset`. The key starts with `device.`, so it stays on this PC. |
| `device.family.unlock_minutes` | INTEGER | 10 | U | none | Added 2026-12-20. How long a PIN session lasts after the PIN, in minutes: 5, 10, 30, or 0 for "until the parent locks it". The key starts with `device.`, so it stays on this PC. |
| `device.family.set_by` | TEXT (JSON) | '' (no marks) | U | none | Added by. Who set each rule, as one JSON object: `{"goal":"parent","limit:discord":"parent"}`. Keys: `goal`, `break`, `winddown`, `focus`, `hearing`, `limit:<app key>`. The value is `parent` for a rule of a PIN session.: a site limit set by an admin has the extra key `admin:<app key>` with the value `admin`; the system site block reads it (it is not shown as `set_by`, and a rule with no mark is not trusted, so no migration is needed). `rules.get` shows the `parent` mark as `set_by`. A rule that is not in the object has no mark. The key starts with `device.`, so it stays on this PC. |

That is 54 keys (the 53 below and `device.ai.last_used_ms` of): 37 as before, `device.ui.window_state` of, `device.insights.dismissed` of, `device.weekly.last_shown_week` of an earlier step and `device.limits.more_time` of an earlier step and `device.ui.import_notice_closed` of an earlier step the five `device.family.*` keys of, `device.family.unlock_minutes` (2026-12-20), `device.family.last_wrong_ms` (2026-12-25) and `rule.winddown.lock` of card, and the three of 2026-12-26: `device.goal.history`, `device.insights.last_act` and `device.backup.last_made_ms` (scope M). Scope M (this PC): `update.mode`, `device.update.last_notified`, `device.update.auto_install`, `retention.months` and `device.backup.last_made_ms`. They come from 32 `settings.json` keys, 1 `theme.json` key and 4 `UserSettings` keys. The 6 `settings.json` keys that are not carried are in section 10.

### 3.6 The daily totals: which event updates what

The point: a face (tray, main screen, command line, dashboard) reads `day_total`, `day_app` and `day_site`, and never scans usage rows for today, the week, the top apps or the category split. In stage 1 there is one PC, so the face reads the rows of `dev` 1. The review checked that every report of `data.md` section 7 can be computed from these tables with equal numbers. The `app_category` table is joined to `day_app` for the category split.

The totals change only in the same transaction as the usage row that causes them. Opening a row changes no total. The core adds the running seconds of an open row in memory when it answers for today (as 2.x does with its live value).

| Event | Table and effect |
|-------|------------------|
| An `app_use` row is closed (normal close, crash repair, clock close) | `day_app (user, day, dev, app) += end - start` and `n += 1`. `day_total.app_ms += end - start`. (Here and below `dev` is the `dev` of the row: stage 1 writes only this PC.) |
| A `screen_seg` row is closed | `day_total.screen_ms += end - start`. `day_total.segs += 1`. |
| A `web_use` row is closed | `day_site (user, day, dev, site) += end - start`, `n += 1`. `day_total.web_ms += end - start`. |
| A `sound_use` row is closed | `day_total.listen_ms += listen_ms`. `day_total.harm_ms += harm_ms`. |
| A `focus_session` row is closed with `completed = 1` | `day_total.focus_n += 1`. `day_total.focus_ms += end - start`. The whole session counts for the day of its start (4.4). |
| Import | Rows are inserted first. Then totals are made with one grouped query per table, in the same transaction. For each day with a 2.x `ScreenTimePeriod` row: `imp_ms` and `screen_ms` are set to seconds times 1000. The grouped totals must equal what the per-row rule would give: this is checked. |
| Retention, delete range, delete all, forget today | Delete whole days. The total rows of those days are deleted with them. No recount is needed (section 5). |
| A repair run (`pulse doctor`, stage 1 test) | `day_total.screen_ms - imp_ms` (against the sum of the segments that are not imported), `app_ms`, `web_ms`, `listen_ms`, `harm_ms`, `focus_*` and all `day_app` and `day_site` rows of a day are compared with a sum over the usage rows of that day. A difference is a bug and is reported. Days with `imp_ms > 0` are compared after taking `imp_ms` out. |

Why ms and not seconds: 2.x adds raw durations over a range and cuts to whole seconds once (`(int)` of the sum, `data.md` section 7). A week built from per-day whole seconds can differ by up to 6 seconds (each of 7 days loses under 1 second). The totals keep ms so the week and the top list equal 2.x to the second.

Reports drop the app group with the empty key (as 2.x does), so `day_app` rows with the app of the empty key are not shown.

## 4. Rules for rows

### 4.1 What "closed" means

A usage row is **open** while its `OPEN` flag (value 1) is set. It is **closed** when the flag is clear. A closed row has its final `end_ms`. The service never changes a closed row. The only exceptions are a person's delete and the retention step, and both delete the whole row (section 5). No code path changes `start_ms`, `app_id` or any other column of a closed row. A test must prove it with a trigger that raises an error on any `UPDATE` of a closed row in a test build (a test for an earlier step).

Closing a row is one transaction: set `end_ms`, clear `OPEN`, set `CRASH` or `CLOCK` when they apply, and update the totals (section 3.6). The same holds for `focus_session`, where "closed" also means that `completed` is final.

### 4.2 How the open row is written

Plan P7. For each of the five usage tables there is at most one open row per person.
1. **Open.** The core says "a new stretch starts at time T". The service takes the next counter value (section 3.2) and inserts the row at once: `start_ms = T`, `end_ms = T`, `flags = OPEN`, the day, and the offset at T. Only the row is written. No total changes.
2. **Note last seen, every 10 s.** One transaction updates `end_ms` of every open row to `start_ms + monotonic elapsed time`. One commit for all rows. A tracker that is idle (no open row) writes nothing. In WAL mode with `synchronous = NORMAL` each commit adds one to three 4 KB pages (one per table that has an open row) to the WAL and does not flush to disk [S12 wal.html]. That is about 35 to 100 MB of WAL writes a day on a PC in constant use (8,640 commits), and the WAL file does not grow past the 4 MB limit (section 2.5). Measure it in an earlier step. The 10 s rhythm stays as P7 says.
3. **Close.** The core says "the stretch ended at time T". `end_ms = start_ms + monotonic elapsed time`, never "UTC now". So a clock change while the row is open does not change its length. Then section 4.1.

`end_ms` of an open row is "last seen". The card asked for a "last seen" field; it is this column, so no row carries an extra empty column.

The file stores no monotonic value. The monotonic time comes with each event (`mono_ms` of the `sys.*` calls of `spec/door.md` E.6); the service keeps it in memory for the open rows only.

### 4.3 How an open row is closed after a crash

At the next start, before anything else is tracked, for each of the five tables the service reads the open rows (the partial index finds them without a scan):
1. If `end_ms < start_ms`, set `end_ms = start_ms`.
2. Close the row as in section 4.1 with the flag `CRASH` (value 2). The closing time is the stored last-seen time. The loss is at most the 10 s since the last note, as P7 says.
3. A `focus_session` closed this way gets `completed = 0`, as 2.x does for an orphan (`FocusSessionService.cs:148-180`) [S18]. 2.x repairs only today's rows. Pulse 3 repairs every open row, whatever its day.
4. Set `meta.running = 0` after the repair, then `meta.running = 1` for the new run.

### 4.4 A row that crosses local midnight

**Which rows are cut.** `app_use`, `screen_seg`, `web_use` and `sound_use` are cut at local midnight. **`focus_session` is never cut.** A focus session that runs over midnight is one row. It has the `day` of its start and it counts once, for that day (2.x does the same: it credits a whole session to the day of its start). If it were cut, one session would count as two, and `focus_n` would be wrong. The rest of this section is about the four cut tables.

2.x cuts app, sound and website rows at local midnight (`AppUsageTracker.cs:212-230` and the tests `AppUsageTracker_Rollover_CutsAtExactMidnight`) [S18]. 2.x credits a whole row to the day of its start (`StartTime >= day AND StartTime < next day`).

Format 2 **still cuts**. A row of the four tables, written by Pulse 3, never crosses local midnight. The core closes the row at exactly local 00:00 and opens a new row, for the same app, at the same moment, with a new counter value. Reasons:
- Every row of the four tables belongs to one local day, so `day` is one number and a delete or retention by day is exact. (A focus session also has one `day`, the day of its start.)
- It is what 2.x does, so the rows of the two versions look alike.
- The totals are equal either way. The part of a row in day D is `min(end, midnight D+1) - max(start, midnight D)`. For a row cut in two, the two parts add up to `end - start`, with whole milliseconds and no rounding. If a row were not cut and the total were split at write time, the same two numbers would come out. So `day_total` and `day_app` do not depend on the choice.
- The cost is one extra row per open tracker per day (at most about 5 rows a day, and fewer in practice).

Example. The app is Chrome on 2026-12-12 (Berlin, offset +60). It was in front from 23:50 to 00:10 local time. Local midnight is 23:00:00 UTC.
- Row 1: `start_ms` 1797115800000 (22:50:00 UTC), `end_ms` 1797116400000 (23:00:00 UTC), day 20799.
- Row 2: `start_ms` 1797116400000, `end_ms` 1797117000000 (23:10:00 UTC), day 20800.
- Totals: `day_app` of day 20799 gains 600,000 ms and of day 20800 gains 600,000 ms. One uncut row of 1,200,000 ms split at write time gives the same two numbers.

Imported rows are kept as 2.x counted them. A 2.x row that does cross midnight (an old build, `data.md` section 13) is not cut. It stays one row, counts for the day of its start (as 2.x does), and gets the flag `SPAN` (value 128).

### 4.5 A clock change or a zone change during a row

The core has no timer and no clock of its own (P6). This section holds the **one rule** for a clock jump. The service finds a jump on its own side, by comparing the wall clock with the monotonic clock. No other rule exists: not in the door (the helper never compares its stamp with the service clock) and not in the plan (table A, row A4 cites this section). The offset comes from the service's own time zone. The core ignores the `offset_min` of the stamps that the helper sends, because macOS and Linux allow a time zone for one session only, and a row would then close at every check. Rules:
- **Manual clock change** (the wall clock jumps forward or back by more than 2 s against the monotonic clock). Every open row is closed at its last good moment (`start_ms + monotonic elapsed`), with the flag `CLOCK` (value 4). New rows open at once at the new wall-clock time. The jump is not credited to any row. A row that starts after a backward jump can start earlier in UTC than a row that ended before it. That is allowed: rows have no "must not overlap in UTC" rule. Day totals are not affected, because they add up durations.
- **Offset change while a row is open** (the daylight saving change, or a change of time zone by the person or by travel). The service compares the offset of the PC now (from its own time zone) with `off_min` of the open row at every safety check and every event. When they differ, every open row is closed at that moment with the flag `CLOCK`, and new rows open with the new offset. So **one row has exactly one offset**, and a row's local clock time is always `start_ms + off_min * 60000` and `end_ms + off_min * 60000`.
- The day of a new row is the local day under the new offset. The midnight cut of section 4.4 uses the offset in force. A zone that changes at midnight (some do; from memory) is handled by the same cut.
- Cost: two extra rows per tracker per year for the daylight saving changes, and a few for travel.
- Stage 1 tests: a forward jump of 26 hours and back (as the 2.x `tracking` check does), and the two daylight-saving days of Berlin 2026 (29 March and 25 October).

## 5. Retention and delete

All five operations work on **whole local days** of one person (`user_id`). They never touch another person's rows. In system mode the door tells the service which person asks (from the pipe or socket, never from the message, P2). None of them touches the old 2.x folder (P14).

Common steps, in one transaction unless said:
1. Close and drop the live state for the days in the range if they include today (see 5.4).
2. `DELETE FROM <table> WHERE user_id = ? AND day BETWEEN ? AND ?` (for retention also `AND dev = ?`, the PC that ran it) for `app_use`, `screen_seg`, `web_use`, `sound_use`, `focus_session`, `day_total`, `day_app`, `day_site`, and `quarantine` (the `day` column of quarantine rows lets the old, hidden rows go with their days).
3. Insert one `tombstone` row (kind 2, `tbl` 0, `scope_dev` 0 for a delete by the person, the range, the reason).
4. After the transaction: remove rows of `app`, `site` and `audio_device` that nothing points to any more (5.6), then `PRAGMA wal_checkpoint(TRUNCATE)` and `VACUUM`, as 2.x does after a delete (`DatabaseService.cs:700-733`) [S18]. Reason: the deleted rows must not stay in free pages.
5. Remove safety copies that could still hold the deleted rows (5.5).

There is no table scan problem: format 2 has no day index on usage tables (section 9). `DELETE... WHERE day...` reads each usage table once. At 145,000 rows (a year at 60 switches an hour) that is a 6 MB read, a few tens of ms (from memory, unproven). It runs once a day or on a person's request, so no index is added. A later version may add an index with `CREATE INDEX IF NOT EXISTS` at open; that does not change the format version.

### 5.1 Retention (automatic)

Today's behaviour stays (P14): data older than a chosen number of months is removed; the default is 12; 0 means keep for ever. The maintainer answered question 5 with "today's rule stays".
- Setting: `retention.months` of the PC (scope M, default 12). A person's choice from 2.x comes with the import (`RetentionMonths`) if the PC has no value yet.
- When: at service start and then once per local day, at the first safety check after 03:00 local time, if `device.retention.done_day` is not today. (2.x runs "at app start, at most once per day"; a service runs for days, so it needs a rule for the later days). A PC that is off at 03:00 does the purge at the next start. After a run, write today's number in `device.retention.done_day`, also when months is 0 (as 2.x does).
- Cutoff: if months > 0, `cutoff_day` = the local day number of `today.AddMonths(-months)` with the.NET rule (the day of month is cut to the last day of the target month: 31 March minus 1 month is 28 February in 2026). Rows with `day < cutoff_day` go. 2.x removes rows whose `StartTime < cutoff`, which is the same as a start day before the cutoff day.
- Tombstone: one row per person for the retention, **merged** with the earlier retention tombstone: `scope_dev` = the `dev` of this PC (not 0: retention removes only the rows of the PC that ran it, so it never deletes the rows of another PC that syncs later), `day_from` 0, `day_to` = `cutoff_day - 1`, reason 4. A new run changes `day_to` of the existing row and sets its `made_ms` to now (stage 6, spec/linking.md 8.3: the next change of the record reaches the other PCs, because the link triggers write an outbox row for every change of a `tombstone` row). So retention does not write one tombstone per day, and does not write one per row. (Sync later needs "everything before day X is gone" and no more.)
- Kept (as 2.x keeps them): settings, `app_category`, `app_limit`. The tables `user`, `device`, `app`, `site` and `audio_device` keep rows that are still used (5.6).
- `VACUUM` runs only when the purge removed rows.
- The 2.x file is not changed by this. Its own 2.x app (if a person goes back) purges by its own setting.

### 5.2 Delete a range (the person's choice)

Settings screen "delete a date range": from-day and to-day, inclusive, local days (as `DeleteDataInRange` in 2.x). The steps above with reason 1. If the range includes today, 5.4 applies as well.

### 5.3 Delete all

All days of the person: `day_from` 0, `day_to` 2147483647, reason 2. Deletes usage rows, daily totals and the quarantine rows of the person. Keeps settings, categories and limits (as `DeleteAllData` in 2.x, which clears six usage tables and nothing else). The person's own `user` row stays.

### 5.4 Forget today

2.x resets the running trackers' in-memory data when today is deleted (`data.md` section 4). In format 2:
1. Stop the open rows of the person without totals: delete the open rows of the person (they are inside today).
2. Delete today as a range (reason 3).
3. Tell the core to forget its running state for the person (the open stretch, the running seconds).
4. The core opens new rows at once, from "now", if the person is active.
So "forget today" is a range delete of one day plus a restart of the live state. The running seconds of today are 0 afterwards.

### 5.5 Safety copies and deletes

The seven daily safety copies (P14) hold the data of earlier days. A delete would stay readable in them. Deleted data stays deleted :
- Delete range and delete all remove **all** safety copies of this file, then the service makes one new copy after the `VACUUM`. The new copy holds the delete record (the `tombstone` row).
- Forget today removes the copies made today (after local midnight). Copies of earlier days cannot hold today's rows.
- Retention does not remove copies. A copy is at most 7 days old, so data past the retention limit stays readable for up to 7 more days. The product text must say "7 more days".
- A rebuild from the 2.x folder (6.8) applies the delete records of the newest safety copy, so deleted days do not come back from the 2.x folder.
- The 2.x folder keeps its data. A delete in Pulse 3 does not delete it, because P14 says Pulse 3 never deletes the old folder by itself. Pulse asks the person once, at the first delete, if the old Pulse 2 data should go too. The answer starts the separate, deliberate action "also delete my Pulse 2 data" (door `data.delete_pulse_2`). Only a person starts it, never an agent. The product text must say this plainly.

### 5.6 Sweep of the small tables

After a delete or a retention run, delete rows that nothing points to:
- `app` rows with no `day_app` row, no `web_use.app_id`, no open row, no `app_category`, no `app_limit` and (stage 6, only when the table `app_alias` exists) no `app_alias` row.
- `site` rows with no `day_site` row. `audio_device` rows with no `sound_use` row.
- Never delete `user` and `device` rows.
The check on `day_app` is a scan of a small table (9,000 rows a year). The sweep is needed so that "delete all" really removes the names of the apps and sites a person used.

### 5.7 Backup and restore

door `backup.create` and `backup.restore`. an earlier question and an earlier question were answered yes on 2026-12-14 (restore checks the file and keeps the current data; one zip library: `zip` 9.9, licence MIT, `spec/licences.md`).

**A backup** holds three files: `pulse3.db` (a copy of the data file), `pulse.key` (the key, as in 1.3) and `manifest.json`. It is one zip file, or the same three files in a folder. It is written to a folder that the person names (the rules of the door call `data.export`: the folder exists, nothing is overwritten, a folder inside the data folder is refused).
- The copy of the data file is made with SQLite's online backup call from a read-only connection: never a copy of the open file, and the tracking goes on. The copy is keyed with the key of the file, in journal mode DELETE (one file, no side files), and passes `quick_check` before it is put in the zip.
- `manifest.json` is `{"format": 2, "app_version": "...", "created_ms": <UTC ms>, "pc_name": "..."}`. `format` is the format number of the data file (`PRAGMA user_version`). A backup with a higher format number than this Pulse knows is refused and nothing changes.
- The key is in the backup, next to the data file (P13: "a backup is a plain copy of the folder that opens on any PC"). This is the. The honest limit is the one of section 2: it stops casual looking, not a person who has the whole backup.
- A zip is built from a copy in `backup-tmp/` inside the data folder (P13: no files in temp folders). `backup-tmp/` is removed at the end; the service also removes a leftover at its start.
- The files are written on a thread of their own, so a slow or hanging folder does not stop the other calls of the service. The data export (`data.export`, section 13) and `logs.export` do the same.

**A restore** has four steps. A step that fails stops the restore and nothing of the data has changed.
1. *Check* (on a thread of its own, no read of the live file): the backup is unpacked into `restore-tmp/in/` (only the three known names; no path of the zip is used; each file at most 16 GiB). Then: the manifest reads and its format is known; the key file reads; the key opens the data file; the format number of the file is 2; `quick_check` passes. The file is copied with SQLite's backup call into `restore-tmp/staged.db`, keyed with the key of the live file, so that the key files do not change. If the backup holds one person and no person has the system user of this PC, that person gets the system user of this PC (a backup of another PC restores here).
2. *Keep*: the live data is copied with the online backup call to `safety/before-restore-<ms>.db` (the same key). The newest 3 of these stay. A delete of data (5.2, 5.3) removes them too, as it removes the daily copies (5.5).
3. *Swap* (on the thread of the brain): SQLite's backup call runs from `staged.db` into the open data file. It is one write transaction, so it is all or nothing; no file is renamed or deleted, so the readers of the door keep working. Then: `device` is read again, the counter of new rows (`seq`) is set to at least the counter of the backup, `meta.running` = 1, and every row that was open in the backup is closed at its last seen time (the crash repair of 4.3).
4. *Tell*: the service finds the person again, the core forgets its open rows, the rule engines are made again from the new rules, and the events `rules.changed`, `settings.changed` and `usage.changed` follow the answer. `restore-tmp/` is removed.

From step 1 to the answer the service answers `data_not_ready` to every call that needs the data (door D).

**A 2.x backup zip** (`manifest.json` with `AppVersion` and `CreatedUtc`, `digital_wellbeing.db`, `settings.json` when the settings file was there) is recognised by `digital_wellbeing.db`. Step 1 differs: the files are unpacked into `restore-tmp/in/`, a new Pulse 3 file is made in `restore-tmp/new/` with the key of the live file, and the importer of section 6 runs on the unpacked folder (`src_label` `backup zip`). That file becomes `staged.db`. Steps 2 to 4 are the same. The days that Pulse 3 tracked after the backup are not in the new data; they are in the kept copy.

## 6. The import from format 1 (a 2.x data folder)

The import is a copy. Nothing in the old folder is changed (P14). This section says what is read, in what order, and what happens to each table, key by key. Section 10 lists every column and key in one table. Section 7 holds the time rule. All of an import happens in one transaction per source.

### 6.1 Where the old data is

| Source | Folder | `src_label` |
|--------|--------|-------------|
| The usual one | `%LocalAppData%\Pulse` of the person (`digital_wellbeing.db`, `settings.json`, `theme.json`) | `Pulse` |
| The old name (Pulse 2.0.0 and older) | `%LocalAppData%\Digital Wellbeing` | `Digital Wellbeing` |
| The Store package | `%LocalAppData%\Packages\SwarajDhondge.DigitalWellbeingPC_h295br46hdej4\LocalCache\Local\Pulse\` (`data.md` section 1) | `Store package` |
| A backup zip (stage 2) | the zip is unpacked into `restore-tmp/in/` of the data folder (section 5.7); the same importer runs on it | `backup zip` |

Rules:
- The person's own `%LocalAppData%` is found by the service from the person's verified identity (the profile of that SID), never from a path in a message. A caller cannot make the service read someone else's folder. (P2: the caller is read from the pipe, not from the message.)
- The import starts at the first start of Pulse 3 for that person, and also on request from the settings screen (stage 2). A source that was imported with result 1 or 3 is not read again from the start into the same file (`import_log` holds the path). The recovery path of P14 ("build the file again from the old folder") makes a new file, so it is not blocked.
- **A later import after a time back on 2.x** . A person may go back to Pulse 2.x for some days and then return to Pulse 3. The old import must not block the days that 2.x tracked in between. The second import of the same source reads only the 2.x rows that are newer than the last import: for each 2.x table, the rows with an `Id` higher than the highest `Id` that the last import read. That number is kept in `import_log.counts` (`max_id`, for each table). The counting check of 6.5 holds for these rows alone. Two more rules keep the numbers honest: (a) a row that overlaps (more than 1 second, as in 6.6) a row that Pulse 3 tracked itself goes to quarantine, reason 7, so the days that `pulse export --for-pulse-2` wrote back into the old file are not counted twice; (b) a `ScreenTimePeriod` row for a date that already has a `day_total` row that Pulse 3 tracked goes to quarantine, reason 7, and the Pulse 3 total stays. Settings, categories and limits are read again and the later `changed_ms` wins (6.4). (c) **`ScreenTimePeriod` goes by date, not by `Id`**, because 2.x keeps the `Id` of a day row when it adds seconds to it, and writes a row with `Id` 0 again for a new date. A later import reads all day rows of the old file. For each date the row with the lowest `Id` is the day row (as 2.x reads it). A date that has an imported total keeps the larger of the two numbers (the file's `imp_ms` grows to the new number); a row that did not grow is not read again, so it is not counted. A date with no imported total is carried, unless it is kept aside already (then it is not read again). A row that is not the lowest of its date is not read again when its `Id` is not above the last import's `max_id`, and goes to quarantine, reason 3, when it is new.
- A person on macOS or Linux has no 2.x data. The same importer reads the Windows files only when they are given to it (a backup zip).
- A Store folder can be read only if the Pulse 3 program has the right to (see 1.2). If it cannot be read, the import says so plainly and does nothing.

### 6.2 How the old file is opened

1. Look for `digital_wellbeing.db` and the files `-wal`, `-shm` and `-journal`. No main file: nothing to import. This is not an error.
2. Open the main file with `SQLITE_OPEN_READ_ONLY` only: no `READ_WRITE`, no `CREATE`, no key. If none of the three side files exists, read the file in place.
3. If a `-wal` or a non-empty `-journal` file exists, do not open in place. A read-only open of a WAL file needs write access to the `-shm` file or to the folder [S12 wal.html]. A hot journal cannot be rolled back by a read-only connection (from memory). So **copy** the main file and every side file into `import-tmp/` (reading the old folder, changing nothing), open the copy for writing so that SQLite repairs it, and import from the copy. The copy is removed at the end.
4. `PRAGMA user_version`: 0 or 1 is format 1 (2.6.0 writes 1; older files have 0, `data.md` section 1). Anything higher: do not import, say that the file is from a newer Pulse, change nothing. Pulse 3 never sets `user_version` on the old file.
5. Read `PRAGMA page_size` of the source and set the same page size on the in-memory destination first. Backup into an in-memory database fails with `SQLITE_READONLY` when the page sizes differ [S12 backup.html].
6. Run SQLite's backup call (`sqlite3_backup_init`, `_step`, `_finish`; rusqlite feature `backup`) from the old file to a plain **in-memory** database. If the old file is larger than 256 MB (a guess; a person who chose "keep for ever" can have much more), the destination is a plain file in `import-tmp/` instead. The plain copy never leaves the protected data folder and is removed at the end.
7. Read all tables from the copy with ordinary `SELECT`s, in `Id` order. For each table run `PRAGMA table_info` first. A table that does not exist counts as empty. A column that does not exist takes its default (text `''`, number 0, time unreadable). Older 2.x files lack tables and columns (the CLI tests `Status_WorksBeforeTheAppHasCreatedEveryTable` and `DataTheAppHasNotUpgradedYet_AsksToStartPulse` exist because of that) [S18].

Facts about the old file that I checked in the code, because the notes were unsure:
- **Type mapping.** sqlite-net writes `DateTime` as `Ticks` in a column declared `bigint`, and `TimeSpan` as ticks in `bigint`. It declares `int`, `bool`, `enum` **and `long`** as `integer`, `double` as `float` and `string` as `varchar` [S17 `Orm.SqlType`, `BindParameter`]. The notes said `long` is `bigint`; that is wrong, but SQLite gives both names integer affinity, so the stored numbers are the same. `DateTime.Ticks` has no zone and no kind. `Duration` and `IsActive` are not columns. `storeDateTimeAsTicks` stays at its default `true` (`FixtureSeeder/Program.cs:6`) [S18].
- **Journal mode.** The code never sets `journal_mode`, `synchronous` or WAL. A grep of the 2.x app and tools finds only `PRAGMA user_version` (`DatabaseService.cs:177-179`) [S18]. So the 2.x file uses SQLite's default rollback journal, and a `-journal` file can exist after a crash. A `-wal` file can only exist if a person or a tool set WAL. The importer handles both, as in step 3.
- **Tables.** The code creates exactly the ten tables of `data.md` (`DatabaseService.cs:186-195`). No other table. [S18]
- **Settings keys.** A grep of every `_values[...]` and loader in `SettingsService.cs`, the `BreakReminderKeys`, `FocusSessionKeys` and `WindDownKeys` classes, and `GoalService.cs` finds the same 38 `settings.json` keys and 4 `UserSettings` keys as `data.md`. Nothing is missing. [S18]
- **`WindowTitle`.** The app always writes NULL (`AppUsageTracker.cs:437-444`), but the fixture tool writes real titles (`FixtureSeeder/Program.cs`). The importer drops the column in all cases.

### 6.3 Table by table

Each carried usage row gets the flags `IMPORTED` and `OFFSET_ASSUMED` and, where they apply, `FOLD`, `GAP`, `SPAN` (section 3.3). Rows are inserted in `Id` order, so the counter grows in the order of the old ids. All times are converted with section 7.

**AppUsageSession** (to `app_use`, `app`)
1. `StartTime` or `EndTime` is NULL, 0, below 1970 or not an integer: quarantine, reason 4.
2. `EndTime < StartTime`: quarantine, reason 1. 2.x hides these rows on read (`EndTime >= StartTime` filter).
3. Length over 86,400 s: quarantine, reason 2. (2.x does not hide these on read. This is a difference, see section 12.)
4. Otherwise: the app key is `NormalizeKey(ExecutablePath, AppName)` with the exact 2.x code. If the key is new, make the `app` row: `name` is this row's `AppName` (so the first row of a key group gives the name, as 2.x shows), `path` is this row's `ExecutablePath`, `flags` bit 1 set. For later rows of the same key: if `ExecutablePath` is not blank, `app.path` becomes it. At the end `app.path` is the path of the last row with a path. An empty key is kept (an `app` row with key `''`); the reports drop it, as 2.x does.
5. `start_ms`, `off_min`, flags by section 7. `end_ms = start_ms + (EndTicks - StartTicks) / 10,000` (rounded down). `day` from the start.
6. Open question for: 2.x shows the name and path of the **first** row of a group, and reads the display name from the program file at that path. The import keeps the first name and the last path. If a person's file has rows of one key with different paths, the display name can differ. an earlier step must compare the 2.x output.

**ScreenTimePeriod** (to `day_total`)
1. Read `SessionDate`. Text that is not a real `yyyy-MM-dd` date: quarantine, reason 8.
2. Group by date. The row with the lowest `Id` is the day total, as 2.x reads it (first match; `ReportService.cs:63-90`) [S18]. Every other row of the same date goes to quarantine, reason 3.
3. `AccumulatedActiveSeconds` below 0: quarantine, reason 5. Otherwise `imp_ms = seconds * 1000` and `screen_ms = imp_ms`. A value over 86,400 is carried as it is (2.x shows it) and counted in `import_log.counts` as `over_day`.
4. `SessionStartTime` and `LastRecordedTime` are not carried (section 10).

**ScreenTimeSession** (to `screen_seg`)
1. `DurationSeconds` below 0 or above 86,400: quarantine, reason 5. Unreadable `StartTime`: reason 4.
2. `end_ms = start_ms + DurationSeconds * 1000`. `day` is the local day of the start. If the 2.x `SessionDate` text names another day, count it as `moved_day` in `import_log.counts` and use the start day. (2.x writes `SessionDate` from the clock at the time of the save, so a segment that was saved just after midnight can carry the next day.)
3. These rows add only to `day_total.segs`. They do **not** add to `screen_ms`, because `ScreenTimePeriod` already holds that time. Days that have segments but no `ScreenTimePeriod` row (2.x lost some past days through the `InsertOrReplace` bug, `data.md` section 13) keep `screen_ms` 0, as 2.x shows them. They are not repaired. Parity first.

**SoundUsageSession** (to `sound_use`, `audio_device`)
1. Same time checks as `AppUsageSession` (reasons 4, 1, 2).
2. `HarmfulDuration` and `ActualListeningDuration` are ticks. `harm_ms` and `listen_ms` are ticks divided by 10,000, rounded down. A negative value: quarantine, reason 5.
3. `AvgVolume`, `EstimatedMaxSPL`, `WasHarmful` are carried unchanged. `DeviceName` and `DeviceType` make an `audio_device` row (type names: Headphones 1, Earphones 2, Headsets 3, Speakers 4, anything else 0).

**WebsiteUsageSession** (to `web_use`, `site`, `app`)
Same time checks. The browser is the app with key `NormalizeKey(BrowserProcessName)`. The site is `Hostname`, kept as it is (2.x stores only the reduced host name).

**FocusSession** (to `focus_session`)
1. 2.x does not hide reversed or long focus rows on read. Format 2 requires `end >= start`, so a row with `EndTime < StartTime` goes to quarantine, reason 1. There is no 24 hour limit for focus rows.
2. `EndTime` NULL or 0 ticks (`DateTime.MinValue`) is an **orphan**, as in `FocusSessionService.RecoverOrphanedSessions` [S18]. The import closes it: `end_ms` is `LastSeenUtc` (converted without a zone, see 7.8) when that is later than the start, otherwise `start + PlannedDurationMinutes`. `completed` is 0. Flags: `CRASH`, `IMPORTED`, `OFFSET_ASSUMED`. 2.x only does this for today's rows. The import does it for all.
3. All other columns are carried: `planned_min`, `level`, `completed`, `warnings`, `overrides`. `SessionDate` is not carried.

**AppCategory** (to `app_category`)
1. Apply the 2.x rule `NormalizeAppCategoryKeys`: group by `NormalizeKey(ExecutablePath if not blank, else AppIdentifier)`; the newest `LastUpdated` stays (a tie goes to the higher `Id`); the others go to quarantine, reason 6. A group with an empty key goes to quarantine, reason 6 (2.x deletes it at start).
2. The surviving row: `app` by key (new apps take `AppName` and `ExecutablePath` of this row), `category`, `source`, `changed_ms` from `LastUpdated` (section 7), `changed_dev` this device.

**AppLimit** (to `app_limit`)
1. 2.x builds its limits in a dictionary by `AppIdentifier`, ignoring case; a later row replaces an earlier one; a blank identifier is ignored (`AppLimitService.ReloadLimits`) [S18]. The import does the same: for rows with the same identifier (ignoring case) the highest `Id` stays; the others go to quarantine, reason 6. A blank identifier goes to quarantine, reason 6.
2. The identifier is not normalized by 2.x. It is carried as the lower-case text of the identifier. If it differs from its normalized form it can never match a running app (in 2.x either). The import counts these as `legacy_key` in `import_log.counts` and keeps them.
3. All columns are carried one to one. `RemindEveryMinutes` NULL stays NULL (meaning 15).

**TrackerHeartbeat**: not carried. Counted as `dropped_by_design`.

### 6.4 Settings

Sources: `settings.json`, `theme.json`, and the `UserSettings` table. They land in `setting` under the keys of section 3.5. The full key list is in section 10.
- **Reading `settings.json`.** As 2.x does: the file; if it is empty or damaged, `settings.json.bak`. If both fail, no setting is carried and the result is "ok with notes".
- **Only keys that exist are carried.** A key that is not in the file stays without a row, so the Pulse 3 default applies (as 2.x applies its default).
- **A wrong type** (a text where a bool belongs): the key goes to quarantine, `src_table` `settings.json`, `src_key` the key, reason 5.
- **Bool** to 0 or 1. **Int** and **double** as they are. **Text** as it is.
- **`theme.json`**: `{"Mode": "Dark"}` to `ui.theme`. A missing or unreadable file is not carried (the default is Dark in 2.x too).
- **`LastRetentionPurgeDay`**: a.NET day number (days since 0001-01-01). Subtract 719,162 to get a Unix day. Example: `DateOnly(2026,12,12).DayNumber` is 739,961; minus 719,162 is 20,799. [S20]
- **`UserSettings`**: values are text. `ScreenTimeGoal`: parse an integer; 0 or below, or not an integer, means no goal and no row is written (counted `dropped_invalid`); a value above 1440 is carried unchanged, because 2.x reads it as it is (the  checked this in the 2.x code). `GoalNotificationsEnabled`: 0 when the text is exactly `False`, otherwise 1. `GoalRemindEveryMinutes`: an integer of 0 or more, else dropped. `GoalLastReminder`: a round-trip ISO text; when it has an offset (`+01:00` or `Z`) the UTC moment is exact; when it has none, use section 7.
- **`changed_ms`**: for `settings.json` keys, the modification time of the file (UTC). For `UserSettings` keys, the modification time of `digital_wellbeing.db`. For categories and limits, `LastUpdated` (section 7). `changed_dev` is this device. This makes an imported setting older than any change made later in Pulse 3, on this PC or on a linked one.
- **Scope.** Keys of scope M (`update.*`, `device.update.*`, `retention.months`) are written for the PC only if the PC has no value yet. The first person who imports sets them.

### 6.5 What is checked at the end, and what is written

In the same transaction, before it commits:
1. For every 2.x table: `read = carried + quarantined + merged + dropped_by_design`. `merged` is used for exact duplicates between two old folders (6.6), for a day row that is the copy of another folder's day row (6.6 step 4), for a category or setting row that has the same or a newer change time in a later folder, and for a setting that a later folder replaces (6.6 step 6). The four numbers go into `import_log.counts`.
2. For every day with a first `ScreenTimePeriod` row: `day_total.imp_ms` equals its seconds times 1000 (plus the second folder's part, 6.6).
3. For every day and app key: `day_app.ms` equals the sum of `EndTime - StartTime` of the carried `AppUsageSession` rows, taken straight from the in-memory copy.
4. If one check fails, the transaction is rolled back, and the failure is recorded (6.8).

The result is written to `import_log`: `result` 1 when nothing was quarantined, moved, or dropped as invalid; 3 otherwise. The message is one plain sentence, for example "Imported 145,000 app rows. 4 rows are kept aside (end before start)."

The intent the earlier check adds the hashes of the old folder (SHA-256 of every file before and after), which this section cannot check.

### 6.6 Two old folders: `Digital Wellbeing` and `Pulse`

`data.md` section 9: when both folders hold a `digital_wellbeing.db`, 2.x does nothing and logs it. The maintainer asked for the old data to be kept (P14), and the maintainer, , that the two folders are joined. The rules:
1. **Which sources.** Both folders when both hold the database. If only `Digital Wellbeing` holds it, import that one alone (do not move it).
2. **Order.** Oldest first. The default order is `Digital Wellbeing`, then `Store package`, then `Pulse`, because `Pulse` is the folder that 2.x uses now. Each is its own import in `import_log`. Each is one transaction.
3. **Exact duplicate.** A row of the later source is skipped (and counted `merged`) when the earlier source already has a row in the same table with the same app (or site or device) and the same `start_ms` and `end_ms` after conversion. For `ScreenTimeSession` the same `start_ms` and duration.
4. **Overlap of days.** For each local day that has usage rows from both sources, look for overlap of time between `AppUsageSession` rows of the two sources (if one source has no app rows that day, use `ScreenTimeSession` rows). Two rows overlap when they share more than 1 second. The limit of 1 second is chosen so that rows that only touch do not count.
   - **Overlap found.** Both files counted the same days at the same time (a copy of a copy, or two apps at once). Keep the source with the bigger total for that day (the sum of its `AppUsageSession` seconds; if both have none, the sum of its `ScreenTimeSession` seconds; a tie goes to the later source). All rows of the other source for that **whole day**, in all tables, go to quarantine, reason 7, and so does its `ScreenTimePeriod` row.
   - **No overlap.** The two files counted different parts of the day, as on the day of the switch from one folder to the other. Keep all rows of both. The day's screen total is the **sum** of the two `ScreenTimePeriod` values (`imp_ms` adds up). Here a second `ScreenTimePeriod` row for a date is not a duplicate. **One exception (a day copied by hand):** when at least one usage row of the later source for that day was merged as an exact duplicate, the two sources are one history for that day. The larger `ScreenTimePeriod` value is kept (a tie keeps the earlier source) and the other row is counted `merged`, so the day is not counted twice. When every usage row of the day was merged, the later source's day row is merged too.
5. **Days in one source only** are carried as they are.
6. **Settings.** The later source wins key by key. Keys that only the earlier source has are carried. For `AppCategory` the newest `LastUpdated` wins for a key; the loser goes to quarantine (reason 6). For `AppLimit` the later source wins; limits that only the earlier source has are carried.
7. **The way back** (section 8) writes only to the later source, the folder that 2.x uses now.
8. Honest limit: this rule cannot tell a "copy of a copy" from a second PC's file that someone copied over. Rows that lose are not lost: they are in quarantine with the reason. an earlier step should test with a real pair of folders if the maintainer has one.

### 6.7 A Pulse 3 user-mode file into a system-mode file (P1)

When a person moves from the light version to the full version, the same importer runs with `src_kind` 2. What is different from a 2.x import:
1. **Source.** The user-mode data folder of the person (`%LocalAppData%\Pulse3` and its relatives, section 1.1). The service finds it from the verified identity, as in 6.1. It reads `pulse.key` from that folder and opens `pulse3.db` read-only with that key and the settings of section 2.5. It does not open it in place if a `-wal` file exists: it works on a copy in `import-tmp/`, as in 6.2 step 3. If the format is above 2, it stops.
2. **No time conversion.** Times are already UTC with an offset. `flags` are copied; `IMPORTED` and `OFFSET_ASSUMED` stay as they were.
3. **No backup into memory.** SQLite's backup call needs the same page layout on both sides, and an encrypted file has reserved bytes that a plain memory database does not have (from memory). So rows are read with `SELECT` and inserted with `INSERT` into the new file.
4. **Row ids are kept by device uuid.** The source's `device` rows are merged by `uuid` into the new file, and each gets its local `dev` there (`dev` is local to a file, 3.2). Rows keep their `seq` and get the local `dev` of their device. The system-mode file takes over the device uuid of the user-mode file, because it is the same PC: if the system file is new, the source's `device` row of this PC becomes its `device` row with flag 1. If the person had several user-mode files on one PC (two Windows users), the second device uuid is added as a `device` row with flag 2 ("an earlier file of this PC"). Counters never clash, because each device has its own counter. The system file's `seq_next` is set above the highest `seq` of the source for its own device.
5. **Small tables are merged by value.** `user` by `uuid` (the person keeps their Pulse id; the system-mode file adds `sys_id` from the verified identity); `app` by `key`; `site` by `host`; `audio_device` by `(name, type)`. Small integer ids are remapped in every row.
6. **Config rows** are copied with their `changed_ms` and `changed_dev`; when the key exists on both sides the later `changed_ms` wins. `tombstone` rows are copied. `quarantine` and `import_log` rows of the source are copied with new ids.
7. **Totals.** The source's `day_total`, `day_app`, `day_site` are not copied. They are made again from the copied rows by the grouped queries of 3.6, then compared with the source's values. A difference stops the import. (A day with `imp_ms` keeps its `imp_ms`.)
8. **Checks.** The rows that violate a `CHECK` or a foreign key go to quarantine, `src_table` the table name, reason 4 or 5. Counts per table as in 6.5.
9. A system-mode file that already holds data for the same days is a rare case (user mode and system mode do not run at once). Then rule 6.6 steps 3 and 4 apply.
10. The user-mode folder is left as it is. Pulse 3 does not delete it. The uninstaller of the light version offers to remove it. (The same reasoning as P14.) PROPOSED, waits for stage 2 or 5 (the decides what the light uninstaller removes).
11. **As built (`crates/pulse-store/src/import/light.rs`).** The copy of step 1 is a consistent snapshot: the file is copied as it is when it has no `-wal` file, and made with SQLite's online backup through a read-only connection when it has one (the light service still runs), so the light folder never gets a new file. The scratch file is `import-tmp/light.db` and is removed at the end. A row that is still open in the user-mode file (`flags` bit 1) is not carried, because no total holds its time; the light service is stopped first, which closes it. Step 4: the system file takes over the device uuid of the user-mode file only when it holds no usage row at all (nothing of its own to keep apart); otherwise the uuid is added as a `device` row with flag 2 and the rows go under that device, so the totals of the two stay apart and the compare is exact. A system file that took the device over gets `seq_next` above the highest `seq` of the moved rows (the counter, the rows and the tombstones of its own device). Step 5: the person is found by uuid, else by the verified `sys_id` (the person keeps the uuid, and so the Pulse id, of the user-mode file), else added; only the person of the verified account is carried (other users in the file are counted and left). Step 6: settings, categories and limits carry the later `changed_ms`; `device.*` keys are carried too. Step 7: the compare is exact on every field of `day_total` (`imp_ms` is carried first, as the one number of a day that is not made of rows), and on `day_app` and `day_site`; a day only on one side counts as zero on the other. One difference is `StoreError::MoveTotalsDiffer` and rolls the whole transaction back. The door call is `import.light` (`spec/door.md`); the service finds the folder from the verified account, never from the call, and refuses a folder or file that is a link out of that person's profile.

### 6.8 When the import fails

- The transaction of the source is rolled back. If this import made the data file (the first start), the half-made file is removed. If the file existed, nothing of the import stays.
- A row with `result` 2 and a plain `message` is written in a new transaction, so a record exists.
- The old folder is untouched. If a folder fails a check of 6.5 (the file was read but the new data would be wrong), the service stops with a plain message and does not start with an empty file. The person can retry. P14's chain applies: own safety copy first, then a fresh import from the old folder. When no old folder can be read, the service does start (next point).
- **An old folder that cannot be read .** This holds for a folder whose file cannot be opened or read: it is damaged, it is no database, or it is from a newer Pulse. That folder is skipped, and its own `import_log` row has `result` 2 and the plain message. The other folders are imported and the service starts. `import.state` names the skipped folder in its optional `skipped` list (door `import.state`), so that the first screen can say it. The old folder is not changed. The rule that "the service stops" above holds in one case only: a folder that was read but failed a check of 6.5 (the new file would be wrong, so the whole import is rolled back and the service stops).
- **Every old folder is unreadable .** A 2.x file that is no database, is encrypted, is cut short, or fails on open or on the first read does not stop the first start. Pulse 3 starts with a new empty data file: the file that the start made stays and gets the mark `first_start_done`, so the next start does not import again. Each folder has its `import_log` row with `result` 2 and the plain message, as for a skipped folder. The old file is never changed, moved or deleted. `import.state` answers `failed` with `skipped` naming the folders and one plain `message`; the main screen shows one notice (texts `Unread_Title` and `Unread_Body`, 14 languages): the old history could not be read, the old file was kept as it is, a good copy can be imported later. A restart says it again from `import_log` (`skipped_folders`). Later import of a good copy, with the ways that exist now and no new screen: `import.start` reads the old folders again (a folder that reads fine now is imported; a folder that is still bad is skipped again), and `backup.restore` takes a 2.x backup zip (5.7, `src_label` `backup zip`). The notice stays until the person presses OK; a good import later makes the folder drop out of `skipped`.
- **A full disk is never "unreadable".** When the disk has no space for the private copy of an old file, or for the write, the import stops with that fault (`StoreError::is_disk_full`). It marks no folder as skipped and does not mark `first_start_done`. On the first start the half-made file is removed (or, when the removal also fails, the next start sees a file with no mark and no tracked rows and makes it again), the service does not start, writes the reason and the free bytes to the log, and tells the person in plain words (texts `Start_Failed_Title`, `Start_DiskFull_Body`, `Start_DiskFull_BodyUnknown`; `Start_Failed_Body` for any other fatal start error). When space is back, the next start imports the old folders. The old folders are not changed.
- A power cut or kill during an import: the transaction was not committed, so the file has no partial import. The next start sees no `import_log` row for the source and starts again.
- **Deleted data stays deleted** . When the file is built again from the old folder (the last step of P14's chain), the service first reads the `tombstone` rows of the newest safety copy and applies them to the new rows. Days that a person deleted, and days that retention removed, do not come back from the 2.x folder. The delete records are in the newest safety copy because a delete makes a new copy after it clears the others (5.5), and retention does not clear copies. If the safety copies cannot be read (the key is lost, 2.6), no delete record exists, and the days can come back; the product text for that case waits for stage 2 or 5.

## 7. Old local times to UTC

### 7.1 What 2.x stores

2.x stores local wall-clock time with no zone and no offset. The columns are `DateTime.Ticks` (`DateTime.Now`) [S17, S18]. Two columns are real UTC: `FocusSession.LastSeenUtc` and `TrackerHeartbeat.LastSeenUtc` (`DateTime.UtcNow`). The text `GoalLastReminder` is a round-trip ISO text from `DateTime.Now.ToString("o")`; for a local time it ends in the offset, for example `+01:00`.

### 7.2 Ticks to a number

`.NET ticks` count 100 ns steps since 0001-01-01 00:00:00. The start of 1970 is tick 621,355,968,000,000,000. So:

`ms = floor(ticks / 10,000) - 62,135,596,800,000`

For a local column this gives the **naive time** `L`: the wall clock as if it were UTC. For a UTC column it is already the Unix time in ms. A tick value below 621,355,968,000,000,000 or above 3,155,378,975,999,999,999 is not a usable time: quarantine, reason 4. (`DateTime.MinValue` is tick 0.)

### 7.3 The one function the importer needs

`offset_at(utc_ms)`: the offset in minutes of the PC's own time zone at that instant of UTC, by the rules for the year of that instant.
- Windows: `GetTimeZoneInformationForYear` gives the zone settings "for the specified year and time zone" [S13]; the offset follows from them. macOS and Linux: the system's zone database through `localtime_r`, whose `tm_gmtoff` gives the offset (from memory).
- tests use a fake `offset_at` built from a table, so the tests run on any test machine and do not depend on the test machine's zone. The table for Europe/Berlin 2026 is: offset +120 from 2026-03-29T01:00:00Z (1774746000000) to 2026-10-25T01:00:00Z (1792890000000), and +60 otherwise. I made it with Python's `zoneinfo` [S20].
- Why not call `TzSpecificLocalTimeToSystemTime`: Microsoft says that for an ambiguous or invalid local time it "treats it as daylight saving time" and that "applications requiring continuity or precision should avoid this function" [S13]. The same rule with one small function gives the same answer on all three systems.
- "Today's rules": the importer uses the rules the PC holds now, for every old date. The PC's own tables know history where the system keeps it (from memory). That is the best the PC can say.

### 7.4 The rule

Input: a naive time `L`. Output: `start_ms`, `off_min`, flags.
1. `o_b = offset_at(L - 86,400,000)` and `o_a = offset_at(L + 86,400,000)`. These are the offsets a day before and a day after, with `L` read as a UTC instant. The rule assumes at most one change in 48 hours.
2. `u_b = L - o_b * 60,000` and `u_a = L - o_a * 60,000`. `ok_b` is true when `offset_at(u_b) == o_b`. `ok_a` is true when `offset_at(u_a) == o_a`.
3. If `o_b == o_a`: `start_ms = u_b`, `off_min = o_b`. (A normal row.)
4. Else if exactly one of `ok_b`, `ok_a` is true: use that one. (A row on one side of a change.)
5. Else if both are true: the local time happened twice (clocks went back). Decide by 7.5. Flag `FOLD`.
6. Else: the local time never happened (clocks jumped forward). `start_ms = u_b`. `off_min = offset_at(start_ms)`, the offset after the change. Flag `GAP`. (7.6)
7. `end_ms = start_ms + floor((EndTicks - StartTicks) / 10,000)`. The length is exactly what 2.x counted (End minus Start on the wall clock), so every total equals 2.x.
8. Flag `SPAN` when the wall-clock dates of start and end differ, or `offset_at(end_ms) != off_min`.
9. `day = floor((start_ms + off_min * 60,000) / 86,400,000)`.
Every row also gets `IMPORTED` and `OFFSET_ASSUMED`.

The wrong way, named in the card: "converting local times with today's offset for all rows". That gives the wrong UTC for every row on the other side of a clock change from today (the example rows below, A and D, show one hour of error).

### 7.5 A local time that happened twice

The repeated hour of the autumn change, for example Berlin 25 October 2026, 02:00 to 03:00 (it happens once with offset +120 and once with +60).
- **With evidence.** Walk the rows of one table in `Id` order. Keep `prev_L`, the naive start of the last row that started in a repeated hour, and `pass2_L`, empty at first. For a row whose time is in a repeated hour:
  - if `pass2_L` is set and `L >= pass2_L`: it is the **second** time (offset +60 in Berlin);
  - else if `prev_L` is set and `prev_L > L`: the local clock went back between the two rows, so this one is the **second** time; set `pass2_L = L`;
  - else it is the **first** time (offset +120 in Berlin); set `prev_L = max(prev_L, L)`.
  - When a row is outside a repeated hour, clear both values.
  Rows are written in time order (autoincrement ids, `data.md` section 2), so the id order tells the order of events.
- **Without evidence** (only rows after the change in that hour, or one row alone): the **first** time. The reason: Microsoft's own function does the same, "treats it as daylight saving time" [S13].
- **What it cannot know.** A PC that slept through the whole repeated hour shows no backward step. Its first row after waking may really be in the second hour and is read as the first: one hour of error for that row. The flag `FOLD` marks every such row.

### 7.6 A local time that never happened

The skipped hour of the spring change, for example Berlin 29 March 2026, 02:00 to 03:00. 2.x rows cannot normally be in it. They appear if the PC's zone rules changed after the row was written, or someone set the clock by hand. The row moves forward by the length of the gap (it is read with the offset from before the change). It keeps its length. Flag `GAP`.

### 7.7 What cannot be known

- **The zone at the time.** The old file has none. A person may have moved to another country, or changed the zone. All imported rows carry `OFFSET_ASSUMED`. It means "this offset is the PC's rule today, not a measured fact".
- **Rules that changed.** If a country changed its daylight saving dates and the PC's tables do not know the old rule, rows near the change can be one hour off.
- **Which pass of a repeated hour** (7.5).
- A face can say "times from before the update follow the zone rules of this PC today" (stage 2). Day totals do not change by any of this. For every row except a GAP row, `start_ms + off_min * 60,000` is exactly the old wall time, so the row lands on the same date that 2.x gave it, and a day has the same rows and the same seconds as in 2.x.
- Not used in stage 1: `FocusSession.LastSeenUtc` could measure the offset of a focus row, because it is real UTC and 2.x keeps it near the end of a session (`FocusSessionService.cs:203, 486`) [S18]. I did not use it: it covers only a few rows a week, and it adds a rule that needs its own tests.

### 7.8 Worked examples

All examples: PC zone Europe/Berlin, rules of 2026. `offset_at` is as in 7.3.

**Example 1. A normal row.** `AppUsageSession` `Id` 7001, `AppName` `chrome`, `StartTime` 639326628000000000 (2026-12-12 09:00:00 wall clock), `EndTime` 639326631000000000 (09:05:00).
- `L = 639326628000000000 / 10,000 - 62,135,596,800,000 = 1,797,066,000,000`.
- `o_b = o_a = +60`. `start_ms = L - 3,600,000 = 1,797,062,400,000` (2026-12-12 08:00:00 UTC). `off_min = 60`.
- Length: `(639326631000000000 - 639326628000000000) / 10,000 = 300,000` ms. `end_ms = 1,797,062,700,000`.
- `day = floor((1,797,062,400,000 + 3,600,000) / 86,400,000) = 20,799`. Flags 24.

**Example 2. Rows on each side of the spring change (29 March 2026; the change is at 01:00:00 UTC).**

| Row | Wall start (ticks) | `o_b`, `o_a` | Candidates | Result |
|-----|--------------------|--------------|-----------|--------|
| A: before | 01:30:00 (639103446000000000), length 10 min | +60, +120 | `u_b` = 00:30:00 UTC (1774744200000), offset there +60: ok. `u_a` = 23:30:00 UTC the day before, offset there +60, not +120: no | `start_ms` 1774744200000, `off_min` 60, `end_ms` 1774744800000, day 20541, flags 24 |
| B: after | 03:30:00 (639103518000000000), length 10 min | +60, +120 | `u_b` = 02:30:00 UTC (1774751400000), offset there +120, not +60: no. `u_a` = 01:30:00 UTC (1774747800000), offset +120: ok | `start_ms` 1774747800000, `off_min` 120, `end_ms` 1774748400000, day 20541, flags 24 |

Wall clock says rows A and B start 2 hours apart. In UTC they start 1 hour apart (00:30 and 01:30). Today's offset (+60) for both would put B at 02:30 UTC, which is wrong by an hour.

**Example 3. A time that never happened (row G).** Wall start 02:30:00 on 29 March 2026 (639103482000000000), length 10 min. `L = 1,774,751,400,000`. `o_b = +60`, `o_a = +120`. `u_b` = 01:30:00 UTC (1774747800000): the offset there is +120, not +60: no. `u_a` = 00:30:00 UTC (1774744200000): the offset there is +60, not +120: no. Neither is right: GAP. `start_ms = u_b = 1774747800000`, `off_min = offset_at(start_ms) = 120`, `end_ms = 1774748400000`. Day 20541. Flags 8 + 16 + 64 = 88. It lands on the same instant as row B and shows as 03:30 local time.

**Example 4. A time that happened twice (autumn change, 25 October 2026; the change is at 01:00:00 UTC; the repeated hour is 02:00 to 03:00).**
- Row C, before, 01:30:00 wall: `u_b` = 23:30:00 UTC the day before (1792884600000), offset +120: ok. `u_a` = 00:30:00 UTC, offset +120, not +60: no. So `start_ms` 1792884600000, `off_min` 120.
- Row D, after, 03:30:00 wall: `u_a` = 02:30:00 UTC (1792895400000), offset +60: ok. `u_b` = 01:30:00 UTC, offset +60, not +120: no. So `start_ms` 1792895400000, `off_min` 60.
- Row E, alone, 02:30:00 wall (639284922000000000), length 10 min: `u_b` = 00:30:00 UTC (1792888200000), offset +120: ok. `u_a` = 01:30:00 UTC (1792891800000), offset +60: ok. Both are right: FOLD. No evidence: first time. `start_ms` 1792888200000, `off_min` 120, `end_ms` 1792888800000, day 20751, flags 8 + 16 + 32 = 56.
- With evidence. Four rows in `Id` order, each 10 minutes except 101 (9 minutes):

| Id | Wall start | State before the row | Decision | `start_ms` | `off_min` |
|----|-----------|---------------------|----------|-----------|-----------|
| 100 | 02:10 | `prev_L` empty | first time | 1792887000000 (00:10:00 UTC) | 120 |
| 101 | 02:50 | `prev_L` = 02:10 and 02:10 is not later than 02:50 | first time | 1792889400000 (00:50:00 UTC) | 120 |
| 102 | 02:05 | `prev_L` = 02:50, later than 02:05: the clock went back | second time, `pass2_L` = 02:05 | 1792890300000 (01:05:00 UTC) | 60 |
| 103 | 02:20 | `pass2_L` = 02:05, and 02:20 is not earlier | second time | 1792891200000 (01:20:00 UTC) | 60 |

Without the rule, rows 102 and 103 would be read as the first time and would land at 00:05 and 00:20 UTC, before the rows 100 and 101 that came earlier in time.

**Example 5. The UTC columns of 2.x.** `FocusSession.LastSeenUtc` 639326778000000000 is 2026-12-12 13:10:00 UTC. `ms = 63,932,677,800,000 - 62,135,596,800,000 = 1,797,081,000,000`. No zone is applied. The same holds for `TrackerHeartbeat.LastSeenUtc`, which is not carried. An orphan focus row: wall `StartTime` 14:00:00 (639326808000000000) gives `start_ms` 1797080400000 (13:00:00 UTC, offset +60). `LastSeenUtc` 639326787100000000 is 13:25:10 UTC, 1797081910000 ms, later than the start. So `end_ms = 1797081910000`, `completed = 0`, flags 2 + 8 + 16 = 26.

**Example 6..NET ticks to Unix milliseconds.** Tick 621,355,968,000,000,000 gives 0. Tick 639,326,628,000,000,000 gives `63,932,662,800,000 - 62,135,596,800,000 = 1,797,066,000,000`. One tick is 100 nanoseconds, so 10,000 ticks are 1 ms and the rounding drops at most 9,999 ticks (under 1 ms) per time. A sum of rounded lengths can differ from the 2.x sum by under 1 ms per row. Per app and day that is under 1 second in the worst case, so the an earlier step check of per-app seconds allows a difference of 1 second per app per day.

turns examples 1 to 6 into tests with the fake `offset_at`.

## 8. The way back (P14)

P14: a person can install Pulse 2.6.x again, and it opens its old data as before. For the days that Pulse 3 tracked, a command writes them into the old file, on request only.

### 8.1 The command

```
pulse export --for-pulse-2 [--to <2.x data folder>] [--from <yyyy-mm-dd>] [--dry-run]
```

- It is the change call `data.export_for_pulse_2` of the door (`spec/door.md` E.3). It goes through the "needs confirm" step (P2). The `pulse` command has no link to the store, so the service does the work.
- Default target: `src_path` of the latest `import_log` row of this person with `src_kind` 1 and label `Pulse` (or `Store package` if that is the only one). With no such row, `--to` is required.
- `--from` limits it to days on or after that local day. `--dry-run` prints the counts and writes nothing.
- It never runs by itself, and Pulse 3 does not write both files every day (P14).

### 8.2 Steps

1. **Is 2.x running?** On Windows, if the mutex `DigitalWellbeingPC_SingleInstance_<SID>` exists (`PulseInstance.cs:17`) [S18], or the old file is locked: stop with a plain message. Never write to a file that 2.x has open.
2. **A copy first.** Copy the old file with SQLite's backup call to `digital_wellbeing.db.before-pulse3` in the old folder. It is the one file this command adds to the old folder, and it is the person's way to undo.
3. **One transaction.** Open the old file read-write with the 2.x settings (plain, default journal, `user_version` left as it is). Write all rows in one transaction.
4. **Only rows Pulse 3 tracked.** Rows of this person with `IMPORTED` clear and `dev` = the local `dev` of this PC (the `device` row with flag 1), and with `OPEN` clear. Imported rows are already in the old file. Rows of other PCs (stage 6) are not days tracked here.
5. **Overlap check.** Skip a row if the old file already has a row of the same table whose wall-clock time overlaps it. So a second run writes nothing new, and a day that 2.x also tracked is not doubled. Count what was skipped.
6. **Report:** written, skipped because of overlap, not written (8.4).

### 8.3 Which row becomes which 2.x row

Wall-clock time of a row: `wall_start = start_ms + off_min * 60,000`, `wall_end = wall_start + (end_ms - start_ms)`. Ticks: `(wall + 62,135,596,800,000) * 10,000`. A row has one offset (section 4.5), so the wall times are always right for that row.

| Format 2 | 2.x table and columns |
|----------|-----------------------|
| `app_use` | `AppUsageSession`: `AppName` = `app.key`; `ExecutablePath` = `app.path`; `WindowTitle` NULL; `StartTime`, `EndTime` = wall ticks. (`AppName` = the key means 2.x groups it the same way, because `NormalizeKey` is idempotent [S18 `AppIdentity.cs`]. 2.x reads the display name from the program file or its own dictionary.) |
| `screen_seg` | `ScreenTimeSession`: `SessionDate` = wall date; `StartTime` = wall ticks; `DurationSeconds` = `floor((end - start) / 1000)`. Only segments of 30 s or more, as 2.x saves. |
| `day_total.screen_ms` | `ScreenTimePeriod`: for each day with Pulse 3 time: `SessionDate`, `AccumulatedActiveSeconds = floor(screen_ms / 1000)`. If the old file has a row for that date (the lowest `Id`), the number is updated only when it gets larger. If there is none, a row is inserted; `SessionStartTime` is the wall time of the first segment of the day and `LastRecordedTime` the end of the last, as ISO text with an offset. |
| `web_use` | `WebsiteUsageSession`: `BrowserProcessName` = browser `app.key`; `Hostname` = `site.host`; times as above. |
| `sound_use` | `SoundUsageSession`: times; `AvgVolume` = `avg_vol`; `EstimatedMaxSPL` = `max_spl`; `DeviceName`, `DeviceType` from `audio_device` (type 0 becomes the text `Unknown`); `WasHarmful`; `HarmfulDuration` = `harm_ms * 10,000` ticks; `ActualListeningDuration` = `listen_ms * 10,000` ticks. |
| `focus_session` | `FocusSession`: times; `PlannedDurationMinutes`; `EnforcementLevel`; `Completed`; `DistractionWarnings`; `DistractionOverrides`; `SessionDate` = wall date of the start; `LastSeenUtc` = the end as UTC ticks. |

### 8.4 What cannot be written back

- **Settings, goals, limits and categories.** Not written. The old app keeps its own. The command is for days of tracking (P14).
- **Deletes.** A delete in Pulse 3 does not delete anything in the old file. A tombstone has no 2.x form. (See section 5.5 and finding 5.)
- **Totals** `day_app`, `day_site` and the other columns of `day_total`: 2.x makes them from rows.
- **The zone and the offset.** 2.x has no place for them. A row after a daylight saving change shows a wall-clock jump of one hour in 2.x, which is what 2.x itself does.
- **Display names** of apps. 2.x makes its own.
- **Flags, row ids, quarantine rows, rows still open.**
- **Rows under 30 s** as `ScreenTimeSession` segments. They count in the day total.
- **Per-row program paths.** A format 2 row has only the app's last path. Every written row gets that path.
- The old file is plain. The rows written back are no longer under the lock. The command says so before it asks for the confirm.

## 9. Size estimate

### 9.1 The assumptions

All numbers in the first table are guesses. I could not find a measured rate in the 2.x notes. They say 2.x writes one app row for each change of front app, plus a 5 minute extra row for the same app (`tracking.md` section 2); they do not say how many switches a person makes.

| Assumption | Value | Basis |
|-----------|-------|-------|
| Person | one person, one PC, one year (365 days) | the "normal user" of the card |
| Active screen time | 7 hours a day, every day | guess |
| App switches | 60 an hour, so about 420 app rows a day | guess. A "switch" is one change of front app. |
| Distinct apps in the year | 25 (a few used a lot) | guess |
| Screen segments | about 15 a day | guess |
| Sound sessions | 2 to 7 a day | guess |
| Focus sessions | 0 to 3 a day | guess |
| Website rows | none (off by default in 2.x). If on: about 150 a day, 40 sites | guess |
| Totals | `day_total` 1 row a day; `day_app` about 25 rows a day | follows from the above |

### 9.2 The method (measured)

I built the usage and totals tables of section 3 in SQLite 3.54.1 (the same columns, types, `STRICT`, `WITHOUT ROWID`, and the partial indexes), filled one year with the assumptions above (fixed random seed, rows in the order they close, one counter), and read `page_count * 4096` [S20]. SQLCipher and SQLite3 Multiple Ciphers keep 80 bytes of each 4096 byte page for the IV and the check value [S7], so the file with the lock is the plain size times 4096 / 4016, about 2 % more. I added that. The small tables (`app`, `site`, `meta`,...) are a few KB and are not counted. The test used no real encryption; U5 in section 2.4 measures the real file. The test script is not kept in the repo (the card allows one file); the method above is enough to repeat it.

### 9.3 Bytes per row (measured, 60 switches an hour, plain file)

| Table | Rows in the year | Bytes per row (page overhead included) |
|-------|------------------|-----------------------------------------|
| `app_use` | 145,146 | 39.5 |
| `screen_seg` | 5,268 | 38 |
| `sound_use` | 1,660 | 69 |
| `focus_session` | 480 | 51 |
| `web_use` (if on) | 54,064 | 41 |
| `day_app` | 9,058 | 18.5 |
| `day_total` | 365 | 56 |

A usage index on `(user_id, day)` added 18 bytes to each `app_use` row, 2.63 MB in the year (29 % of the file). Because no face needs a day list of app rows (the totals answer today, week, top apps and category split), **format 2 has no such index** (sections 3.4 and 5). It can be added later without a new format version.

### 9.4 The result against the 5 MB bar

The bar is the plan's section 5: "5 MB or less per year of normal use", measured as "the file size after one synthetic year".

| App switches an hour | App rows a day | File after one year, with the lock |
|----------------------|----------------|-----------------------------------|
| 20 | 140 | 2.44 MB |
| 40 | 280 | 4.47 MB |
| **60 (my guess)** | **420** | **6.40 MB** |
| 100 | 700 | 10.30 MB |
| 60, with website tracking on | 420 + 150 | 8.92 MB |

**The bar holds only up to about 45 switches an hour** (a straight line between the 40 and 60 rows gives 5.0 MB at 45.5). At my guess of 60 an hour it fails by 1.4 MB (28 %). I cannot say that the bar holds. I also cannot say that my guess is right.

With and without the small integer ids (same rows, same totals, 60 an hour, plain file):
- With ids (format 2): 6.27 MB.
- Without ids (each row holds the 16 byte person id, the 16 byte device id and the app key as text): 12.31 MB.
- So the ids save 49 % of the file. This is the "depends on the small-number ids of P3" of the plan.
- For comparison, a model of the 2.x layout (text name and path in each row, tick numbers, the 5 minute extra rows): 19.05 MB for the same use. This is a rough model, not a measurement of a real 2.x file.

What else is on disk (not part of the bar): the WAL file (at most 4 MB after a checkpoint, section 2.5), the key files, the logs, and **seven safety copies, each as big as the file**. After a year at 60 an hour the folder is about 6.4 MB + 7 x 6.4 MB + 4 MB = 55 MB. With "keep for ever", it grows by 6.4 MB a year and by 45 MB more for the copies.

Ways to make the bar hold, none taken: (a) store the length in place of `end_ms`, 3 bytes less per row (7 %); the card says "start and end"; (b) join rows of the same app that are less than 2 seconds apart, as 2.x does for its switch counts (`AppUsageMetrics`, `data.md` section 13); it changes what a row is, so it is the maintainer's choice (D3); (c) correct the bar. My recommendation: keep 5 MB as the target and let an earlier step decide by measuring the real rows a day. Read the number from the maintainer's own 2.x file (question 6 of the plan, needs his yes). If the real rate is above 45 an hour, correct the bar in section 5 of the plan with the measured number, as that section says.

## 10. The intent check: every 2.x table, column and settings key, and where it lands

Source of the list: the project notes sections 2, 3 and 4, checked against the 2.x code (section 6.2). The code has nothing that the notes missed: 10 tables, 67 columns, 10 indexes, 38 `settings.json` keys, 1 `theme.json` key, 4 `UserSettings` keys. "Not carried" always gives the reason.

| No. | Kind | 2.x item | Where it lands in format 2, or why it is not carried |
|-----|------|----------|-------------------------------------------------------|
| 1 | table | Table AppUsageSession | Lands in: app_use (rows), app (names), day_app and day_total (totals). |
| 2 | column | AppUsageSession.Id | Not carried as an id. Format 2 makes a new row id (dev, seq). The 2.x Id order is used for the first-row rules (app name) and for the repeated-hour rule (section 7.5). Quarantined rows keep it in `src_id`. |
| 3 | column | AppUsageSession.AppName | `app.name` of the first row of the key group. When `ExecutablePath` is blank it also gives `app.key`. |
| 4 | column | AppUsageSession.ExecutablePath | `app.path` (path of the last row of the group). Part of `app.key`. |
| 5 | column | AppUsageSession.WindowTitle | Not carried, because window titles are not part of Pulse 3 (D7, privacy). 2.x writes NULL here; test data may hold text. Also left out of quarantine rows. |
| 6 | column | AppUsageSession.StartTime | `app_use.start_ms`, `app_use.off_min`, `app_use.day`, and the flags (section 7). |
| 7 | column | AppUsageSession.EndTime | `app_use.end_ms` = start_ms + (EndTime - StartTime), so the duration is exactly what 2.x counts. |
| 8 | table | Table ScreenTimePeriod | Lands in: day_total. |
| 9 | column | ScreenTimePeriod.Id | Not carried. The lowest Id per date decides which row is the day total; later rows go to quarantine (reason 3). |
| 10 | column | ScreenTimePeriod.SessionDate | `day_total.day`. Text that is not `yyyy-MM-dd` goes to quarantine (reason 8). |
| 11 | column | ScreenTimePeriod.SessionStartTime | Not carried, because 2.x calls it "for compatibility", never uses it for a total, and it holds mixed formats. |
| 12 | column | ScreenTimePeriod.LastRecordedTime | Not carried, same reason as SessionStartTime. |
| 13 | column | ScreenTimePeriod.AccumulatedActiveSeconds | `day_total.imp_ms` and `day_total.screen_ms` (seconds times 1000). |
| 14 | table | Table ScreenTimeSession | Lands in: screen_seg. |
| 15 | column | ScreenTimeSession.Id | Not carried as an id (new row id). |
| 16 | column | ScreenTimeSession.SessionDate | Checked against the date of StartTime. The day of the row is the date of StartTime. A difference is counted in `import_log.counts` (`moved_day`). |
| 17 | column | ScreenTimeSession.StartTime | `screen_seg.start_ms`, `off_min`, `day`, flags (section 7). |
| 18 | column | ScreenTimeSession.DurationSeconds | `screen_seg.end_ms` = start_ms + DurationSeconds * 1000. A value below 0 or above 86400 goes to quarantine (reason 5). |
| 19 | table | Table SoundUsageSession | Lands in: sound_use, audio_device. |
| 20 | column | SoundUsageSession.Id | Not carried as an id. |
| 21 | column | SoundUsageSession.StartTime | `sound_use.start_ms`, `off_min`, `day`, flags. |
| 22 | column | SoundUsageSession.EndTime | `sound_use.end_ms` = start_ms + (EndTime - StartTime). |
| 23 | column | SoundUsageSession.AvgVolume | `sound_use.avg_vol`, unchanged. |
| 24 | column | SoundUsageSession.EstimatedMaxSPL | `sound_use.max_spl`, unchanged. |
| 25 | column | SoundUsageSession.DeviceName | `audio_device.name`; the row points to it with `audio_id`. |
| 26 | column | SoundUsageSession.DeviceType | `audio_device.type`: Headphones 1, Earphones 2, Headsets 3, Speakers 4, anything else 0. |
| 27 | column | SoundUsageSession.WasHarmful | `sound_use.was_harmful`. |
| 28 | column | SoundUsageSession.HarmfulDuration | `sound_use.harm_ms` = ticks / 10,000, rounded down. |
| 29 | column | SoundUsageSession.ActualListeningDuration | `sound_use.listen_ms` = ticks / 10,000, rounded down. |
| 30 | table | Table UserSettings | Lands in: setting (goal keys). |
| 31 | column | UserSettings.Key | Chooses the new key: ScreenTimeGoal to `goal.minutes`, GoalNotificationsEnabled to `goal.notify`, GoalRemindEveryMinutes to `goal.remind_every_min`, GoalLastReminder to `device.goal.last_reminder_ms`. Any other key (none exists in 2.6.0) goes to quarantine (reason 4) with `src_key`. |
| 32 | column | UserSettings.Value | `setting.value`, read as the 2.x code reads it (section 6.4). |
| 33 | table | Table FocusSession | Lands in: focus_session. |
| 34 | column | FocusSession.Id | Not carried as an id. |
| 35 | column | FocusSession.StartTime | `focus_session.start_ms`, `off_min`, `day`, flags. |
| 36 | column | FocusSession.EndTime | `focus_session.end_ms` = start_ms + (EndTime - StartTime). NULL: the session is closed at import (section 6.3). |
| 37 | column | FocusSession.PlannedDurationMinutes | `planned_min`. |
| 38 | column | FocusSession.EnforcementLevel | `level`. |
| 39 | column | FocusSession.Completed | `completed`. |
| 40 | column | FocusSession.DistractionWarnings | `warnings`. |
| 41 | column | FocusSession.DistractionOverrides | `overrides`. |
| 42 | column | FocusSession.SessionDate | Not carried, because it is the date of creation and format 2 derives `day` from the start. |
| 43 | column | FocusSession.LastSeenUtc | Used only for a row with NULL EndTime (it gives the closing time) and as a check of the offset (section 7.7). Not carried as a column: a closed row needs no last-seen time. 2.x may hold `DateTime.MinValue` here. |
| 44 | table | Table AppCategory | Lands in: app_category (+ app). |
| 45 | column | AppCategory.Id | Not carried. |
| 46 | column | AppCategory.AppIdentifier | Normalized with the 2.x rule, then `app.key`; the row points to it with `app_id`. Rows that collapse to one key: the newest `LastUpdated` stays, the others go to quarantine (reason 6). |
| 47 | column | AppCategory.AppName | `app.name`, only when the app is new in `app`. |
| 48 | column | AppCategory.ExecutablePath | `app.path`, only when the app is new in `app`. |
| 49 | column | AppCategory.Category | `category`. |
| 50 | column | AppCategory.Source | `source`. |
| 51 | column | AppCategory.LastUpdated | `changed_ms` (local ticks turned into UTC with the rule of section 7; `changed_dev` is this device). |
| 52 | table | Table AppLimit | Lands in: app_limit (+ app). |
| 53 | column | AppLimit.Id | Not carried. |
| 54 | column | AppLimit.AppIdentifier | `app.key` (stored lower case as it is; see section 6.4 for a key that is not normalized); the row points to it with `app_id`. |
| 55 | column | AppLimit.AppName | `app.name`, only when the app is new. |
| 56 | column | AppLimit.ExecutablePath | `app.path`, only when the app is new. |
| 57 | column | AppLimit.IsEnabled | `enabled`. |
| 58 | column | AppLimit.DailyLimitMinutes | `daily_min`. |
| 59 | column | AppLimit.ScheduleEnabled | `sched_on`. |
| 60 | column | AppLimit.ScheduleStartHour | `sched_sh`. |
| 61 | column | AppLimit.ScheduleStartMinute | `sched_sm`. |
| 62 | column | AppLimit.ScheduleEndHour | `sched_eh`. |
| 63 | column | AppLimit.ScheduleEndMinute | `sched_em`. |
| 64 | column | AppLimit.EnforcementLevel | `level`. |
| 65 | column | AppLimit.RemindEveryMinutes | `remind_min` (NULL stays NULL = 15). |
| 66 | column | AppLimit.LastUpdated | `changed_ms`. |
| 67 | table | Table WebsiteUsageSession | Lands in: web_use, site. |
| 68 | column | WebsiteUsageSession.Id | Not carried as an id. |
| 69 | column | WebsiteUsageSession.BrowserProcessName | `app` row with key = NormalizeKey(name); `web_use.app_id`. |
| 70 | column | WebsiteUsageSession.Hostname | `site.host`; `web_use.site_id`. |
| 71 | column | WebsiteUsageSession.StartTime | `web_use.start_ms`, `off_min`, `day`, flags. |
| 72 | column | WebsiteUsageSession.EndTime | `web_use.end_ms` = start_ms + (EndTime - StartTime). |
| 73 | table | Table TrackerHeartbeat | Not carried as a table: see the four columns. |
| 74 | column | TrackerHeartbeat.TrackerName | Not carried, because it is a health note of the running 2.x app that nothing reads to repair data (tracking.md section 4). Pulse 3 keeps `end_ms` of open rows and the service's own health state. |
| 75 | column | TrackerHeartbeat.LastSeenUtc | Not carried, same reason. |
| 76 | column | TrackerHeartbeat.TickCount | Not carried, same reason. |
| 77 | column | TrackerHeartbeat.LastError | Not carried, same reason. |
| 78 | index | idx_appusage_start (AppUsageSession.StartTime) | Not carried. Format 2 has no day index on usage tables (section 9); the small `app_use_open` index serves crash repair. |
| 79 | index | idx_screenperiod_date (ScreenTimePeriod.SessionDate) | Not carried. `day_total` has its own primary key (user_id, day). |
| 80 | index | idx_screensession_date (ScreenTimeSession.SessionDate) | Not carried (same as idx_appusage_start). |
| 81 | index | idx_sound_start (SoundUsageSession.StartTime) | Not carried (same as idx_appusage_start). |
| 82 | index | idx_focus_start (FocusSession.StartTime) | Not carried (same as idx_appusage_start). |
| 83 | index | idx_focus_date (FocusSession.SessionDate) | Not carried (same as idx_appusage_start). |
| 84 | index | idx_website_hostname_start (WebsiteUsageSession.Hostname, StartTime) | Not carried. `day_site` answers per-site questions. |
| 85 | index | AppCategory index on AppIdentifier (from [Indexed]) | Replaced by the primary key (user_id, app_id). |
| 86 | index | AppLimit index on AppIdentifier (from [Indexed]) | Replaced by the primary key (user_id, app_id). |
| 87 | index | WebsiteUsageSession index on Hostname (from [Indexed]) | Not carried (same as idx_website_hostname_start). |
| 88 | pragma | PRAGMA user_version (1 in 2.6.0, 0 in older files) | Read and checked, not carried. Format 2 has its own `user_version` 2 (the only place that holds the format number). |
| 89 | settings.json key | settings.json Theme | Not carried, because settings.json Theme is not read by the 2.x app (it reads theme.json). The value of theme.json is carried instead. |
| 90 | settings.json key | settings.json LaunchAtStartup | `device.os.launch_at_login` (INTEGER 0/1, default 0). |
| 91 | settings.json key | settings.json CloseToTray | `ui.close_to_tray` (INTEGER 0/1, default 1). |
| 92 | settings.json key | settings.json CloseToTrayHintShown | `ui.close_to_tray_hint_shown` (INTEGER 0/1, default 0). |
| 93 | settings.json key | settings.json WindowsFocusIntegrationEnabled | `device.os.windows_focus_link` (INTEGER 0/1, default 1). |
| 94 | settings.json key | settings.json HearingDeviceTypeOverride | `hearing.device_type` (TEXT, default NULL (detect)). |
| 95 | settings.json key | settings.json HearingAlertsEnabled | `hearing.alerts` (INTEGER 0/1, default 1). |
| 96 | settings.json key | settings.json HarmfulThreshold | `hearing.threshold_db` (REAL, default 75.0). |
| 97 | settings.json key | settings.json Language | `ui.language` (TEXT, default '' (follow the system)). |
| 98 | settings.json key | settings.json UpdateMode | `update.mode` (TEXT, default DownloadAndAsk). |
| 99 | settings.json key | settings.json LastNotifiedUpdateVersion | `device.update.last_notified` (TEXT, default ''). |
| 100 | settings.json key | settings.json AutoInstallVersion | `device.update.auto_install` (TEXT, default ''). |
| 101 | settings.json key | settings.json WebsiteTrackingEnabled | `track.websites` (INTEGER 0/1, default 0). |
| 102 | settings.json key | settings.json BreakReminder_Enabled | `rule.break.enabled` (INTEGER 0/1, default 0). |
| 103 | settings.json key | settings.json BreakReminder_Interval | `rule.break.interval_min` (INTEGER, default 20). |
| 104 | settings.json key | settings.json BreakReminder_Sound | `rule.break.sound` (INTEGER 0/1, default 1). |
| 105 | settings.json key | settings.json Focus_EnforcementLevel | `rule.focus.level` (INTEGER, default 0). |
| 106 | settings.json key | settings.json Focus_DefaultDuration | `rule.focus.default_min` (INTEGER, default 25). |
| 107 | settings.json key | settings.json Focus_BlockEntertainment | `rule.focus.block_entertainment` (INTEGER 0/1, default 1). |
| 108 | settings.json key | settings.json Focus_AllowWorkApps | `rule.focus.allow_work` (INTEGER 0/1, default 1). |
| 109 | settings.json key | settings.json Focus_SoundOnComplete | `rule.focus.sound_on_complete` (INTEGER 0/1, default 1). |
| 110 | settings.json key | settings.json FirstRunCompleted | `ui.first_run_done` (INTEGER 0/1, default 0). |
| 111 | settings.json key | settings.json RetentionMonths | `retention.months` (INTEGER, default 12). |
| 112 | settings.json key | settings.json LastRetentionPurgeDay | `device.retention.done_day` (INTEGER, default 0). |
| 113 | settings.json key | settings.json WindDown_Enabled | `rule.winddown.enabled` (INTEGER 0/1, default 0). |
| 114 | settings.json key | settings.json WindDown_StartHour | `rule.winddown.start_hour` (INTEGER, default 21). |
| 115 | settings.json key | settings.json WindDown_StartMinute | `rule.winddown.start_minute` (INTEGER, default 0). |
| 116 | settings.json key | settings.json WindDown_EndHour | `rule.winddown.end_hour` (INTEGER, default 7). |
| 117 | settings.json key | settings.json WindDown_EndMinute | `rule.winddown.end_minute` (INTEGER, default 0). |
| 118 | settings.json key | settings.json WindDown_ShowNotification | `rule.winddown.show_notification` (INTEGER 0/1, default 1). |
| 119 | settings.json key | settings.json WindDown_ShowVisualCue | `rule.winddown.show_visual_cue` (INTEGER 0/1, default 1). |
| 120 | settings.json key | settings.json WindDown_VisualStyle | `rule.winddown.visual_style` (INTEGER, default 0). |
| 121 | settings.json key | settings.json WindDown_VisualOpacity | `rule.winddown.visual_opacity` (REAL, default 0.3). |
| 122 | settings.json key | settings.json WindowLeft | Not carried, because the window position belongs to the 2.x window. The Pulse 3 screen is a new design. |
| 123 | settings.json key | settings.json WindowTop | Not carried, because same as WindowLeft. |
| 124 | settings.json key | settings.json WindowWidth | Not carried, because same as WindowLeft. |
| 125 | settings.json key | settings.json WindowHeight | Not carried, because same as WindowLeft. |
| 126 | settings.json key | settings.json WindowMaximized | Not carried, because same as WindowLeft. |
| 127 | theme.json key | theme.json Mode | `ui.theme` (Light, Dark or Auto). |
| 128 | UserSettings key | UserSettings ScreenTimeGoal | `goal.minutes` (INTEGER, default no row = no goal). |
| 129 | UserSettings key | UserSettings GoalNotificationsEnabled | `goal.notify` (INTEGER 0/1, default 1). |
| 130 | UserSettings key | UserSettings GoalRemindEveryMinutes | `goal.remind_every_min` (INTEGER, default 0). |
| 131 | UserSettings key | UserSettings GoalLastReminder | `device.goal.last_reminder_ms` (INTEGER (UTC ms), default no row). |
| 132 | file or folder | digital_wellbeing.db | Read through SQLite's backup call into memory, never opened for writing. All tables above come from it. |
| 133 | file or folder | digital_wellbeing.db-wal and -shm (a copy is made when they exist) | Not carried as files. If they exist the importer works on a private copy of the three files (section 6.2), so that nothing in the old folder changes. |
| 134 | file or folder | digital_wellbeing.db-journal (a hot journal) | Same as the -wal file: the importer works on a private copy. |
| 135 | file or folder | settings.json | Source of the 38 keys above. |
| 136 | file or folder | settings.json.bak | Read only when settings.json is empty or damaged, as 2.x does. Not carried as a file. |
| 137 | file or folder | theme.json | Source of `ui.theme`. |
| 138 | file or folder | live.json | Not carried, because it is a snapshot of a running 2.x app that is at most 2 minutes old. |
| 139 | file or folder | logs/digitalwellbeing_yyyy-MM-dd.log | Not carried, because 2.x logs hold app names (D7). Pulse 3 starts its own logs. |
| 140 | file or folder | pulse-backup-yyyy-MM-dd_HHmmss.zip (its manifest.json, digital_wellbeing.db, settings.json) | Not in the data folder; a person keeps them where they like. Stage 2 can restore one by unpacking it into a private scratch folder and running this same importer (src_label `backup zip`). Not read by the first-start import. |
| 141 | file or folder | CSV export files (ScreenTimePeriods.csv, AppUsageSessions.csv, SoundUsageSessions.csv, FocusSessions.csv) | Not carried, because they are copies of data the importer reads from the database. |
| 142 | file or folder | Folder `Digital Wellbeing` next to `Pulse` (the old name) | A second source. Imported and joined (section 6.6). |
| 143 | file or folder | Store package folder (`%LocalAppData%\Packages\...\LocalCache\Local\Pulse`) | A source of the same kind as the `Pulse` folder (section 6.1). It is read only if the Pulse 3 program can reach it. |
| 144 | file or folder | PULSE_DATA_DIR (environment variable of 2.x) | Not carried. Pulse 3 has its own test switches in development builds only (P10). A person's 2.x folder moved with this variable is found only when they point the importer at it. |
| 145 | code, not data | Built-in category dictionary (23 Work keys, 10 Entertainment keys) in CategoryRuleService | Not stored in 2.x, so there is nothing to import. Pulse 3 carries the same dictionary in the core. |
| 146 | code, not data | Registry values (Run key, `Digital Wellbeing` to `Pulse` move) | Startup settings of Windows, not data. Stage 2. |
| 147 | code, not data | Single-instance mutex and exit events (`DigitalWellbeingPC_*_<SID>`) | Not data. The `pulse export --for-pulse-2` command uses the mutex name only to see if 2.x runs (section 8). |

The stage 0 reviewer checked 10 entries of this table against the 2.x code. Nine matched. The tenth was the `ScreenTimeGoal` above 1440, which 2.x reads as it is; the import carries it unchanged now (6.4).

**Count: 147 entries.** 10 tables, 67 columns, 10 indexes, 1 `user_version` pragma, 38 `settings.json` keys, 1 `theme.json` key, 4 `UserSettings` keys, 13 files and folders, 3 items that are code and not data. No entry is missing. Of the 67 columns, the ones not carried are: `AppUsageSession.WindowTitle`, `ScreenTimePeriod.SessionStartTime`, `ScreenTimePeriod.LastRecordedTime`, `FocusSession.SessionDate`, `FocusSession.LastSeenUtc` (used only to close an orphan row), and the 4 columns of `TrackerHeartbeat`. The `Id` columns are replaced by new row ids and are kept in quarantine rows. Of the 38 `settings.json` keys, 32 land in `setting` and 6 are not carried (`Theme` and the five `Window...` keys).

## 11. The proposals and the verdict of the

The choices that this document proposed, each with the verdict of the review . The number in brackets is the section. The mark `PROPOSED` stays in the text only for the points that wait for stage 2 or 5: the Store uninstall (5), the light uninstaller (32) and the text when a key is lost (plan problem 6).

1. **[1.1]** Windows light version folder `%LocalAppData%\Pulse3` (the plan's name is the 2.x data folder). Verdict: Settled on 2026-12-13 .
2. **[1.1]** Linux full install data folder `/var/opt/pulse` (the plan's `/var/lib/pulse` breaks the FHS rule for `/opt`); light version honours `$XDG_DATA_HOME`. Verdict: Settled on 2026-12-13 .
3. **[1.1]** Windows `C:\ProgramData\Pulse` is made with a protected access list: SYSTEM and Administrators only. Verdict: Accepted by the.
4. **[1.1]** macOS folder keeps the name `Pulse` (Apple's convention is the bundle identifier). Verdict: Accepted by the.
5. **[1.2]** Store version: the uninstaller cannot keep data (Windows removes it); offer "back up before uninstall" in stage 2. The maintainer decides if the Pulse 3 listing is the same package as 2.x. Verdict: Waits for stage 2 or 5 (the decides).
6. **[1.3]** File and folder names inside the data folder: `pulse.key`, `pulse.key.bak`, `safety/`, `logs/`, `import-tmp/`; key file layout `PULSEK01` plus 32 bytes; a second copy of the key. Verdict: Accepted by the.
7. **[2.3]** Encryption library: SQLite3 Multiple Ciphers, built by Pulse, linked into rusqlite, cipher `sqlcipher` with default parameters (the SQLCipher 4 layout). This replaces "rusqlite with SQLCipher" in plan section 10 and needs the maintainer's yes (D9). Verdict: Settled: the maintainer said.
8. **[2.4]** The tests U1 to U8, and U1 added to an earlier step as a build probe. Verdict: Accepted by the.
9. **[2.5]** The open statements, including `journal_size_limit = 4 MB`, `busy_timeout = 5000`, `PRAGMA quick_check` only after an unclean stop, no `locking_mode = EXCLUSIVE`. Verdict: Accepted by the.
10. **[2.6]** The key was proposed to be made with SQLite's `randomblob(32)` so that no new library is needed. Verdict: **Rejected** by the. The key comes from `/dev/urandom` through the standard library on macOS and Linux, and from `BCryptGenRandom` through `windows-sys` on Windows. Neither needs a new library (2.6).
11. **[3.2]** Row id is `(dev, seq)`: `dev` was proposed as 23 bits taken from the device UUID, and `seq` as 40 bits from one counter shared by all usage tables and `tombstone`, reserved in blocks of 64. The JSON form was the text `"dev:seq"`, and a clash of device numbers was to be fixed at link time by renumbering the later PC. The review changed `dev` and removed the renumbering. Verdict: Accepted with a fix: `dev` is local to the file, `device.uuid` is the global name, and the JSON form is `"<dev>:<seq>"` in both documents (3.2). The renumbering at link time is deleted.
12. **[3.3]** The flag bits of usage rows. Verdict: Accepted by the.
13. **[3.4]** The 21 tables, all column names and types (the card says the  fixes them); `STRICT`, `WITHOUT ROWID`; a device name is not stored unless the person gives one; `site` and `audio_device` as small tables; the `meta` keys. Verdict: Accepted with a fix: the 21 tables, with `dev` in the key of `day_total`, `day_app` and `day_site` (3.4) and `scope_dev` in `tombstone` (3.4).
14. **[3.4]** No day index on usage tables (section 9). One partial unique index per usage table finds the open row. Verdict: Accepted by the.
15. **[3.5]** The key catalogue of settings, including which keys are `device.` (never sent to other PCs) and which are scope M (this PC). Verdict: Accepted with a fix: `update.mode` needs an admin to change it in system mode, and `retention.months` is scope M (3.5).
16. **[3.6]** Totals are kept in ms. `imp_ms` holds the part of a day that came from a 2.x `ScreenTimePeriod` row. Imported segments do not add to `screen_ms`. Verdict: Accepted by the.
17. **[4.1]** A test build puts a trigger on each usage table that rejects `UPDATE` of a closed row. Verdict: Accepted by the.
18. **[4.2]** The open row is inserted with `end_ms = start_ms` and the OPEN flag; `end_ms` is the last-seen time; one commit every 10 s for all open rows. Verdict: Accepted by the.
19. **[4.3]** Crash repair closes every open row, whatever its day (2.x repairs only today's focus rows). Verdict: Accepted by the.
20. **[4.4]** Format 2 still cuts rows at local midnight. Verdict: Accepted with a fix: the four tables are cut at midnight, `focus_session` is never cut (4.4).
21. **[4.5]** A change of offset closes the open rows, so one row has one offset. Verdict: Accepted by the.
22. **[5.1]** Retention runs at start and then once per local day after 03:00; one merged retention tombstone per person; `VACUUM` only if rows were removed. Verdict: Accepted by the.
23. **[5.4]** "Forget today" is a range delete of today plus a restart of the live state. Verdict: Accepted by the.
24. **[5.5]** Delete range and delete all remove all safety copies; forget today removes today's copies; retention does not (so data lives up to 7 more days). Verdict: Settled by the, : a delete also clears the safety copies, a rebuild applies the delete records of the newest copy, and Pulse asks once if the Pulse 2 data should go too (5.5, 6.8).
25. **[5.6]** Sweep of unused rows of `app`, `site` and `audio_device` after a delete or retention. Verdict: Accepted by the.
26. **[6.1]** The service finds the old folder from the verified identity, never from a path in a message. Verdict: Accepted by the.
27. **[6.2]** Work on a private copy when a `-wal` or `-journal` file exists; in-memory copy, or a plain file in `import-tmp/` above 256 MB. Verdict: Accepted by the.
28. **[6.3]** Import rules: first name and last path of an app group; `ScreenTimeSession` rows add only to `segs`; days with segments and no period row keep 0 screen time; reversed focus rows go to quarantine; orphan focus rows are closed for every day; a limit key that is not normalized is kept and counted. Verdict: Accepted by the.
29. **[6.4]** `changed_ms` of imported settings is the file time; machine-scope keys are set only if the PC has no value. Verdict: Accepted by the.
30. **[6.6]** The join of two old folders: order, exact-duplicate rule, the overlap test with a 1 second limit, keep the bigger day and quarantine the other, add the two `ScreenTimePeriod` values when there is no overlap, the later source wins for settings. Verdict: Settled by the, : the two old folders are joined (6.6).
31. **[6.7]** The user-mode to system-mode import: keep the rows by device uuid and `seq`, take over the device, merge small tables by value, recompute totals and compare. Verdict: Accepted with a fix: follow the local `dev` and `device.uuid` of 3.2 (6.7 step 4).
32. **[6.7]** The user-mode folder is left as it is, and the light version's uninstaller offers to remove it. Verdict: Waits for stage 2 or 5 (the decides).
33. **[7.3]** The system part gives one function, `offset_at(utc_ms)`; the importer does not call `TzSpecificLocalTimeToSystemTime`. Verdict: Accepted by the.
34. **[7.5]** The repeated-hour rule with the evidence of the `Id` order; first time when there is no evidence. Verdict: Accepted by the.
35. **[7.6]** The skipped-hour rule: move forward by the gap. Verdict: Accepted by the.
36. **[7.7]** `FocusSession.LastSeenUtc` is not used to measure the offset in stage 1. Verdict: Accepted by the.
37. **[7.8]** The an earlier step check of per-app seconds allows 1 second per app per day for the rounding of ticks to ms. Verdict: Accepted by the.
38. **[8]** The way back: default target, the copy `digital_wellbeing.db.before-pulse3`, the 2.x-running check, only own-device rows with IMPORTED clear, the overlap skip, `AppName` written as the key, segments of 30 s or more, settings and deletes not written, a warning that the old file is plain. Verdict: Accepted with a fix: the call is the door call `data.export_for_pulse_2` (8.1).
39. **[9.3]** Usage tables are built without a day index to fit the bar as far as possible. Verdict: Accepted by the.

## 12. Findings against the plan

These are points where the plan, as written, cannot work, or two parts of it disagree. Each has the fix I recommend.

1. **The light-version path of P13 is the 2.x data folder.** On Windows, 2.x keeps its file in `%LocalAppData%\Pulse`. P13 gives Pulse 3 the same folder. Then "unchanged" (P14) is false, the an earlier step hash check fails, and "remove everything" in the uninstaller can delete the 2.x data. Fix: `%LocalAppData%\Pulse3`. an earlier step should also print where 2.x installs its program, because Velopack may use the same folder name.
2. **The Linux pair `/opt/pulse` and `/var/lib/pulse` breaks the Linux rule.** The FHS says variable data of an `/opt` package goes to `/var/opt` [S14]. Fix: `/var/opt/pulse`.
3. **P4 as written (SQLCipher through rusqlite) cannot be built for Windows in the Mac test setup.** The OpenSSL source build for a Windows target needs `nmake` [S11]. an earlier step and risk R8 build Windows programs in a macOS test machine with `cargo xwin`, which has no `nmake`. SQLCipher with OpenSSL also adds a second large library, which P12 says to avoid. Fix: section 2.3. It changes the library list of, so it needs the maintainer's yes (D9). Add the build probe U1 to.
4. **The 5 MB per year bar of plan section 5 cannot be shown to hold.** It holds up to about 45 app switches an hour. At a guessed 60 an hour the file grows 6.4 MB a year (section 9). Fix: keep it as a target, read the real rows a day from a real 2.x file, and correct the bar with the measured number in an earlier step.
5. **P14 and "the person owns it, delete at any time" disagree.** (Settled by the  see 5.5 and 6.8.) Pulse 3 never deletes the old 2.x folder, so a delete in Pulse 3 leaves a plain copy of the data in 2.x, and seven safety copies keep it for up to 7 days. Fix: tell the person plainly, and give a separate, deliberate action "also delete my Pulse 2 data" that the person starts (never an agent). The old folder is not encrypted, as question 4 of the plan says.
6. **P14's recovery chain fails when the key file is lost.** (The product text waits for stage 2 or 5.) The safety copies use the same key, so "first try the safety copy" does not help. P13's "it cannot get lost" holds only while the key file exists. Fix: the second key copy (1.3) and the plain words in the product (2.6).
7. **The Store version cannot offer "keep my data" at uninstall.** (Waits for stage 2 or 5.) Windows removes the package's redirected data [S13]. Whether Pulse 3 can read the 2.x Store data at all depends on whether it is the same package (1.2). The maintainer decides.
8. **The system part contract of an earlier step lacks one item.** The importer needs `offset_at(utc_ms)`: the offset of the PC's zone at an instant (7.3). Add it to P5 and an earlier step.
9. **Section 9 table A lacks the differences that the import causes.** Add: A10: 2.x counts rows longer than 24 h that were written by old builds, Pulse 3 puts them in quarantine (fixes this; the effect is small). A11: the 2.x "last week" sum counts a second `ScreenTimePeriod` row of the same date; Pulse 3 counts the first only. A12: 2.x does not hide a focus row whose end is before its start; Pulse 3 cannot store it. an earlier step must also compare the app display name and path, because the import keeps the first name and the last path of a group (6.3).
10. **The an earlier step intent line "old rows = new rows + quarantine rows" is not complete.** (Accepted by the review; the plan card has the new line.) It must read: read = carried + quarantined + merged + dropped by design (the four `TrackerHeartbeat` columns and rows, and settings that are not carried), with the counts in `import_log.counts` (6.5).
11. **P7's 10 second note writes about 35 to 100 MB a day into the WAL for a PC in constant use (1 to 3 pages of 4 KB, 8,640 times a day).** It is small for a disk, but it is background write load that the "light and fast" budgets do not list. Fix (accepted by the review): measure it in an earlier step and add a bar if it matters. A longer rhythm would raise the loss after a crash above the 10 s bar.

## 13. The CSV export (door `data.export`)

The door call `data.export` writes four CSV files into a folder that the caller names (`spec/door.md` E.3). The names and the columns are those of 2.x , so a spreadsheet of a person keeps working. The encoding is UTF-8 with a byte order mark. A text is put in quotes only if it holds a comma, a quote or a line break. A line ends with a line feed.

Two things change, because format 2 has no 2.x `Id` and stores times with a zone:

1. **What replaces the 2.x `Id`.** The first column is still called `Id`. In `AppUsageSessions.csv`, `SoundUsageSessions.csv` and `FocusSessions.csv` it holds the row id as text, `<dev>:<seq>` (3.2), for example `1:41`. It is local to this file. In `ScreenTimePeriods.csv` it holds the line number (1, 2, 3, in date order), because a day total has no row id.
2. **The times have no zone, as in 2.x.** A time is the local wall-clock time of the row, written like 2.x writes it: `yyyy-MM-ddTHH:mm:ss.fffffff` with no zone and no offset, for example `2026-12-12T09:00:00.0000000`. The wall-clock time of a row is `start_ms + off_min * 60,000` (and the same for `end_ms`), so every row shows the time that the person saw on the clock. A file with these times cannot tell the two hours of a repeated hour apart (7.5). To keep that fact, each of the three files with times gets **one more last column, `OffsetMinutes`**: the `off_min` of the row (for example `60`). A tool that reads only the 2.x columns ignores it.

| File | Columns (the 2.x columns, then the new one) | Source in format 2 |
|------|---------------------------------------------|--------------------|
| `ScreenTimePeriods.csv` | `Id` (line number), `SessionDate` (`yyyy-MM-dd`), `AccumulatedActiveSeconds` (whole seconds, `screen_ms` cut down) | `day_total` rows of this person, in date order (stage 1: the one `dev` of this PC; from stage 6 the cross-PC total of 3.4) |
| `AppUsageSessions.csv` | `Id` (`<dev>:<seq>`), `AppName` (`app.key`), `ExecutablePath` (`app.path`), `StartTime`, `EndTime`, `OffsetMinutes` | `app_use` rows with `OPEN` clear |
| `SoundUsageSessions.csv` | `Id`, `StartTime`, `EndTime`, `ActualListeningSeconds` (`listen_ms / 1000`, 0 decimals, as 2.x), `HarmfulSeconds` (`harm_ms / 1000`, 0 decimals), `AvgVolume` (4 decimals), `EstimatedMaxSPL` (1 decimal), `DeviceName`, `DeviceType` (`Headphones`, `Earphones`, `Headsets`, `Speakers` or `Unknown`), `WasHarmful` (`True` or `False`), `OffsetMinutes` | `sound_use` rows with `OPEN` clear |
| `FocusSessions.csv` | `Id`, `SessionDate`, `StartTime`, `EndTime` (empty for a row with no end), `PlannedDurationMinutes`, `EnforcementLevel` (`Warn`, `Block` or `Hide`), `Completed` (`True` or `False`), `DistractionWarnings`, `DistractionOverrides`, `OffsetMinutes` | `focus_session` rows with `OPEN` clear |

- Imported rows (flag `IMPORTED`) are written like any other row. `quarantine` rows, the daily totals other than `ScreenTimePeriods.csv`, settings and website rows are not exported (2.x does not export them).
- The file is written new by the service as the caller. It never overwrites a file (door `data.export`).
- This is an export for people and spreadsheets, never an input of an import (section 10, row 141).

## 14. Later stages: additions only

Notes for later stages. None of them changes format 2 or the door now, and none of them is a bug to fix early. They are written here so that nobody "fixes" them in stage 1.

1. **App keys differ per system.** On Windows the app key is the program file name (`chrome`), on macOS it is the bundle id, on Linux the desktop file id. "Limits count across PCs" therefore needs an **alias table** that maps the keys of the same program on different systems. It is a new table, added in stage 6 with `CREATE TABLE`. Until then a limit counts on the PC that tracked it.
2. **The PIN hash, the family flag, the hashes of the read keys and developer mode** are new `setting` keys or new tables of their own. (built the PIN hash and the family flag as the four `device.family.*` keys of section 3.5. The read keys and developer mode are in `developer.json` of the data folder.) Adding a key or a table is an addition; the format version does not change.
3. **The outbox shape is fine** for a server that cannot read the data. Stage 7 fills it. It needs no change now.
4. **Linking (stage 6) is designed in `spec/linking.md`.** Its section 2 lists the additions: the new tables `link_self`, `link_member`, `link_device`, `link_way`, `link_seen`, `link_part`, `link_imported_day`, `config_tombstone`, `app_alias`; a new flag bit of `device` (value 4, a device of a linked member) and of `user` (value 2, a person who lives on another PC); new `outbox` codes. Its sections 3.3, 3.4 and 8.3 add rules to 5.1 (a retention run sets `made_ms` and writes an outbox row), 5.6 (keep apps that an alias points to), 5.7 (backup leaves the link rows out and runs `VACUUM` on the copy; restore keeps the live link rows; a file that went back in time takes a new device uuid) and 6.7 (the import copies the link rows). an earlier step writes each into this file in the same commit as the code. None changes `user_version`.
5. **Joint totals and limits across PCs.** No new table or column. The reads that cover several PCs take the rows of every `dev` of the person from the usage tables and `day_app` (the store already keeps them per `dev`) and make the numbers in `pulse_core::joint`: the screen time of a day is the union of the `screen_seg` intervals of the chosen PCs cut to the local day of the PC that looks, plus the largest `imp_ms` (flag IMPORTED rows are left out of the union); app time is the sum per app through the confirmed `app_alias` rows; `day_total` rows of two PCs are never added. A limit counts the same way (`spec/linking.md` 10). The `day_total` of this PC does not change.

5. **The link tables as built by an earlier step** (`crates/pulse-link/src/schema.rs` is the SQL). They are made by `pulse_link::enable` the first time a person links, never at file creation, so Appendix A, the table count of 21 and every single-PC file stay as they are. Differences from the list in spec/linking.md section 2, found while building: `link_self` and `link_member` name the person by `user_uuid` (and `local_user_uuid`); `link_member` has the added columns `reach` (the member ids that this member reached in its newest bundle, 7.3) and `acked_extra` (acked ranges that do not join up yet, 6.3); `link_way.on` is named `on_` (`ON` is a keyword); `link_self` has `label`. The outbox is filled by triggers made at the same time (a closed usage row, a `tombstone` insert or update, a change of `setting`, `app_category`, `app_limit`, `app_alias`, `config_tombstone`, `link_imported_day`); a change that the sync core applies from another PC writes an outbox row too, which is how forwarding (7.3) finds it. Every apply writes only when a value really changes, so a message that goes round a group ends.

6. **Tables and columns that the fix-up of 2026-12-15 added to the link tables** (`crates/pulse-link/src/schema.rs`; made by `enable`, like the others): `link_member` has the columns `confirmed` (1 when the person linked it by code or saw it in the list, 0 for a member that another member introduced, 4.6) and `first_sync` (1 when an answer to this PC's resync request came from it, 4.4). New tables: `link_control` (the sealed envelope of a `control` that waits for a member that is off: `n` order, `control_id`, `to_member`, `env`, `made_ms`), `link_rule_stamp` (`rule`, `made_ms`: the last remote change of one rule, so that a late control never undoes a newer one) and `link_control_note` (`control_id`, `note`: a start that ran, or a stop that came first). Added 2026-12-20: `link_server_map` (`member_id`, `device_id`: the server device that a member told this PC about, spec/linking.md 6.6 `server_map`), and `link_control` also holds the sealed link events that wait for an ack. The ids of controls that ran are rows of `link_seen`. an earlier step first kept all of this in a loose file `link_remote.json`; that file is gone, and the data file is the one place (P13).

6. **The sync account.** One table, made by `pulse_link::account_save` the first time a person signs in to the paid sync (never at file creation, so a file of a person who never signs in is unchanged and `user_version` stays 2): `server_account(user_uuid BLOB PRIMARY KEY, server TEXT, device_id TEXT, token TEXT, cursor INTEGER, plan_state TEXT, plan_until_s INTEGER, added_ms INTEGER) STRICT`, one row for each Pulse user (`spec/sync-server.md` 3 and 13). `token` is the secret of this PC at the server: it is never shown, never logged, and every copy that the store makes (`backup.create`, the staged file of a restore) drops the table (`crates/pulse-store/src/backup.rs`, `copy_keyed`); the import of data-format 6.7 does not copy it. A restored PC signs in again.
7. **The dashboards folder.** `dashboards/u<user>/index.json` has more fields: `items[].from` (the host of a link, or the label of the PC that sent it), `items[].waiting`, and the lists `gone`, `refused`, `sent` and `gone_sent` of the sync of `spec/linking.md` 7.1. Older files without them read as before.

## Appendix A. The SQL of format 2

This is the SQL of format 2. It ran in SQLite 3.54.1 [S20], and it ran again there without error after the stage 0 review changes (`dev` in the key of the three totals tables, `scope_dev` in `tombstone`, no `format` and `self_dev` in `meta`): 21 tables and `user_version` 2. Run it in one transaction on a new file. Insert the first `meta` rows and the `device` row of this PC. Set `user_version` last.

```sql
CREATE TABLE meta (
  key TEXT NOT NULL PRIMARY KEY,
  value ANY NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE user (
  id INTEGER PRIMARY KEY,
  uuid BLOB NOT NULL,
  sys_kind INTEGER NOT NULL,
  sys_id TEXT,
  created_ms INTEGER NOT NULL,
  flags INTEGER NOT NULL DEFAULT 0,
  UNIQUE(uuid),
  UNIQUE(sys_id)
) STRICT;

CREATE TABLE device (
  dev INTEGER PRIMARY KEY,
  uuid BLOB NOT NULL,
  label TEXT,
  os INTEGER NOT NULL,
  created_ms INTEGER NOT NULL,
  flags INTEGER NOT NULL DEFAULT 0,
  UNIQUE(uuid)
) STRICT;

CREATE TABLE app (
  id INTEGER PRIMARY KEY,
  key TEXT NOT NULL,
  name TEXT NOT NULL,
  path TEXT NOT NULL DEFAULT '',
  flags INTEGER NOT NULL DEFAULT 0,
  UNIQUE(key)
) STRICT;

CREATE TABLE site (
  id INTEGER PRIMARY KEY,
  host TEXT NOT NULL,
  UNIQUE(host)
) STRICT;

CREATE TABLE audio_device (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  type INTEGER NOT NULL,
  UNIQUE(name, type)
) STRICT;

CREATE TABLE app_use (
  dev INTEGER NOT NULL,
  seq INTEGER NOT NULL,
  user_id INTEGER NOT NULL REFERENCES user(id),
  app_id INTEGER NOT NULL REFERENCES app(id),
  day INTEGER NOT NULL,
  start_ms INTEGER NOT NULL,
  end_ms INTEGER NOT NULL,
  off_min INTEGER NOT NULL,
  flags INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (dev, seq),
  CHECK (end_ms >= start_ms AND end_ms - start_ms <= 86400000)
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX app_use_open ON app_use(user_id) WHERE flags & 1 = 1;

CREATE TABLE screen_seg (
  dev INTEGER NOT NULL,
  seq INTEGER NOT NULL,
  user_id INTEGER NOT NULL REFERENCES user(id),
  day INTEGER NOT NULL,
  start_ms INTEGER NOT NULL,
  end_ms INTEGER NOT NULL,
  off_min INTEGER NOT NULL,
  flags INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (dev, seq),
  CHECK (end_ms >= start_ms AND end_ms - start_ms <= 86400000)
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX screen_seg_open ON screen_seg(user_id) WHERE flags & 1 = 1;

CREATE TABLE web_use (
  dev INTEGER NOT NULL,
  seq INTEGER NOT NULL,
  user_id INTEGER NOT NULL REFERENCES user(id),
  app_id INTEGER NOT NULL REFERENCES app(id),
  site_id INTEGER NOT NULL REFERENCES site(id),
  day INTEGER NOT NULL,
  start_ms INTEGER NOT NULL,
  end_ms INTEGER NOT NULL,
  off_min INTEGER NOT NULL,
  flags INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (dev, seq),
  CHECK (end_ms >= start_ms AND end_ms - start_ms <= 86400000)
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX web_use_open ON web_use(user_id) WHERE flags & 1 = 1;

CREATE TABLE sound_use (
  dev INTEGER NOT NULL,
  seq INTEGER NOT NULL,
  user_id INTEGER NOT NULL REFERENCES user(id),
  audio_id INTEGER NOT NULL REFERENCES audio_device(id),
  day INTEGER NOT NULL,
  start_ms INTEGER NOT NULL,
  end_ms INTEGER NOT NULL,
  off_min INTEGER NOT NULL,
  flags INTEGER NOT NULL DEFAULT 0,
  avg_vol REAL NOT NULL,
  max_spl REAL NOT NULL,
  listen_ms INTEGER NOT NULL,
  harm_ms INTEGER NOT NULL,
  was_harmful INTEGER NOT NULL,
  PRIMARY KEY (dev, seq),
  CHECK (end_ms >= start_ms AND end_ms - start_ms <= 86400000)
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX sound_use_open ON sound_use(user_id) WHERE flags & 1 = 1;

CREATE TABLE focus_session (
  dev INTEGER NOT NULL,
  seq INTEGER NOT NULL,
  user_id INTEGER NOT NULL REFERENCES user(id),
  day INTEGER NOT NULL,
  start_ms INTEGER NOT NULL,
  end_ms INTEGER NOT NULL,
  off_min INTEGER NOT NULL,
  flags INTEGER NOT NULL DEFAULT 0,
  planned_min INTEGER NOT NULL,
  level INTEGER NOT NULL,
  completed INTEGER NOT NULL,
  warnings INTEGER NOT NULL,
  overrides INTEGER NOT NULL,
  PRIMARY KEY (dev, seq),
  CHECK (end_ms >= start_ms)
) STRICT, WITHOUT ROWID;
CREATE UNIQUE INDEX focus_open ON focus_session(user_id) WHERE flags & 1 = 1;

CREATE TABLE day_total (
  user_id INTEGER NOT NULL REFERENCES user(id),
  day INTEGER NOT NULL,
  dev INTEGER NOT NULL REFERENCES device(dev),
  screen_ms INTEGER NOT NULL DEFAULT 0,
  imp_ms INTEGER NOT NULL DEFAULT 0,
  segs INTEGER NOT NULL DEFAULT 0,
  app_ms INTEGER NOT NULL DEFAULT 0,
  web_ms INTEGER NOT NULL DEFAULT 0,
  listen_ms INTEGER NOT NULL DEFAULT 0,
  harm_ms INTEGER NOT NULL DEFAULT 0,
  focus_n INTEGER NOT NULL DEFAULT 0,
  focus_ms INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (user_id, day, dev)
) STRICT, WITHOUT ROWID;

CREATE TABLE day_app (
  user_id INTEGER NOT NULL REFERENCES user(id),
  day INTEGER NOT NULL,
  dev INTEGER NOT NULL REFERENCES device(dev),
  app_id INTEGER NOT NULL REFERENCES app(id),
  ms INTEGER NOT NULL,
  n INTEGER NOT NULL,
  PRIMARY KEY (user_id, day, dev, app_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE day_site (
  user_id INTEGER NOT NULL REFERENCES user(id),
  day INTEGER NOT NULL,
  dev INTEGER NOT NULL REFERENCES device(dev),
  site_id INTEGER NOT NULL REFERENCES site(id),
  ms INTEGER NOT NULL,
  n INTEGER NOT NULL,
  PRIMARY KEY (user_id, day, dev, site_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE tombstone (
  dev INTEGER NOT NULL,
  seq INTEGER NOT NULL,
  user_id INTEGER NOT NULL,
  scope_dev INTEGER NOT NULL DEFAULT 0,
  kind INTEGER NOT NULL,
  tbl INTEGER NOT NULL,
  row_dev INTEGER,
  row_seq INTEGER,
  day_from INTEGER,
  day_to INTEGER,
  made_ms INTEGER NOT NULL,
  reason INTEGER NOT NULL,
  PRIMARY KEY (dev, seq)
) STRICT, WITHOUT ROWID;

CREATE TABLE setting (
  user_id INTEGER NOT NULL,
  key TEXT NOT NULL,
  value ANY,
  changed_ms INTEGER NOT NULL,
  changed_dev INTEGER NOT NULL,
  PRIMARY KEY (user_id, key)
) STRICT, WITHOUT ROWID;

CREATE TABLE app_category (
  user_id INTEGER NOT NULL REFERENCES user(id),
  app_id INTEGER NOT NULL REFERENCES app(id),
  category INTEGER NOT NULL,
  source INTEGER NOT NULL,
  changed_ms INTEGER NOT NULL,
  changed_dev INTEGER NOT NULL,
  PRIMARY KEY (user_id, app_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE app_limit (
  user_id INTEGER NOT NULL REFERENCES user(id),
  app_id INTEGER NOT NULL REFERENCES app(id),
  enabled INTEGER NOT NULL DEFAULT 1,
  daily_min INTEGER NOT NULL DEFAULT 0,
  sched_on INTEGER NOT NULL DEFAULT 0,
  sched_sh INTEGER NOT NULL DEFAULT 9,
  sched_sm INTEGER NOT NULL DEFAULT 0,
  sched_eh INTEGER NOT NULL DEFAULT 17,
  sched_em INTEGER NOT NULL DEFAULT 0,
  level INTEGER NOT NULL DEFAULT 0,
  remind_min INTEGER,
  changed_ms INTEGER NOT NULL,
  changed_dev INTEGER NOT NULL,
  PRIMARY KEY (user_id, app_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE outbox (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  made_ms INTEGER NOT NULL,
  kind INTEGER NOT NULL,
  tbl INTEGER NOT NULL,
  row_dev INTEGER,
  row_seq INTEGER,
  cfg_user INTEGER,
  cfg_key TEXT,
  peer_dev INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE TABLE quarantine (
  id INTEGER PRIMARY KEY,
  import_id INTEGER NOT NULL,
  user_id INTEGER NOT NULL,
  src_table TEXT NOT NULL,
  src_id INTEGER NOT NULL,
  src_key TEXT,
  reason INTEGER NOT NULL,
  day INTEGER,
  row_json TEXT NOT NULL
) STRICT;
CREATE INDEX quarantine_day ON quarantine(user_id, day);

CREATE TABLE import_log (
  id INTEGER PRIMARY KEY,
  user_id INTEGER NOT NULL,
  src_kind INTEGER NOT NULL,
  src_label TEXT NOT NULL,
  src_path TEXT NOT NULL,
  src_version INTEGER NOT NULL,
  started_ms INTEGER NOT NULL,
  finished_ms INTEGER,
  result INTEGER NOT NULL,
  counts TEXT NOT NULL,
  message TEXT
) STRICT;

-- first meta rows (values are examples)
INSERT INTO meta(key, value) VALUES ('created_ms', 0),
  ('seq_next', 1), ('running', 0), ('last_copy_day', 0), ('app_version', '');
-- the device row of this PC (flag 1); its dev is 1 in a new file (uuid and times are examples)
INSERT INTO device(dev, uuid, label, os, created_ms, flags) VALUES (1, randomblob(16), NULL, 1, 0, 1);
PRAGMA user_version = 2;   -- last statement
```
