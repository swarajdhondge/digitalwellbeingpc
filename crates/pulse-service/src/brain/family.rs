//! Family mode in the brain (`spec/door.md` E.7 and C).
//!
//! The state of a user is [`Lock`]: on or off, the record of the PIN (never the PIN), the wrong tries in a row and the moment
//! until which a try is refused. It is kept in the four settings `device.family.*` of the data file, so a restart changes nothing.
//!
//! The lock is applied in `calls.rs`, at the one place where every call of every connection passes: a call with `Family lock: yes`
//! from an `os_user` connection gets `pin_required` while family mode is on. A PIN session is a connection whose caller was
//! changed to `pin_session` by `pin.open`. It is bound to that connection and so to its user. It ends with `pin.close`, with the
//! end of the connection, when family mode is switched off, and 10 minutes after `pin.open`.

use super::calls::{parse, to_value};
use super::*;
use crate::errors::{CallResult, DoorError};
use crate::family::PinFault;
use pulse_store::SettingValue;
use super::change::Limit;
use pulse_types::family::*;
use std::collections::BTreeMap;

const KEY_ON: &str = "device.family.on";
const KEY_PIN: &str = "device.family.pin";
const KEY_WRONG: &str = "device.family.wrong";
const KEY_WAIT: &str = "device.family.wait_until_ms";
const KEY_LAST_WRONG: &str = "device.family.last_wrong_ms";
const KEY_UNLOCK: &str = "device.family.unlock_minutes";
/// Who set each rule: one text of JSON, `{"goal":"parent","limit:discord":"parent"}`. A rule that is not in it has no mark.
const KEY_SET_BY: &str = "device.family.set_by";

/// How long the answer about "is this account an administrator" is kept.
const ADMIN_CACHE_MS: u64 = 60_000;
/// `pin.open` tries a user may make at once, and the time that gives one try back (security.
const PIN_TRY_BURST: u32 = 10;
const PIN_TRY_REFILL_MS: u64 = 1000;

/// Family mode of one user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Lock {
    pub on: bool,
    /// The record of the PIN (`crate::family`), empty while family mode is off.
    pub pin: String,
    /// The wrong PINs in a row.
    pub wrong: u32,
    /// A try with the PIN before this UTC moment is refused. 0: no wait.
    pub wait_until_ms: i64,
    /// When the last wrong PIN was typed (UTC ms); 0: none since the last right PIN. The parent reads it with the count and the
    /// right PIN sets both back to 0.
    pub last_wrong_ms: i64,
    /// Minutes that a PIN session lasts after the PIN; one of `PIN_UNLOCK_CHOICES`; 0: until the parent locks it again.
    pub unlock_minutes: u32,
}

impl Default for Lock {
    fn default() -> Lock {
        Lock { on: false, pin: String::new(), wrong: 0, wait_until_ms: 0, last_wrong_ms: 0, unlock_minutes: PIN_UNLOCK_DEFAULT_MINUTES }
    }
}

/// Does the family lock apply to this call? It does for every call that has `Family lock: yes`, with one exception: a
/// `settings.set` that holds only the notes of the window itself (its place, the first-run mark, the notice marks). They are not
/// rules, and the main screen writes them with no person at the keys, so a child's screen must be able to keep them.
pub(crate) fn lock_applies(method: &str, params: &Value) -> bool {
    if method != "settings.set" {
        return true;
    }
    const WINDOW_NOTES: [&str; 4] = ["window_state", "first_run_completed", "close_to_tray_hint_shown", "import_notice_closed"];
    match params.as_object() {
        Some(o) if !o.is_empty() => !o.keys().all(|k| WINDOW_NOTES.contains(&k.as_str())),
        _ => true,
    }
}

