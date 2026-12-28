//! One synthetic year of rows, for the intent the earlier check (the file size against the budget of plan
//! section 5) and for the tests. Not product code: it only writes rows through the public API of the store.
//!
//! Assumptions (data-format 9.1, all of them guesses of the spec, not measured on a real person):
//! one person, one PC, 365 days; 7 hours of active screen time a day, 15 screen segments a day; 60 app switches
//! an hour (420 app rows a day, 60 s on average); 25 distinct apps, a few used a lot; 2 to 7 sound sessions a day;
//! 0 to 3 focus sessions a day; no website rows (website tracking is off by default). Rows never cross local
//! midnight. The numbers come from a fixed seed, so every run writes the same year.

use crate::error::Result;
use crate::store::Store;
use crate::types::*;

/// A small seeded random generator (xorshift64*). No outside crate.
pub struct Rng(pub u64);

impl Rng {
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// A number in `lo..hi` (hi excluded).
    pub fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + (self.next_u64() % (hi - lo) as u64) as i64
    }
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SynthParams {
    pub days: i64,
    pub app_switches_per_hour: i64,
    pub active_hours: i64,
    pub segments_per_day: i64,
    pub apps: i64,
    pub seed: u64,
    /// The first local day (days since 1970-01-01).
    pub first_day: i64,
    pub off_min: i32,
}

impl SynthParams {
    /// The assumptions of data-format 9.1 at 60 switches an hour.
    pub fn spec_year() -> SynthParams {
        SynthParams {
            days: 365,
            app_switches_per_hour: 60,
            active_hours: 7,
            segments_per_day: 15,
            apps: 25,
            seed: 0x5EED_2026,
            first_day: crate::civil::days_from_civil(2026, 1, 1),
            off_min: 60,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SynthReport {
    pub app_rows: u64,
    pub screen_rows: u64,
    pub sound_rows: u64,
    pub focus_rows: u64,
}

/// Write the rows through `Store::transaction`: one transaction a day. Each row is opened and closed as the
/// service does it, so the daily totals are written by the same code path.
pub fn write_synthetic_days(store: &mut Store, user: i64, p: &SynthParams) -> Result<SynthReport> {
    let mut rng = Rng(p.seed);
    let mut apps = Vec::new();
    for i in 0..p.apps {
        apps.push(store.app_id(
            &format!("app{i:02}"),
            &format!("Application {i:02}"),
            &format!("C:\\Program Files\\App{i:02}\\app{i:02}.exe"),
        )?);
    }
    let audio = store.audio_id("Sony WH-1000XM4", 1)?;
    let mut rep = SynthReport::default();
    for d in 0..p.days {
        let day = p.first_day + d;
        let day_start_utc = day * crate::civil::DAY_MS - p.off_min as i64 * 60_000;
        let rows_in = |rng: &mut Rng, rep: &mut SynthReport, t: &mut crate::write::Tx<'_>| -> Result<()> {
            // 15 active segments between 07:00 and 23:00, each with its app rows one after the other.
            let seg_len_ms = p.active_hours * 3_600_000 / p.segments_per_day;
            let rows_per_seg = (p.app_switches_per_hour * p.active_hours / p.segments_per_day).max(1);
            let mut cursor = day_start_utc + 7 * 3_600_000 + rng.range(0, 600_000);
            for _ in 0..p.segments_per_day {
                let seg_start = cursor;
                let seg_row =
                    t.open_row(&NewRow { user, start_ms: seg_start, off_min: p.off_min, detail: NewDetail::Screen })?;
                let mut at = seg_start;
                let mean = seg_len_ms / rows_per_seg;
                for _ in 0..rows_per_seg {
                    // a few apps are used a lot: the square of a unit number leans to the low indexes
                    let k = ((rng.unit() * rng.unit()) * p.apps as f64) as usize;
                    let len = (mean / 2 + rng.range(0, mean)).max(1000);
                    let r = t.open_row(&NewRow {
                        user,
                        start_ms: at,
                        off_min: p.off_min,
                        detail: NewDetail::App { app_id: apps[k.min(apps.len() - 1)] },
                    })?;
                    t.close_row(&r, &Close::at(at + len))?;
                    rep.app_rows += 1;
                    at += len;
                }
                t.close_row(&seg_row, &Close::at(at))?;
                rep.screen_rows += 1;
                cursor = at + rng.range(60_000, 3_600_000 / 2);
            }
            // 2 to 7 sound sessions
            let n_sound = rng.range(2, 8);
            let mut s = day_start_utc + 8 * 3_600_000;
            for _ in 0..n_sound {
                let len = rng.range(10 * 60_000, 60 * 60_000);
                let stats = SoundStats {
                    avg_vol: rng.unit() * 0.8,
                    max_spl: 55.0 + rng.unit() * 40.0,
                    listen_ms: len * 9 / 10,
                    harm_ms: if rng.range(0, 5) == 0 { len / 8 } else { 0 },
                    was_harmful: false,
                };
                let r = t.open_row(&NewRow {
                    user,
                    start_ms: s,
                    off_min: p.off_min,
                    detail: NewDetail::Sound { audio_id: audio },
                })?;
                t.close_row(
                    &r,
                    &Close {
                        sound: Some(SoundStats { was_harmful: stats.harm_ms > 0, ..stats }),
                        ..Close::at(s + len)
                    },
                )?;
                rep.sound_rows += 1;
                s += len + rng.range(60_000, 30 * 60_000);
            }
            // 0 to 3 focus sessions
            let n_focus = rng.range(0, 4);
            let mut f = day_start_utc + 9 * 3_600_000;
            for _ in 0..n_focus {
                let planned = [15, 25, 45, 60][rng.range(0, 4) as usize];
                let len = planned * 60_000 - rng.range(0, 120_000);
                let r = t.open_row(&NewRow {
                    user,
                    start_ms: f,
                    off_min: p.off_min,
                    detail: NewDetail::Focus { planned_min: planned, level: rng.range(0, 3) },
                })?;
                let fs = FocusStats {
                    planned_min: planned,
                    level: 0,
                    completed: rng.range(0, 6) != 0,
                    warnings: rng.range(0, 3),
                    overrides: rng.range(0, 2),
                };
                t.close_row(&r, &Close { focus: Some(fs), ..Close::at(f + len) })?;
                rep.focus_rows += 1;
                f += len + rng.range(600_000, 3_600_000);
            }
            Ok(())
        };
        store.transaction(|t| rows_in(&mut rng, &mut rep, t))?;
    }
    Ok(rep)
}
