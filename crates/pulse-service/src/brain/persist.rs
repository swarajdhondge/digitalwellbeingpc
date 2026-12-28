//! The calls of the counting core and of the rule engines, written to the store (data-format 4.1 to 4.3).
//!
//! The core and the engines name a row with a number of their own (`RowRef`, `RuleRow`). The store gives a row its
//! own id (`<dev>:<seq>`) when the row opens. This module keeps the map between the two, and writes the calls of one
//! output in one transaction (the service wraps the calls of one `Output` in one transaction, `sink.rs` of the core).
//!
//! `AddToDailyTotal` is not written here: the store changes the daily totals itself in the transaction that closes a
//! row (data-format 3.6), so the call of the core says what the store does anyway.

use pulse_core::counting::{flags as core_flags, RowRef as CoreRef, RowTable, SinkCall};
use pulse_core::rules::{RowCall, RowDetail, RuleRow};
use pulse_core::websites::WebCall;
use pulse_store::{Close, CloseReason, FocusStats, NewDetail, NewRow, RowId, RowRef, SoundStats, Store, StoreError};
use pulse_types::model::DeviceKind;
use std::collections::{HashMap, HashSet};

/// What the engine told when the focus row opened, kept for the notes and the close of the row.
#[derive(Debug, Clone, Copy)]
struct FocusInfo {
    planned_min: i64,
    level: i64,
}

#[derive(Default)]
pub struct Persist {
    counting: HashMap<CoreRef, RowRef>,
    /// The open site rows: the names of the site core, in a map of their own.
    web: HashMap<CoreRef, RowRef>,
    rules: HashMap<RuleRow, (RowRef, Option<FocusInfo>)>,
    /// Rows that a person's delete removed while they were open: later calls for them are not a fault.
    deleted: HashSet<RuleRow>,
}

fn reason_of(flags: u32) -> CloseReason {
    if flags & core_flags::CLOCK != 0 {
        CloseReason::Clock
    } else if flags & core_flags::CRASH != 0 {
        CloseReason::Crash
    } else {
        CloseReason::Normal
    }
}

/// The `audio_device.type` of data-format 3.4: Headphones 1, Earphones 2, Headsets 3, Speakers 4, anything else 0.
pub fn audio_type(kind: DeviceKind) -> i64 {
    match kind {
        DeviceKind::Headphones => 1,
        DeviceKind::Earphones => 2,
        DeviceKind::Headsets => 3,
        DeviceKind::Speakers => 4,
        _ => 0,
    }
}

fn sound_stats(s: &pulse_core::rules::SoundStats) -> SoundStats {
    SoundStats { avg_vol: s.avg_vol, max_spl: s.max_spl, listen_ms: s.listen_ms, harm_ms: s.harm_ms, was_harmful: s.was_harmful }
}

fn focus_stats(i: FocusInfo, f: &pulse_core::rules::FocusStats) -> FocusStats {
    FocusStats {
        planned_min: i.planned_min,
        level: i.level,
        completed: f.completed,
        warnings: i64::from(f.warnings),
        overrides: i64::from(f.overrides),
    }
}

impl Persist {
    pub fn new() -> Persist {
        Persist::default()
    }

    /// Write the calls of one output of the counting core. Returns the number of calls that named a row that was
    /// never saved (a write before failed). The whole batch is written or none of it is.
    pub fn apply_counting(&mut self, store: &mut Store, user: i64, calls: &[SinkCall]) -> Result<usize, StoreError> {
        if calls.is_empty() {
            return Ok(0);
        }
        let mut map = self.counting.clone();
        let mut skipped = 0usize;
        store.transaction(|t| {
            for call in calls {
                match call {
                    SinkCall::OpenRow(o) => {
                        let detail = match (o.table, &o.app) {
                            (RowTable::ScreenSeg, _) => NewDetail::Screen,
                            (RowTable::AppUse, Some(app)) => NewDetail::App {
                                app_id: t.app_id(app.key.as_str(), &app.name, app.path.as_deref().unwrap_or(""))?,
                            },
                            (RowTable::AppUse, None) => return Err(StoreError::BadArgument("an app row has no app".to_string())),
                        };
                        let r = t.open_row(&NewRow { user, start_ms: o.start_ms, off_min: o.off_min, detail })?;
                        map.insert(o.row, r);
                    }
                    SinkCall::UpdateLastSeen { row, end_ms } => match map.get(row) {
                        Some(r) => t.set_last_seen(r, *end_ms)?,
                        None => skipped += 1,
                    },
                    SinkCall::CloseRow { row, end_ms, flags } => match map.remove(row) {
                        Some(r) => {
                            t.close_row(&r, &Close { end_ms: *end_ms, reason: reason_of(*flags), sound: None, focus: None })?;
                        }
                        None => skipped += 1,
                    },
                    SinkCall::AddToDailyTotal(_) => {}
                }
            }
            Ok(())
        })?;
        self.counting = map;
        Ok(skipped)
    }