impl Brain {
    pub(super) fn set_by_map(&self) -> BTreeMap<String, String> {
        let text = self.store.setting_text(self.user.store_id, KEY_SET_BY).unwrap_or_else(|e| {
            self.log.error("could not read who set the rules", Some(&e));
            None
        });
        text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    /// Mark who set the rules that a change touched (`rules.get`, `set_by`). While family mode is on, a change comes only from a
    /// PIN session (or an AI change that the parent confirmed): the mark is `parent`. A change with family mode off removes the
    /// mark, as the rule is the person's own again.
    pub(super) fn record_set_by(&mut self, old: &Rules, new: &Rules, limit: Option<&Limit>, by: CallerKind, admin: bool, m: Moment) {
        let mut map = self.set_by_map();
        let parent = self.user.family.on && by != CallerKind::Unknown;
        let mut mark = |key: String, changed: bool| {
            if changed {
                if parent {
                    map.insert(key, "parent".to_string());
                } else {
                    map.remove(&key);
                }
            }
        };
        mark("goal".into(), old.goal != new.goal);
        mark("break".into(), old.break_reminder != new.break_reminder);
        mark("winddown".into(), old.winddown != new.winddown);
        mark("focus".into(), old.focus != new.focus);
        mark("hearing".into(), old.hearing != new.hearing);
        match limit {
            Some(Limit::Put(l)) => {
                mark(format!("limit:{}", l.app.as_str()), true);
                //: the system site block takes only the rules that an admin set (`admin:<app key>`) or that a parent set
                // (`limit:<app key>`). A later change by another person takes the admin mark away.
                let key = format!("admin:{}", l.app.as_str());
                if admin && !parent {
                    map.insert(key, "admin".to_string());
                } else {
                    map.remove(&key);
                }
            }
            Some(Limit::Delete(app)) => {
                map.remove(&format!("limit:{}", app.as_str()));
                map.remove(&format!("admin:{}", app.as_str()));
            }
            None => {}
        }
        let text = serde_json::to_string(&map).unwrap_or_default();
        if let Err(e) = self.store.transaction(|t| t.set_setting(self.user.store_id, KEY_SET_BY, Some(SettingValue::Text(text.clone())), m.utc_ms)) {
            self.log.error("could not save who set the rules", Some(&e));
        }
    }

    /// The call that is handled now comes from an administrator: an elevated token or uid 0, or an account that is an
    /// administrator (the same answer as for family mode). Only asked in system mode, and only while a connection makes the call.
    pub(super) fn call_is_admin(&mut self, m: Moment) -> bool {
        if self.run_mode != RunMode::System {
            return false;
        }
        if self.call_admin {
            return true;
        }
        match self.call_conn {
            Some(conn) => self.conn_is_admin_account(conn, m),
            None => false,
        }
    }

    /// `rules.get`: the rules, and for each one that a parent set, `set_by: "parent"` (door E.2). A rule with no mark has no field.
    pub(crate) fn rules_with_set_by(&self, m: Moment) -> CallResult {
        let mut v = to_value(&self.rules_at(m))?;
        let map = self.set_by_map();
        if map.is_empty() {
            return Ok(v);
        }
        let put = |o: Option<&mut Value>, key: &str| {
            if let (Some(Value::Object(o)), Some(by)) = (o, map.get(key)) {
                o.insert("set_by".to_string(), Value::String(by.clone()));
            }
        };
        for k in ["goal", "break", "winddown", "focus", "hearing"] {
            put(v.get_mut(k), k);
        }
        if let Some(Value::Array(limits)) = v.get_mut("limits") {
            for l in limits {
                let key = format!("limit:{}", l.get("app").and_then(Value::as_str).unwrap_or_default());
                put(Some(l), &key);
            }
        }
        Ok(v)
    }

    /// Read family mode of the current user from the data file.
    pub(crate) fn load_family(&mut self) {
        let uid = self.user.store_id;
        let read = |s: &Store| -> Result<Lock, StoreError> {
            Ok(Lock {
                on: s.setting_int(uid, KEY_ON)?.unwrap_or(0) != 0,
                pin: s.setting_text(uid, KEY_PIN)?.unwrap_or_default(),
                wrong: u32::try_from(s.setting_int(uid, KEY_WRONG)?.unwrap_or(0).max(0)).unwrap_or(u32::MAX),
                wait_until_ms: s.setting_int(uid, KEY_WAIT)?.unwrap_or(0).max(0),
                last_wrong_ms: s.setting_int(uid, KEY_LAST_WRONG)?.unwrap_or(0).max(0),
                unlock_minutes: s
                    .setting_int(uid, KEY_UNLOCK)?
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|n| PIN_UNLOCK_CHOICES.contains(n))
                    .unwrap_or(PIN_UNLOCK_DEFAULT_MINUTES),
            })
        };
        match read(&self.store) {
            Ok(lock) => self.user.family = lock,
            Err(e) => self.log.error("could not read family mode from the data file", Some(&e)),
        }
    }

