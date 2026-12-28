//! One total for all PCs, and limits across PCs (`spec/linking.md` 8.2 and 10).
//!
//! Pure logic over plain values, as the rest of this crate. The caller gives the rows of every linked PC (the store
//! keeps them per `dev`, data-format 3.4) and the alias rows, and gets numbers back.
//!
//! The rules:
//! - Joint screen time of a day is the UNION of the `screen_seg` intervals of the chosen PCs, cut to the local day of
//!   the PC that looks, plus the largest `imp_ms` of the chosen PCs for a day that has one (2.x counted no intervals,
//!   so they cannot be joined: the day is marked "about"). Day totals of PCs are never added.
//! - App time is the sum per app over the chosen PCs. Two keys are one app when they are one confirmed alias group
//!   (`app_alias` state 2) or when they are the same key (compared without case).
//! - A limit counts the use of its app on every linked PC. Until an alias is confirmed, two different keys stay
//!   two apps, and the screen says so ([`LimitUse::alias_pending`]).
//! - Live notes (`live`, linking 6.4) add the minutes that another PC is using right now. A note older than
//!   [`LIVE_NOTE_MS`] counts for nothing.
//! - A PC whose clock is wrong makes rows at the wrong place; the union takes what the files say (linking 8.3, "known
//!   limit"). Nothing here guesses a clock.
//!
//! No call with a [`PcSelect::This`] choice changes a single-PC number: one PC has no overlap with itself.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::time::{local_midnight_utc, MS_PER_MINUTE};

/// The device number of a PC in the store (`dev`).
pub type PcId = i64;

/// A note of `live` is forgotten after 3 minutes (linking 6.4).
pub const LIVE_NOTE_MS: i64 = 3 * MS_PER_MINUTE;

/// The "which PCs" input of the read calls. No input means [`PcSelect::This`]: the answer is as before.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PcSelect {
    #[default]
    This,
    All,
    Some(Vec<PcId>),
}

impl PcSelect {
    /// Whether the rows of `pc` count, for the PC `this` that asks.
    pub fn includes(&self, pc: PcId, this: PcId) -> bool {
        match self {
            PcSelect::This => pc == this,
            PcSelect::All => true,
            PcSelect::Some(list) => list.contains(&pc),
        }
    }
}

/// One closed `screen_seg` row of a PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seg {
    pub pc: PcId,
    pub start_ms: i64,
    pub end_ms: i64,
    /// The IMPORTED flag: its time is already inside `imp_ms`, so it is not counted again.
    pub imported: bool,
}

/// The `imp_ms` of one day of one PC (data-format 3.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImpDay {
    pub pc: PcId,
    pub day: i64,
    pub imp_ms: i64,
}

/// The joint screen time of one day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JointDay {
    pub screen_ms: i64,
    /// A part of the day is a 2.x number that has no intervals: the screen says "about".
    pub about: bool,
}

/// The length of the union of some intervals `(start, end)`, in ms. An interval with `end <= start` counts 0.
pub fn union_ms(mut spans: Vec<(i64, i64)>) -> i64 {
    spans.retain(|(s, e)| e > s);
    spans.sort_unstable();
    let mut total = 0i64;
    let mut cur: Option<(i64, i64)> = None;
    for (s, e) in spans {
        match cur {
            Some((cs, ce)) if s <= ce => cur = Some((cs, ce.max(e))),
            Some((cs, ce)) => {
                total += ce - cs;
                cur = Some((s, e));
            }
            None => cur = Some((s, e)),
        }
    }
    if let Some((cs, ce)) = cur {
        total += ce - cs;
    }
    total
}

/// The joint screen time of the local `day` of the PC that looks (its offset `off_min`), for the chosen PCs.
pub fn joint_screen_day(
    day: i64,
    off_min: i32,
    segs: &[Seg],
    imps: &[ImpDay],
    select: &PcSelect,
    this: PcId,
) -> JointDay {
    let from = local_midnight_utc(day, off_min);
    let to = local_midnight_utc(day + 1, off_min);
    let spans: Vec<(i64, i64)> = segs
        .iter()
        .filter(|s| !s.imported && select.includes(s.pc, this))
        .map(|s| (s.start_ms.max(from), s.end_ms.min(to)))
        .collect();
    let imp = imps.iter().filter(|i| i.day == day && select.includes(i.pc, this)).map(|i| i.imp_ms).max().unwrap_or(0);
    JointDay { screen_ms: union_ms(spans) + imp, about: imp > 0 }
}

/// The state of one `app_alias` row (linking section 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AliasState {
    Proposed,
    Confirmed,
    Refused,
}

