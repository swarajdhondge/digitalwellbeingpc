//! The history of the insight tests: two weeks of use, written to the data file before the service starts.
//!
//! Week A (Monday 2026-11-30, day 20787) is quiet: Alpha one hour and Beta 70 minutes every day (no two apps have the same time,
//! so the probe, which breaks a tie by app id, and the core, which breaks it by app key, agree). Week B (Monday 2026-12-07, day
//! 20794) fires all ten rules: Beta four hours a day (over its limit of 180 minutes, and 80 % of the app time), a screen
//! stretch of 5 hours with no break, three evenings with Gamma at 22:00, a burst of 60 short Alpha rows on the Monday at 15:00,
//! two days of loud listening, a goal of 240 minutes passed on every day, and no focus session. The rows are the rows of the
//! probe the earlier check (`insights_probe.rs`), in the local time of the service tests (UTC+1).

use super::seed::{Seed, HOUR, MIN};
use super::{OFF, T0_UTC};
use pulse_store::{LimitRow, SettingValue, SoundStats};

pub const WEEK_A: i64 = 20_787;
pub const WEEK_B: i64 = 20_794;
pub const DAY_MS: i64 = 86_400_000;

/// The moment at which the service of these tests starts: Monday 2026-12-14, 08:00 local. The newest row is older.
pub const START: i64 = T0_UTC + DAY_MS;

/// UTC ms of `after` ms after the local midnight of `day`.
fn at(day: i64, after: i64) -> i64 {
    day * DAY_MS - i64::from(OFF) * MIN + after
}

pub fn make_two_weeks(s: &mut Seed) {
    let user = s.user;
    for d in 0..7 {
        let day = WEEK_A + d;
        s.app("alpha", "Alpha", "", at(day, 9 * HOUR), 3600);
        s.app("beta", "Beta", "", at(day, 10 * HOUR), 4200);
        s.screen(at(day, 9 * HOUR), 3600);
    }
    for d in 0..7 {
        let day = WEEK_B + d;
        s.app("alpha", "Alpha", "", at(day, 9 * HOUR), 3600);
        for h in 10..14 {
            s.app("beta", "Beta", "", at(day, h * HOUR), 3600);
        }
        s.screen(at(day, 9 * HOUR), 5 * 3600);
        if d < 3 {
            s.app("gamma", "Gamma", "", at(day, 22 * HOUR), 3600);
            s.screen(at(day, 22 * HOUR), 3600);
        }
        if d == 0 {
            for i in 0..60 {
                s.app("alpha", "Alpha", "", at(day, 15 * HOUR + i * 30_000), 30);
            }
        }
        if d == 3 || d == 4 {
            let stats = SoundStats { avg_vol: 0.5, max_spl: 90.0, listen_ms: HOUR, harm_ms: 10 * MIN, was_harmful: true };
            s.sound(at(day, 20 * HOUR), 3600, stats, "Phones", 1);
        }
    }
    let beta = s.store.app_id("beta", "Beta", "").expect("the id of Beta");
    s.store
        .transaction(|t| {
            t.set_setting(user, "goal.minutes", Some(SettingValue::Int(240)), T0_UTC)?;
            t.set_limit(&LimitRow::new(user, beta, 180), T0_UTC)
        })
        .expect("the goal and the limit");
}
