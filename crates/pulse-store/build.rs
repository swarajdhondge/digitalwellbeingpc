// Builds the SQLite3 Multiple Ciphers amalgamation (vendor/sqlite3mc/ at the repo root, unchanged) into a static
// library named `sqlite3`. This is the recipe of the probe `lockcheck` (the project notes, card
// an earlier step), which proved it on macOS arm64 and for the Windows target.
//
// Why the name `sqlite3`: rusqlite is used WITHOUT its `bundled` feature, so libsqlite3-sys asks the linker for a
// library called `sqlite3` and brings no SQLite source of its own. This build script puts a static library of that
// name first in the library search path, so the linker takes ours and never the system's. The link instructions
// of this crate reach every crate that depends on pulse-store.
// The store checks at run time that the SQL function sqlite3mc_version exists, so a wrong link is found.
use std::path::PathBuf;

fn main() {
    let dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let src = dir.join("../../vendor/sqlite3mc/sqlite3mc_amalgamation.c");
    println!("cargo:rerun-if-changed={}", src.display());
    println!("cargo:rerun-if-changed=build.rs");

    let mut b = cc::Build::new();
    b.file(&src)
        .warnings(false)
        // The C file is the same in every profile: -O2 always, so a debug test run is not 10 times slower.
        .opt_level(2)
        .define("SQLITE_THREADSAFE", "1")
        .define("SQLITE_DQS", "0")
        .define("SQLITE_DEFAULT_MEMSTATUS", "0")
        .define("SQLITE_DEFAULT_WAL_SYNCHRONOUS", "1")
        .define("SQLITE_OMIT_DEPRECATED", None)
        .define("SQLITE_OMIT_SHARED_CACHE", None)
        .define("SQLITE_USE_URI", "1")
        .define("SQLITE_ENABLE_API_ARMOR", None)
        .define("SQLITE_TEMP_STORE", "2"); // memory unless PRAGMA temp_store=FILE (same as the file's own default)
    if std::env::var("CARGO_CFG_UNIX").is_ok() {
        b.define("HAVE_USLEEP", "1").define("HAVE_LOCALTIME_R", "1");
    }
    b.compile("sqlite3");
}