    /// Write the calls of the site core. Same rules as `apply_counting`: the batch is one transaction, and the store changes
    /// `day_site` and `day_total.web_ms` when a row closes.
    pub fn apply_web(&mut self, store: &mut Store, user: i64, calls: &[WebCall]) -> Result<usize, StoreError> {
        if calls.is_empty() {
            return Ok(0);
        }
        let mut map = self.web.clone();
        let mut skipped = 0usize;
        store.transaction(|t| {
            for call in calls {
                match call {
                    WebCall::Open(o) => {
                        let app_id = t.app_id(o.browser.key.as_str(), &o.browser.name, o.browser.path.as_deref().unwrap_or(""))?;
                        let site_id = t.site_id(&o.host)?;
                        let r = t.open_row(&NewRow { user, start_ms: o.start_ms, off_min: o.off_min, detail: NewDetail::Web { app_id, site_id } })?;
                        map.insert(o.row, r);
                    }
                    WebCall::UpdateLastSeen { row, end_ms } => match map.get(row) {
                        Some(r) => t.set_last_seen(r, *end_ms)?,
                        None => skipped += 1,
                    },
                    WebCall::Close { row, end_ms, flags } => match map.remove(row) {
                        Some(r) => {
                            t.close_row(&r, &Close { end_ms: *end_ms, reason: reason_of(*flags), sound: None, focus: None })?;
                        }
                        None => skipped += 1,
                    },
                }
            }
            Ok(())
        })?;
        self.web = map;
        Ok(skipped)
    }

    /// Write the calls of the rule engines (sound rows and focus rows). Same rules as `apply_counting`.
    pub fn apply_rows(&mut self, store: &mut Store, user: i64, calls: &[RowCall]) -> Result<usize, StoreError> {
        if calls.is_empty() {
            return Ok(0);
        }
        let mut map = self.rules.clone();
        let mut skipped = 0usize;
        let mut gone = self.deleted.clone();
        store.transaction(|t| {
            for call in calls {
                match call {
                    RowCall::Open { row, start_ms, off_min, detail, .. } => {
                        let (nd, info) = match detail {
                            RowDetail::Sound { device_name, device_kind } => {
                                (NewDetail::Sound { audio_id: t.audio_id(device_name, audio_type(*device_kind))? }, None)
                            }
                            RowDetail::Focus { planned_min, level } => (
                                NewDetail::Focus { planned_min: i64::from(*planned_min), level: i64::from(*level) },
                                Some(FocusInfo { planned_min: i64::from(*planned_min), level: i64::from(*level) }),
                            ),
                        };
                        let r = t.open_row(&NewRow { user, start_ms: *start_ms, off_min: *off_min, detail: nd })?;
                        map.insert(*row, (r, info));
                        gone.remove(row);
                    }
                    RowCall::Note { row, end_ms, sound, focus } => match map.get(row) {
                        Some((r, info)) => {
                            t.set_last_seen(r, *end_ms)?;
                            if let Some(s) = sound {
                                t.note_sound(r, &sound_stats(s))?;
                            }
                            if let (Some(f), Some(i)) = (focus, info) {
                                t.note_focus(r, &focus_stats(*i, f))?;
                            }
                        }
                        None if gone.contains(row) => {}
                        None => skipped += 1,
                    },
                    RowCall::Close { row, end_ms, flags, sound, focus } => match map.remove(row) {
                        Some((r, info)) => {
                            let focus = match (focus, info) {
                                (Some(f), Some(i)) => Some(focus_stats(i, f)),
                                _ => None,
                            };
                            t.close_row(
                                &r,
                                &Close { end_ms: *end_ms, reason: reason_of(*flags), sound: sound.as_ref().map(sound_stats), focus },
                            )?;
                        }
                        None if gone.contains(row) => {
                            gone.remove(row);
                        }
                        None => skipped += 1,
                    },
                }
            }
            Ok(())
        })?;
        self.rules = map;
        self.deleted = gone;
        Ok(skipped)
    }

    /// The id of the row of an engine, as the store names it (`<dev>:<seq>`, door F).
    pub fn rule_row_id(&self, row: RuleRow) -> Option<RowId> {
        self.rules.get(&row).map(|(r, _)| r.id)
    }

    /// A person's delete removed these open rows (data-format 5.4). The core and the engines may still call them.
    pub fn rows_deleted(&mut self, rows: &[RowRef]) {
        self.counting.retain(|_, r| !rows.contains(r));
        self.web.retain(|_, r| !rows.contains(r));
        let gone: Vec<RuleRow> = self.rules.iter().filter(|(_, (r, _))| rows.contains(r)).map(|(k, _)| *k).collect();
        for k in gone {
            self.rules.remove(&k);
            self.deleted.insert(k);
        }
    }

    /// The counting core has stopped (every row was closed): its names are free.
    pub fn counting_reset(&mut self) {
        self.counting.clear();
    }
}