    fn save_family(&mut self, m: Moment, lock: &Lock) -> Result<(), DoorError> {
        let uid = self.user.store_id;
        let now = m.utc_ms;
        let r = self.store.transaction(|t| {
            t.set_setting(uid, KEY_ON, Some(SettingValue::Int(i64::from(lock.on))), now)?;
            t.set_setting(uid, KEY_PIN, Some(SettingValue::Text(lock.pin.clone())), now)?;
            t.set_setting(uid, KEY_WRONG, Some(SettingValue::Int(i64::from(lock.wrong))), now)?;
            t.set_setting(uid, KEY_WAIT, Some(SettingValue::Int(lock.wait_until_ms)), now)?;
            t.set_setting(uid, KEY_LAST_WRONG, Some(SettingValue::Int(lock.last_wrong_ms)), now)?;
            t.set_setting(uid, KEY_UNLOCK, Some(SettingValue::Int(i64::from(lock.unlock_minutes))), now)?;
            Ok(())
        });
        r.map_err(|e| self.store_fault("could not save family mode", &e))
    }

    /// The milliseconds that a try with the PIN is refused for, from `m`.
    fn pin_wait_ms(&self, m: Moment) -> u64 {
        let until = self.user.family.wait_until_ms;
        if until <= m.utc_ms {
            return 0;
        }
        // A moment far ahead (a clock that went back) never holds a person for more than the longest wait.
        u64::try_from(until - m.utc_ms).unwrap_or(0).min(u64::from(PIN_WAIT_MAX_SECONDS) * 1000)
    }

    /// Is the account of this connection an administrator? Asked at most once a minute for each user.
    fn conn_is_admin_account(&mut self, conn: ConnId, m: Moment) -> bool {
        let Some(who) = self.conns.get(&conn).map(|c| c.identity.clone()) else { return false };
        if who.account_admin {
            return true;
        }
        if let Some((at, answer)) = self.admin_cache.get(&who.sys_id) {
            if m.mono_ms.saturating_sub(*at) < ADMIN_CACHE_MS {
                return *answer;
            }
        }
        let answer = crate::os::account_is_admin(&who);
        self.admin_cache.insert(who.sys_id, (m.mono_ms, answer));
        answer
    }

    /// Family mode as the connection sees it (`status.get`, `family.set`).
    pub(crate) fn family_state(&mut self, conn: ConnId, m: Moment) -> FamilyState {
        // The light version runs as the child: family mode cannot hold there, so the other facts do not matter.
        let light = self.run_mode == RunMode::User;
        let child_is_admin = !light && !self.user.family.on && self.conn_is_admin_account(conn, m);
        let pin_session = self.conns.get(&conn).is_some_and(|c| c.caller == CallerKind::PinSession);
        let wait_seconds = u32::try_from(self.pin_wait_ms(m).div_ceil(1000)).unwrap_or(u32::MAX);
        FamilyState { on: self.user.family.on, light, child_is_admin, pin_session, wait_seconds, unlock_minutes: self.user.family.unlock_minutes }
    }

