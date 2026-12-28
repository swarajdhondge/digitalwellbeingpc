//! History for the tests: rows written to the data file before the service starts (the store directly, as a service
//! that ran before would have left them).

use pulse_store::*;
use std::path::Path;

pub const MIN: i64 = 60_000;
pub const HOUR: i64 = 3_600_000;

pub struct Seed {
    pub store: Store,
    pub user: i64,
}

impl Seed {
    /// Open the folder with the test key and add the user of this program.
    pub fn open(dir: &Path, now_ms: i64) -> Seed {
        let own = pulse_service::os::own_identity().expect("own identity");
        let mut store = Store::open(dir, &OpenParams::new(now_ms, pulse_service::os::os_code(), "seed").with_fixed_key(super::TEST_KEY))
            .expect("open the store for the seed");
        let user = store.user_for_system(own.sys_kind, &own.sys_id, now_ms).expect("add the user").id;
        Seed { store, user }
    }

    pub fn close(self) {
        self.store.close().expect("close the store of the seed");
    }

    /// A closed screen row of `secs` seconds from `start_ms`.
    pub fn screen(&mut self, start_ms: i64, secs: i64) {
        let user = self.user;
        self.store
            .transaction(|t| {
                t.save_closed_row(&NewRow { user, start_ms, off_min: super::OFF, detail: NewDetail::Screen }, start_ms + secs * 1000, 0, None, None)
            })
            .expect("seed a screen row");
    }

    pub fn app(&mut self, key: &str, name: &str, path: &str, start_ms: i64, secs: i64) {
        let user = self.user;
        self.store
            .transaction(|t| {
                let app_id = t.app_id(key, name, path)?;
                t.save_closed_row(
                    &NewRow { user, start_ms, off_min: super::OFF, detail: NewDetail::App { app_id } },
                    start_ms + secs * 1000,
                    0,
                    None,
                    None,
                )
            })
            .expect("seed an app row");
    }

    /// A completed focus session of `planned` minutes.
    pub fn web(&mut self, browser: &str, host: &str, start_ms: i64, secs: i64) {
        let user = self.user;
        self.store
            .transaction(|t| {
                let app_id = t.app_id(browser, browser, "")?;
                let site_id = t.site_id(host)?;
                t.save_closed_row(
                    &NewRow { user, start_ms, off_min: super::OFF, detail: NewDetail::Web { app_id, site_id } },
                    start_ms + secs * 1000,
                    0,
                    None,
                    None,
                )
            })
            .expect("seed a website row");
    }

    pub fn focus(&mut self, start_ms: i64, secs: i64, planned: i64, warnings: i64, overrides: i64) {
        let user = self.user;
        self.store
            .transaction(|t| {
                t.save_closed_row(
                    &NewRow { user, start_ms, off_min: super::OFF, detail: NewDetail::Focus { planned_min: planned, level: 0 } },
                    start_ms + secs * 1000,
                    0,
                    None,
                    Some(FocusStats { planned_min: planned, level: 0, completed: true, warnings, overrides }),
                )
            })
            .expect("seed a focus row");
    }

    pub fn sound(&mut self, start_ms: i64, secs: i64, s: SoundStats, device: &str, kind: i64) {
        let user = self.user;
        self.store
            .transaction(|t| {
                let audio_id = t.audio_id(device, kind)?;
                t.save_closed_row(
                    &NewRow { user, start_ms, off_min: super::OFF, detail: NewDetail::Sound { audio_id } },
                    start_ms + secs * 1000,
                    0,
                    Some(s),
                    None,
                )
            })
            .expect("seed a sound row");
    }
}