/// One `app_alias` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasRow {
    pub app_key: String,
    pub group_key: String,
    pub state: AliasState,
}

/// The alias groups, built from the rows.
#[derive(Debug, Clone, Default)]
pub struct Aliases {
    confirmed: HashMap<String, String>,
    proposed: HashMap<String, String>,
}

fn norm(key: &str) -> String {
    key.to_lowercase()
}

impl Aliases {
    pub fn new(rows: &[AliasRow]) -> Aliases {
        let mut a = Aliases::default();
        for r in rows {
            match r.state {
                AliasState::Confirmed => a.confirmed.insert(norm(&r.app_key), norm(&r.group_key)),
                AliasState::Proposed => a.proposed.insert(norm(&r.app_key), norm(&r.group_key)),
                AliasState::Refused => None,
            };
        }
        a
    }

    /// The name that all keys of one app share: the group key of a confirmed group, else the key itself.
    pub fn app_of(&self, key: &str) -> String {
        let k = norm(key);
        self.confirmed.get(&k).cloned().unwrap_or(k)
    }

    /// The key is in a proposed group that nobody confirmed yet.
    pub fn is_pending(&self, key: &str) -> bool {
        let k = norm(key);
        !self.confirmed.contains_key(&k) && self.proposed.contains_key(&k)
    }
}

/// One day total of one app on one PC (`day_app`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppMs {
    pub pc: PcId,
    pub app_key: String,
    pub ms: i64,
}

/// App time over the chosen PCs: the sum per app, keys joined by confirmed aliases. The map key is the app name of
/// [`Aliases::app_of`].
pub fn joint_app_ms(rows: &[AppMs], aliases: &Aliases, select: &PcSelect, this: PcId) -> BTreeMap<String, i64> {
    let mut out = BTreeMap::new();
    for r in rows.iter().filter(|r| select.includes(r.pc, this)) {
        *out.entry(aliases.app_of(&r.app_key)).or_insert(0) += r.ms;
    }
    out
}

/// A `live` note from another PC about an open row of an app (linking 6.4), with the time it arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveNote {
    pub pc: PcId,
    pub app_key: String,
    pub start_ms: i64,
    pub seen_ms: i64,
    pub received_ms: i64,
}

/// What a limit counts, and what the screen must say about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitUse {
    /// The time that the limit counts today, in ms: this PC's own `own_ms` is not in it; see [`limit_used_ms`].
    pub used_ms: i64,
    /// The app of the limit is in a proposed alias group: the limit counts per key until the person says yes.
    pub alias_pending: bool,
    /// Another PC is linked but no live note of it is fresh: "PC 2 may add time".
    pub may_add_time: bool,
}

/// The time of a limit today across PCs. `own_ms` is the time of this PC (its open row included, as the rules count
/// it today). `rows` are the closed `day_app` totals of today of the OTHER PCs (the caller does not give this PC's
/// rows, so nothing counts twice). `notes` are the live notes of other PCs, `now_ms` the clock, `day_start_ms` the
/// start of the local day. An app that is in no group counts by its own key on every PC. A limit across PCs counts
/// only the other PCs in `others` (the linked PCs of the person; a PC of a child is never in it).
#[allow(clippy::too_many_arguments)]
pub fn limit_used_ms(
    limit_key: &str,
    own_ms: i64,
    rows: &[AppMs],
    notes: &[LiveNote],
    aliases: &Aliases,
    others: &BTreeSet<PcId>,
    now_ms: i64,
    day_start_ms: i64,
) -> LimitUse {
    let app = aliases.app_of(limit_key);
    let mut used = own_ms;
    let mut closed_pcs = BTreeSet::new();
    for r in rows.iter().filter(|r| others.contains(&r.pc) && aliases.app_of(&r.app_key) == app) {
        used += r.ms;
        closed_pcs.insert(r.pc);
    }
    let mut fresh = BTreeSet::new();
    for n in notes {
        if !others.contains(&n.pc) || aliases.app_of(&n.app_key) != app || now_ms - n.received_ms > LIVE_NOTE_MS {
            continue;
        }
        // The open row is not in the closed totals yet: its own span counts, cut at the start of the day.
        used += (n.seen_ms - n.start_ms.max(day_start_ms)).max(0);
        fresh.insert(n.pc);
    }
    // Without a fresh note a linked PC may be using the app now: its minutes arrive with its closed rows.
    let may_add_time = others.iter().any(|pc| !fresh.contains(pc));
    LimitUse { used_ms: used, alias_pending: aliases.is_pending(limit_key), may_add_time }
}