    /// Before each call: a PIN session ends 10 minutes after `pin.open`, whatever the calls. A call does not keep it alive: a
    /// program of the child that holds the connection of the screen would otherwise keep the parent's rights for ever (review
    /// 2026-12-20, door item 2). `pin.close` ends it sooner.
    pub(crate) fn pin_session_tick(&mut self, conn: ConnId, _method: &str, m: Moment) {
        let Some(c) = self.conns.get_mut(&conn) else { return };
        if c.caller != CallerKind::PinSession {
            return;
        }
        // 0 minutes: "until I lock it". The session then ends by `pin.close`, by a lock or sign-out of the screen, or with the connection.
        let minutes = self.user.family.unlock_minutes;
        if minutes != 0 && m.mono_ms.saturating_sub(c.pin_last) > u64::from(minutes) * 60_000 {
            c.caller = CallerKind::OsUser;
            self.log.info("a PIN session ended: the unlock time passed");
        }
    }

    /// `pin.open`: a parent types the PIN. A right PIN turns this connection into a PIN session.
    pub(crate) fn pin_open(&mut self, conn: ConnId, params: Value, m: Moment) -> CallResult {
        let p: pulse_types::family::PinOpenParams = parse(params)?;
        if !self.user.family.on {
            return Err(DoorError::bad_params("family_off"));
        }
        // While the wait runs, no try is made and none is counted.
        let wait = self.pin_wait_ms(m);
        if wait > 0 {
            return Err(DoorError::busy(u32::try_from(wait).unwrap_or(u32::MAX)));
        }
        // Each try is a full hash on this thread. A user gets a few at once and then one a second, right or wrong. Not counted as wrong.
        let (mut tokens, mut last) = self.pin_tries.get(&self.sys_id).copied().unwrap_or((PIN_TRY_BURST, m.mono_ms));
        let add = m.mono_ms.saturating_sub(last) / PIN_TRY_REFILL_MS;
        tokens = tokens.saturating_add(u32::try_from(add).unwrap_or(u32::MAX)).min(PIN_TRY_BURST);
        last = if tokens == PIN_TRY_BURST { m.mono_ms } else { last.saturating_add(add * PIN_TRY_REFILL_MS) };
        if tokens == 0 {
            self.pin_tries.insert(self.sys_id.clone(), (0, last));
            return Err(DoorError::busy(u32::try_from(PIN_TRY_REFILL_MS).unwrap_or(1000)));
        }
        self.pin_tries.insert(self.sys_id.clone(), (tokens - 1, last));
        let right = match crate::family::verify_pin(&p.pin, &self.user.family.pin) {
            Ok(r) => r,
            Err(why) => {
                self.log.error(&format!("family mode: {why}"), None);
                return Err(DoorError::internal());
            }
        };
        if !right {
            let mut next = self.user.family.clone();
            next.wrong = next.wrong.saturating_add(1);
            next.last_wrong_ms = m.utc_ms;
            let wait = crate::family::wait_after_ms(next.wrong);
            next.wait_until_ms = if wait > 0 { m.utc_ms.saturating_add(i64::try_from(wait).unwrap_or(i64::MAX)) } else { 0 };
            self.user.family = next;
            let saved = self.save_family(m, &self.user.family.clone());
            self.log.warning(&format!("a wrong family PIN was typed ({} in a row)", self.user.family.wrong));
            saved?;
            let mut e = DoorError::bad_params("pin_wrong");
            if wait > 0 {
                if let Some(d) = e.data.as_mut() {
                    d.retry_after_ms = Some(u32::try_from(wait).unwrap_or(u32::MAX));
                }
            }
            return Err(e);
        }
        // The parent reads the count in this answer, so the right PIN is also the moment it is seen: both go back to 0.
        let (wrong_tries, last_wrong_ms) = (self.user.family.wrong, self.user.family.last_wrong_ms);
        if wrong_tries != 0 || self.user.family.wait_until_ms != 0 || last_wrong_ms != 0 {
            let mut next = self.user.family.clone();
            next.wrong = 0;
            next.wait_until_ms = 0;
            next.last_wrong_ms = 0;
            self.save_family(m, &next)?;
            self.user.family = next;
        }
        if let Some(c) = self.conns.get_mut(&conn) {
            c.caller = CallerKind::PinSession;
            c.pin_last = m.mono_ms;
        }
        self.log.info("a PIN session was opened");
        to_value(&PinOpenResult { expires_after_seconds: self.user.family.unlock_minutes * 60, wrong_tries, last_wrong_ms })
    }

