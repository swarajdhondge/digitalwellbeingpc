//! Tests of the store. `ported` holds the 24 tests of the 2.x checklist rows; `format` holds the tests
//! of the file, the lock, the key and the safety copies; `props` holds the seeded random test and the year.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::*;

mod backup;
mod export2x;
mod format;
mod import;
mod light;
mod ported;
mod props;
mod recount;

pub const TEST_KEY: Key = [
    0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x01, 0x02, 0x03, 0x04,
    0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f, 0x10, 0x20,
];
/// 2026-12-13 12:00:00 UTC.
pub const NOW: i64 = 1_797_163_200_000;
/// The local day number of 2026-12-13.
pub const TODAY: i64 = 20_800;
pub const HOUR: i64 = 3_600_000;
pub const MIN: i64 = 60_000;

/// A folder under the repo's own `tmp/` (it is git-ignored), removed again when the test ends.
pub struct TestDir(PathBuf);

impl TestDir {
    pub fn new(name: &str) -> TestDir {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let nanos =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tmp/store-tests")
            .join(format!("{name}-{}-{n}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&p).expect("make the test folder");
        TestDir(p)
    }
}

impl Deref for TestDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn params() -> OpenParams {
    OpenParams::new(NOW, 1, "test").with_fixed_key(TEST_KEY)
}

/// A new store in a new folder, with one person.
pub struct Env {
    pub dir: TestDir,
    pub store: Store,
    pub user: i64,
}

impl Env {
    pub fn new(name: &str) -> Env {
        let dir = TestDir::new(name);
        let mut store = Store::open(&dir, &params()).expect("open a new store");
        let user = store.user_for_system(1, "S-1-5-21-111-222-333-1001", NOW).expect("add the person").id;
        Env { dir, store, user }
    }

    /// Close the store and open it again (a clean restart).
    pub fn restart(self) -> Env {
        let Env { dir, store, user } = self;
        store.close().expect("close the store");
        let store = Store::open(&dir, &params()).expect("open the store again");
        Env { dir, store, user }
    }

    /// Drop the store with no clean stop (a crash or a kill) and open it again.
    pub fn crash(self) -> Env {
        let Env { dir, store, user } = self;
        drop(store);
        let store = Store::open(&dir, &params()).expect("open the store after a crash");
        Env { dir, store, user }
    }
}

pub fn when(day: i64) -> When {
    When { now_ms: day * DAY_MS + 12 * HOUR, today: day }
}

/// UTC ms of `day` at `hour:min` with offset 0 (so the local day is `day`).
pub fn at(day: i64, hour: i64, min: i64) -> i64 {
    day * DAY_MS + hour * HOUR + min * MIN
}

pub fn app_row(s: &mut Store, user: i64, key: &str, start_ms: i64, end_ms: i64) -> Result<RowRef> {
    let app = s.app_id(key, key, &format!("C:\\{key}.exe"))?;
    s.transaction(|t| {
        t.save_closed_row(
            &NewRow { user, start_ms, off_min: 0, detail: NewDetail::App { app_id: app } },
            end_ms,
            0,
            None,
            None,
        )
    })
}

pub fn screen_row(s: &mut Store, user: i64, start_ms: i64, end_ms: i64) -> Result<RowRef> {
    s.transaction(|t| {
        t.save_closed_row(&NewRow { user, start_ms, off_min: 0, detail: NewDetail::Screen }, end_ms, 0, None, None)
    })
}

/// A plain SQLite check that no data is read without the key: opens the file with the linked library and no key.
pub fn plain_read_fails(path: &Path) -> bool {
    match rusqlite::Connection::open(path) {
        Ok(c) => c.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0)).is_err(),
        Err(_) => true,
    }
}

pub fn file_bytes(path: &Path) -> Vec<u8> {
    std::fs::read(path).expect("read a file")
}

/// A simple hash of the bytes of a file (FNV-1a 64), to prove that a refused open changed nothing.
pub fn fnv(path: &Path) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in file_bytes(path) {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}
