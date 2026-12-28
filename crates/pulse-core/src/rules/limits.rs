//! App limits (port of `Services/AppLimitService.cs`, `Models/AppLimit.cs`).
//!
//! A limit is per app (the normalized key). It is reached when the schedule window is on and now is inside it, or
//! when the daily cap is not 0 and today's time of the app has reached it. 2.x checks at every app switch and every
//! 30 s. This engine checks at every app switch, at a change of a limit, and at its due moments: the moment at which
//! the cap will be reached, the next start of the schedule window, and the next time that it may act again
//! (up to 30 s earlier than 2.x). It never polls.
//!
//! What it does when a limit is reached and it may act again:
//! - Block and Hide: ask the helper to minimize the app (stage 1; real blocking is stage 5), unless the app is in the
//!   "failed to minimize" set. A failed minimize puts the app in that set until the service restarts.
//! - Always: raise the `limit` alert, with the text `Notify_AppLimitWarn` for Warn and `Notify_AppLimitMinimized`
//!   for the other two.
//! - "More time" ([`Limits::more_time`]): a reached limit is set aside for 5 minutes at a time, like a clock timer,
//!   up to 1 hour in all for each limit and local day (`MORE_TIME_MAX_MS`). When the 5 minutes end, the limit acts at once
//!   again if it still holds. After the hour the only way is to raise the limit.
//! - Limits are on apps only. A key that starts with `category:` or `site:` is refused ([`refused_key_reason`]).
//!
//! "May act again" is `IsDueAgain`: Warn repeats as the limit says (null is 15 minutes, 0 is once a calendar day);
//! Block and Hide repeat after a cooldown of 5 s.
//!
//! A decision of this port: while an app stays in front and over its limit, 2.x acts again at the first 30 s check
//! after `IsDueAgain` says yes. For Block and Hide that is every 30 s. Pulse 3 keeps this as the due moment
//! `last action + 30 s` (`STAY_REPEAT_MS`), and uses the cooldown of 5 s only after an app switch.

use super::keeper::{Held, HoldReason};
use super::zone::{in_window, minute_of_day, next_local_minute};
use super::{wake_at_utc, AlertDraft, AlertOp, ButtonDraft, Cmd, CmdSource, Ctx, Out, RulesError, Save};
use crate::rules::alerts::args;
use crate::time::{local_day, MS_PER_MINUTE};
use pulse_types::change::LimitPutParams;
use pulse_types::model::{AlertKind, AppKey, ClickTarget, Enforcement, LimitRule, Stamp};
use std::collections::{HashMap, HashSet};

/// `AppLimitService.MinimizeCooldown`: 5 s (AL:26).
pub const MINIMIZE_COOLDOWN_MS: i64 = 5_000;
/// `AppLimitService.DefaultRemindEveryMinutes`: 15 (AL:132).
pub const DEFAULT_REMIND_EVERY_MINUTES: u32 = 15;
/// The 2.x check interval, kept as the repeat of a Block or Hide limit while the app stays in front (see the
/// module text).
pub const STAY_REPEAT_MS: i64 = 30_000;
/// The editor cap of a daily limit: 1440 minutes (AppLimitsView.xaml.cs:348).
pub const MAX_DAILY_MINUTES: u32 = 1440;
/// "More time": a reached limit is set aside for 5 minutes.
pub const MORE_TIME_MS: i64 = 5 * MS_PER_MINUTE;
/// The most "more time" for one limit on one local day: 1 hour in all ("just like samsung clock").
pub const MORE_TIME_MAX_MS: i64 = 60 * MS_PER_MINUTE;
/// The start of a key that is no app: a category or a site. Limits are on apps only.
const CATEGORY_PREFIX: &str = "category:";
const SITE_PREFIX: &str = "site:";

/// The reason word (`bad_params`) for a limit key that is no app, or None for an app key.
pub fn refused_key_reason(key: &str) -> Option<&'static str> {
    let lower = key.to_lowercase();
    if lower.starts_with(CATEGORY_PREFIX) {
        Some("unknown_category")
    } else if lower.starts_with(SITE_PREFIX) {
        Some("unknown_site")
    } else {
        None
    }
}

/// `HasReachedLimit`: the schedule window is on and now is inside it, or the cap is reached. `used_ms` is the time
/// of the app today, with the open row. 2.x names the public form `IsLimitExceeded`.
pub fn is_limit_reached(limit: &LimitRule, now_utc_ms: i64, off_min: i32, used_ms: i64) -> bool {
    let in_schedule = limit
        .schedule
        .as_ref()
        .is_some_and(|w| in_window(minute_of_day(now_utc_ms, off_min), w.start_minute, w.end_minute));
    in_schedule || (limit.daily_minutes > 0 && used_ms >= i64::from(limit.daily_minutes) * MS_PER_MINUTE)
}