    /// `pin.close`.
    pub(crate) fn pin_close(&mut self, conn: ConnId) -> CallResult {
        if let Some(c) = self.conns.get_mut(&conn) {
            c.caller = CallerKind::OsUser;
        }
        self.log.info("a PIN session was closed");
        Ok(serde_json::json!({}))
    }

    /// `family.set`. With family mode on, the lock lets only a PIN session in.
    ///: an administrator turns family mode on for another user of the PC, or sets that user's PIN anew. Full install only.
    fn family_set_for(&mut self, conn: ConnId, p: &FamilySetParams, user: &str, m: Moment) -> CallResult {
        if self.run_mode == RunMode::User {
            return Err(DoorError::not_allowed("light_install"));
        }
        if !self.conn_is_admin_account(conn, m) {
            return Err(DoorError::not_allowed("admin_needed"));
        }
        if !p.on {
            return Err(DoorError::bad_field("user_needs_on", "user"));
        }
        let Some(pin) = &p.pin else { return Err(DoorError::bad_field("field_missing", "pin")) };
        let key = self.user_keys().into_iter().find(|k| *k == user || k.split_once(':').is_some_and(|(_, n)| n == user));
        let Some(key) = key else { return Err(DoorError::bad_field("unknown_user", "user")) };
        // The account of the child must be no administrator, as for `family.set` of the child itself.
        // A child with no connection now: the answer of the last connection counts. Windows cannot tell it from the name alone, so a
        // child who has not signed in since the service started is refused until they do (door item 8).
        let seen = self.seen_account_admin.get(&key).copied();
        if seen.is_none() && cfg!(windows) && !self.conns.values().any(|c| c.identity.sys_id == key) {
            return Err(DoorError::not_allowed("child_must_sign_in"));
        }
        let identity = self.conns.values().find(|c| c.identity.sys_id == key).map(|c| c.identity.clone()).unwrap_or_else(|| Identity {
            sys_kind: crate::os::os_code(),
            sys_id: key.clone(),
            admin: false,
            account_admin: seen.unwrap_or(false),
            pid: None,
            audit_token: None,
            impersonation: None,
        });
        if key == self.sys_id || crate::os::account_is_admin(&identity) {
            return Err(DoorError::not_allowed("child_is_admin"));
        }
        let back = self.sys_id.clone();
        self.switch_to(&key);
        let done = crate::family::hash_pin(pin, self.pin_cost).map_err(|why| {
            self.log.error(&format!("family mode: {why}"), None);
            DoorError::internal()
        });
        let result = done.and_then(|record| {
            // A PIN set anew keeps the unlock time that the parent chose; a first switch-on starts with the default.
            let unlock_minutes = if self.user.family.on { self.user.family.unlock_minutes } else { PIN_UNLOCK_DEFAULT_MINUTES };
            let next = Lock { on: true, pin: record, wrong: 0, wait_until_ms: 0, last_wrong_ms: 0, unlock_minutes };
            self.save_family(m, &next)?;
            self.user.family = next;
            self.log.info("family mode was switched on, or the PIN set, by an administrator");
            to_value(&self.family_state(conn, m))
        });
        self.switch_to(&back);
        result
    }