/// `AppLimitService.IsDueAgain`: whether Pulse should act again for an app that is over its limit. `last_utc_ms`
/// is the time of the last action for this app, or None.
pub fn is_due_again(limit: &LimitRule, last_utc_ms: Option<i64>, now_utc_ms: i64, off_min: i32) -> bool {
    let Some(last) = last_utc_ms else { return true };
    if limit.enforcement != Enforcement::Warn {
        return now_utc_ms - last >= MINIMIZE_COOLDOWN_MS;
    }
    let every = limit.remind_every_minutes.unwrap_or(DEFAULT_REMIND_EVERY_MINUTES);
    if every == 0 {
        local_day(last, off_min) != local_day(now_utc_ms, off_min)
    } else {
        now_utc_ms - last >= i64::from(every) * MS_PER_MINUTE
    }
}

#[derive(Debug, Default)]
pub struct Limits {
    limits: HashMap<String, LimitRule>,
    failed: HashSet<String>,
    /// The time of the last action by app: UTC ms (2.x `_lastActionTime`).
    last_action: HashMap<String, i64>,
    seen: Option<String>,
    /// A limit that "more time" set aside: its key and the UTC moment where the 5 minutes end.
    extension: HashMap<String, i64>,
    /// The local day and the "more time" taken on it (ms, at most `MORE_TIME_MAX_MS`), by limit key.
    more_time_day: HashMap<String, (i64, i64)>,
    dirty: bool,
    /// The due moment of the last answer, UTC ms.
    due_utc_ms: Option<i64>,
    /// Full version: a reached Block limit does not minimize; the keeper closes the app and keeps it closed.
    pub close: bool,
}

fn key_of(app: &AppKey) -> String {
    app.as_str().to_lowercase()
}

impl Limits {
    pub fn new(limits: Vec<LimitRule>) -> Limits {
        let mut l = Limits::default();
        for r in limits {
            l.limits.insert(key_of(&r.app), r);
        }
        l.dirty = true;
        l
    }

    /// The time today that counts for a limit: the time of the app.
    pub fn used_ms(&self, limit_key: &AppKey, ctx: &Ctx) -> i64 {
        let other = ctx.usage.other_pcs_apps_ms_today();
        // The keys of one confirmed alias group are one app, on this PC and on the others (spec/linking.md 10).
        let aliases = ctx.usage.aliases();
        let group = aliases.app_of(limit_key.as_str());
        let linked: i64 = other.iter().filter(|(a, _)| aliases.app_of(a.as_str()) == group).map(|(_, ms)| ms).sum();
        let same_group_here: i64 = ctx
            .usage
            .apps_ms_today()
            .iter()
            .filter(|(a, _)| key_of(a) != key_of(limit_key) && aliases.app_of(a.as_str()) == group)
            .map(|(_, ms)| ms)
            .sum();
        ctx.usage.app_ms_today(limit_key) + same_group_here + linked
    }

    /// The "more time" taken today as text, one `day:ms key` line for each limit that used it, for the setting
    /// `device.limits.more_time` (data-format 3.5). Only the entries of `today` are kept.
    pub fn more_time_text(&self, today: i64) -> String {
        let mut v: Vec<String> = self.more_time_day.iter().filter(|(_, (d, _))| *d == today).map(|(k, (d, ms))| format!("{d}:{ms} {k}")).collect();
        v.sort();
        v.join("\n")
    }

    /// Read the text of `more_time_text` at the start of the service. An older line `day key` (the once-a-day rule) counts as
    /// one 5 minute step taken on that day.
    pub fn restore_more_time(&mut self, text: &str) {
        for line in text.lines() {
            let Some((head, key)) = line.split_once(' ') else { continue };
            let entry = match head.split_once(':') {
                Some((day, ms)) => day.parse::<i64>().ok().zip(ms.parse::<i64>().ok()),
                None => head.parse::<i64>().ok().map(|d| (d, MORE_TIME_MS)),
            };
            if let Some((d, ms)) = entry {
                self.more_time_day.insert(key.to_string(), (d, ms.clamp(0, MORE_TIME_MAX_MS)));
            }
        }
    }