    /// `family.users`: the accounts that the administrator may name in `family.set` `user`: every user that Pulse knows, except
    /// the caller and the account of the service, and with its own family state. Full install and administrator only; the same refusals as `family.set` with `user`.
    pub(crate) fn family_users(&mut self, conn: ConnId, m: Moment) -> CallResult {
        if self.run_mode == RunMode::User {
            return Err(DoorError::not_allowed("light_install"));
        }
        if !self.conn_is_admin_account(conn, m) {
            return Err(DoorError::not_allowed("admin_needed"));
        }
        let mut users = Vec::new();
        for key in self.user_keys() {
            // The caller is not a child, and the account that runs the service (SYSTEM, root) is no person.
            if key == self.sys_id || key == self.own_identity.sys_id {
                continue;
            }
            let on = self.parked.get(&key).is_some_and(|s| s.user.family.on);
            // A parent reads a name, never a SID or a uid. When the system cannot tell the name, the raw id stands in and the log says so.
            let name = crate::os::account_name_of(&key).unwrap_or_else(|| {
                self.log.error("family.users: the system gave no name for an account; its id is shown", None);
                key.clone()
            });
            users.push(FamilyUser { user: key, name, on });
        }
        to_value(&FamilyUsersResult { users })
    }

    pub(crate) fn family_set(&mut self, conn: ConnId, params: Value, m: Moment) -> CallResult {
        let p: FamilySetParams = parse(params)?;
        if let Some(pin) = &p.pin {
            match crate::family::check_new_pin(pin) {
                Ok(()) => {}
                Err(PinFault::Length) => return Err(DoorError::bad_field("bad_pin_length", "pin")),
                Err(PinFault::TooEasy) => return Err(DoorError::bad_field("pin_too_easy", "pin")),
            }
        }
        if let Some(user) = p.user.clone() {
            if p.unlock_minutes.is_some() {
                return Err(DoorError::bad_field("unlock_not_with_user", "unlock_minutes"));
            }
            return self.family_set_for(conn, &p, &user, m);
        }
        // The unlock time. The call has `Family lock: yes`, so with family mode on only a PIN session gets here.
        if let Some(minutes) = p.unlock_minutes {
            if !PIN_UNLOCK_CHOICES.contains(&minutes) {
                return Err(DoorError::bad_field("bad_unlock", "unlock_minutes"));
            }
            if !self.user.family.on || !p.on {
                return Err(DoorError::bad_params("family_off"));
            }
            if minutes != self.user.family.unlock_minutes {
                let next = Lock { unlock_minutes: minutes, ..self.user.family.clone() };
                self.save_family(m, &next)?;
                self.user.family = next;
                self.log.info("the family unlock time was changed");
            }
        }
        if p.on {
            let switching_on = !self.user.family.on;
            if switching_on {
                // Family mode holds only where the child cannot remove Pulse (full install) and is not an administrator.
                if self.run_mode == RunMode::User {
                    return Err(DoorError::not_allowed("light_install"));
                }
                if self.conn_is_admin_account(conn, m) {
                    return Err(DoorError::not_allowed("child_is_admin"));
                }
                //: on a PC-wide install only an administrator turns family mode on and sets the PIN (for the child, with `user`).
                return Err(DoorError::not_allowed("admin_needed"));
            }
            match (&p.pin, switching_on) {
                (None, true) => return Err(DoorError::bad_field("field_missing", "pin")),
                (Some(pin), _) => {
                    let record = crate::family::hash_pin(pin, self.pin_cost).map_err(|why| {
                        self.log.error(&format!("family mode: {why}"), None);
                        DoorError::internal()
                    })?;
                    let next = Lock { on: true, pin: record, wrong: 0, wait_until_ms: 0, last_wrong_ms: 0, unlock_minutes: self.user.family.unlock_minutes };
                    self.save_family(m, &next)?;
                    self.user.family = next;
                    self.log.info(if switching_on { "family mode was switched on" } else { "the family PIN was changed" });
                }
                (None, false) => {}
            }
        } else if self.user.family.on {
            let next = Lock::default();
            self.save_family(m, &next)?;
            self.user.family = next;
            // Every PIN session of this user ends: there is nothing left to hold.
            let me = self.sys_id.clone();
            for c in self.conns.values_mut().filter(|c| c.identity.sys_id == me && c.caller == CallerKind::PinSession) {
                c.caller = CallerKind::OsUser;
            }
            self.log.info("family mode was switched off");
        }
        let state = self.family_state(conn, m);
        to_value(&state)
    }
}