    /// The "more time" taken by this key on the local day `today`, in ms.
    fn more_time_taken(&self, key: &str, today: i64) -> i64 {
        self.more_time_day.get(key).filter(|(d, _)| *d == today).map_or(0, |(_, ms)| *ms)
    }

    /// What a face needs to know of one limit now: whether it is reached (and not set aside), and whether "more time" can
    /// be taken (less than 1 hour of it taken today for this limit).
    pub fn status(&self, limit_key: &AppKey, ctx: &Ctx) -> (bool, bool) {
        let key = key_of(limit_key);
        let Some(limit) = self.limits.get(&key).filter(|l| l.enabled) else { return (false, false) };
        if self.extension.get(&key).is_some_and(|u| ctx.now.utc_ms < *u) {
            return (false, false);
        }
        let reached = is_limit_reached(limit, ctx.now.utc_ms, ctx.now.offset_min, self.used_ms(limit_key, ctx));
        let taken = self.more_time_taken(&key, local_day(ctx.now.utc_ms, ctx.now.offset_min));
        (reached, reached && taken + MORE_TIME_MS <= MORE_TIME_MAX_MS)
    }

    /// "More time": the reached limit of this key is set aside for 5 minutes. It can be asked again each time the
    /// limit is reached, up to 1 hour in all for each local day. Errors: `NoLimit` (no enabled limit), `LimitNotReached`,
    /// `MoreTimeUsed` (the hour is taken today). Answers the UTC moment where the 5 minutes end. The caller decides who may ask (never a linked device; in family mode only with the PIN).
    pub fn more_time(&mut self, app: &AppKey, ctx: &Ctx) -> Result<(i64, Out), RulesError> {
        let key = key_of(app);
        let (reached, available) = self.status(app, ctx);
        if !self.limits.get(&key).is_some_and(|l| l.enabled) {
            return Err(RulesError::NoLimit);
        }
        if !reached {
            return Err(RulesError::LimitNotReached);
        }
        if !available {
            return Err(RulesError::MoreTimeUsed);
        }
        let today = local_day(ctx.now.utc_ms, ctx.now.offset_min);
        let until = ctx.now.utc_ms + MORE_TIME_MS;
        let taken = self.more_time_taken(&key, today) + MORE_TIME_MS;
        self.more_time_day.insert(key.clone(), (today, taken));
        self.extension.insert(key.clone(), until);
        // When the 5 minutes end, a limit that still holds acts at once, as if it had not acted before.
        self.last_action.remove(&key);
        self.dirty = true;
        let mut out = self.evaluate(ctx);
        out.saves.push(Save::LimitMoreTime(self.more_time_text(today)));
        Ok((until, out))
    }

    /// The limits, sorted by key.
    pub fn all(&self) -> Vec<LimitRule> {
        let mut v: Vec<LimitRule> = self.limits.values().cloned().collect();
        v.sort_by(|a, b| a.app.as_str().cmp(b.app.as_str()));
        v
    }

    /// `GetAppLimit`.
    pub fn get(&self, app: &AppKey) -> Option<&LimitRule> {
        self.limits.get(&key_of(app))
    }

    /// `limit.put`: creates the limit of the app or replaces it as a whole (`SaveAppLimit`: the same app updates
    /// in place). `default_name` is the display name that the app has when the call gives none. A cap of 0 with no
    /// schedule is refused (the editor of 2.x refuses it, AppLimitsView.xaml.cs:341-350).
    pub fn put(&mut self, p: &LimitPutParams, default_name: &str, ctx: &Ctx) -> Result<(LimitRule, Out), RulesError> {
        if p.daily_minutes == 0 && p.schedule.is_none() {
            return Err(RulesError::NoCapNoSchedule);
        }
        let rule = LimitRule {
            app: p.app.clone(),
            name: p.name.clone().unwrap_or_else(|| default_name.to_string()),
            enabled: p.enabled.unwrap_or(true),
            daily_minutes: p.daily_minutes.min(MAX_DAILY_MINUTES),
            schedule: p.schedule.clone(),
            enforcement: p.enforcement.unwrap_or(Enforcement::Warn),
            remind_every_minutes: p.remind_every_minutes,
            used_seconds_today: 0,
            updated: Stamp { utc_ms: ctx.now.utc_ms, offset_min: ctx.now.offset_min },
        };
        self.limits.insert(key_of(&rule.app), rule.clone());
        self.dirty = true;
        let out = self.evaluate(ctx);
        Ok((rule, out))
    }

    /// `limit.delete`: whether the app had a limit.
    pub fn delete(&mut self, app: &AppKey, ctx: &Ctx) -> (bool, Out) {
        let had = self.limits.remove(&key_of(app)).is_some();
        self.dirty = true;
        (had, self.evaluate(ctx))
    }

    /// The answer of a minimize command: a failure puts the app in the "failed to minimize" set.
    pub fn minimize_failed(&mut self, app: &AppKey) {
        self.failed.insert(key_of(app));
    }

    /// The app is in the "failed to minimize" set.
    pub fn has_failed_to_minimize(&self, app: &AppKey) -> bool {
        self.failed.contains(&key_of(app))
    }

    /// Check now if the app changed, a limit changed or an action is due; then answer with the next due moment.
    /// Call it at every step of the service: it is cheap and does nothing when nothing is due.
    pub fn evaluate(&mut self, ctx: &Ctx) -> Out {
        let mut out = Out::default();
        let now = ctx.now;
        let current = ctx.usage.current_app();
        let cur_key = current.as_ref().map(|(a, _)| key_of(a));
        let switched = cur_key != self.seen;
        self.seen = cur_key.clone();
        // A check happens at an app switch, after a change of the limits, and when the due moment of the last
        // answer has come. (2.x: `OnAppSwitched` and the 30 s timer.)
        let at_due = self.due_utc_ms.is_some_and(|d| now.utc_ms >= d);
        let dirty = self.dirty;
        self.dirty = false;
        self.due_utc_ms = None;
        let (Some((app, name)), Some(app_key)) = (current, cur_key) else { return out };
        // The limit that holds for the app in front: its own.
        let mut found: Vec<(String, LimitRule, String)> = Vec::new();
        if let Some(l) = self.limits.get(&app_key).filter(|l| l.enabled) {
            found.push((app_key.clone(), l.clone(), name));
        }
        let mut due: Option<i64> = None;
        for (lkey, limit, shown) in found {
            let d = self.evaluate_one(ctx, &mut out, &app, &app_key, &lkey, &limit, &shown, switched || dirty || at_due);
            due = match (due, d) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, None) => a,
                (None, b) => b,
            };
        }
        self.due_utc_ms = due;
        out.next_wake_mono_ms = due.map(|d| wake_at_utc(now, d));
        out
    }

    /// One limit that holds for the app in front. `due_check` says that a check is due (an app switch, a change, a due
    /// moment). Answers the next due moment of this limit.
    #[allow(clippy::too_many_arguments)]
    fn evaluate_one(
        &mut self,
        ctx: &Ctx,
        out: &mut Out,
        app: &AppKey,
        app_key: &str,
        lkey: &str,
        limit: &LimitRule,
        shown: &str,
        due_check: bool,
    ) -> Option<i64> {
        let now = ctx.now;
        // A limit that "more time" set aside does nothing until the 5 minutes end.
        if let Some(&until) = self.extension.get(lkey) {
            if now.utc_ms < until {
                return Some(until);
            }
            self.extension.remove(lkey);
        }
        let used = self.used_ms(&limit.app, ctx);
        let reached = is_limit_reached(limit, now.utc_ms, now.offset_min, used);
        // The used time is monotonic and the due moment is wall time: when the wall clock is behind, the wake finds
        // the cap reached and `at_due` false. A reached limit with no action made yet is checked at once.
        let check = due_check || (reached && !self.last_action.contains_key(lkey));
        let mut blocked = false;
        if check && reached && !is_due_again(limit, self.last_action.get(lkey).copied(), now.utc_ms, now.offset_min) {
            // Too soon after the last action (an app switch inside the cooldown).
            blocked = true;
        } else if check && reached {
            self.last_action.insert(lkey.to_string(), now.utc_ms);
            // Full version: the keeper warns, closes and keeps the app closed, with alerts of its own.
            let keeper_holds = self.close && limit.enforcement == Enforcement::Block;
            if limit.enforcement != Enforcement::Warn && !keeper_holds && !self.failed.contains(app_key) {
                out.commands.push(Cmd::Minimize { app: app.clone(), from: CmdSource::Limits });
            }
            let body = if limit.enforcement == Enforcement::Warn { "Notify_AppLimitWarn" } else { "Notify_AppLimitMinimized" };
            if !keeper_holds {
                out.alerts.push(AlertOp::Raise(AlertDraft {
                    kind: AlertKind::Limit,
                    title_key: "Notify_AppLimitTitle",
                    body_key: body,
                    args: args(&[("app", shown.to_string())]),
                    click: ClickTarget::Limits,
                    toast: true,
                    sound: true,
                    // "5 more minutes": the door call `limit.more_time` for this app.
                    buttons: vec![ButtonDraft { id: "more_time", text_key: "Ctl_MoreTime", target: Some(app.as_str().to_string()) }],
                }));
            }
        }
        let last = self.last_action.get(lkey).copied();
        self.next_due(limit, reached, blocked, last, used, ctx)
    }

    /// The apps that must stay closed now (full version): every app of a reached, enabled Block limit that is not
    /// set aside by "more time".
    pub fn held_apps(&self, ctx: &Ctx) -> Vec<Held> {
        let mut out: Vec<Held> = Vec::new();
        let mut keys: Vec<&String> = self.limits.keys().collect();
        keys.sort();
        for key in keys {
            let limit = &self.limits[key];
            if !limit.enabled || limit.enforcement != Enforcement::Block {
                continue;
            }
            if self.extension.get(key).is_some_and(|u| ctx.now.utc_ms < *u) {
                continue;
            }
            if !is_limit_reached(limit, ctx.now.utc_ms, ctx.now.offset_min, self.used_ms(&limit.app, ctx)) {
                continue;
            }
            let mut add = |app: AppKey, name: String| {
                if !out.iter().any(|h| h.app.as_str().eq_ignore_ascii_case(app.as_str())) {
                    out.push(Held { app, name, reason: HoldReason::Limit });
                }
            };
            add(limit.app.clone(), limit.name.clone());
        }
        out
    }

    /// The apps that have a Block limit that is on, reached or not (the P2 rule: while no helper is heard, the time counts as use of
    /// each of them). With the name of the app.
    pub fn block_limit_apps(&self) -> Vec<(AppKey, String)> {
        let mut out: Vec<(AppKey, String)> = Vec::new();
        let mut keys: Vec<&String> = self.limits.keys().collect();
        keys.sort();
        for key in keys {
            let limit = &self.limits[key];
            if !limit.enabled || limit.enforcement != Enforcement::Block {
                continue;
            }
            let mut add = |app: AppKey, name: String| {
                if !out.iter().any(|(a, _)| a.as_str().eq_ignore_ascii_case(app.as_str())) {
                    out.push((app, name));
                }
            };
            add(limit.app.clone(), limit.name.clone());
        }
        out
    }

    /// The next UTC moment at which the set of [`Limits::held_apps`] may grow while nothing is in front: the start of a
    /// schedule window of a Block limit, or the end of "more time".
    pub fn next_hold_change(&self, ctx: &Ctx) -> Option<i64> {
        let mut due: Option<i64> = None;
        for (key, limit) in &self.limits {
            if !limit.enabled || limit.enforcement != Enforcement::Block {
                continue;
            }
            let mut t = self.extension.get(key).copied().filter(|u| *u > ctx.now.utc_ms);
            if let Some(w) = &limit.schedule {
                let start = next_local_minute(ctx.now.utc_ms, ctx.zone, w.start_minute);
                t = Some(t.map_or(start, |x| x.min(start)));
            }
            due = match (due, t) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, None) => a,
                (None, b) => b,
            };
        }
        due
    }

    /// The next UTC moment at which the engine must look again at the app in front, or None.
    fn next_due(&self, limit: &LimitRule, reached: bool, blocked: bool, last: Option<i64>, used_ms: i64, ctx: &Ctx) -> Option<i64> {
        let now = ctx.now.utc_ms;
        if reached {
            // The moment at which `IsDueAgain` says yes after the last action; Block and Hide repeat at 30 s while
            // the app stays in front (see the module text).
            let last = last.unwrap_or(now);
            return Some(if limit.enforcement == Enforcement::Warn {
                let every = limit.remind_every_minutes.unwrap_or(DEFAULT_REMIND_EVERY_MINUTES);
                if every == 0 {
                    next_local_minute(last, ctx.zone, 0)
                } else {
                    last + i64::from(every) * MS_PER_MINUTE
                }
            } else if blocked {
                last + MINIMIZE_COOLDOWN_MS
            } else {
                last + STAY_REPEAT_MS
            });
        }
        // Not reached: the moment of the cap, and the next start of the schedule window.
        let mut due: Option<i64> = None;
        if limit.daily_minutes > 0 {
            let left = i64::from(limit.daily_minutes) * MS_PER_MINUTE - used_ms;
            if left > 0 {
                due = Some(now + left);
            }
        }
        if let Some(w) = &limit.schedule {
            let start = next_local_minute(now, ctx.zone, w.start_minute);
            due = Some(due.map_or(start, |d| d.min(start)));
        }
        due
    }
}
