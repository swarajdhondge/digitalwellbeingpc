//! `import.light`: the move from the light version to the full version, as the service of the PC does it for the person
//! who calls (data-format 6.7). The folder is found from the verified account, never from the call (`crate::light_move`). The data
//! file is the one the service owns: the import is one transaction, so a day total that is not the same leaves nothing of the move.
//! The answer is a result, not an error, so the light version can say in its own words what happened.

use super::calls::to_value;
use super::*;
use crate::errors::{CallResult, DoorError};
use pulse_store::import::LightParams;
use pulse_types::change::ImportLightResult;

impl Brain {
    pub(crate) fn import_light(&mut self, m: Moment, by: CallerKind, token: Option<String>) -> CallResult {
        let say = |moved: bool, rows: u64, days: u64, reason: Option<&str>, message: &str| {
            to_value(&ImportLightResult { moved, rows, days_compared: days, reason: reason.map(str::to_string), message: message.to_string() })
        };
        if self.run_mode != RunMode::System {
            return say(false, 0, 0, Some("not_full_version"), "This is not the full version, so there is no file to move into.");
        }
        let who = self.sys_id.clone();
        let dir = match crate::light_move::light_folder_of(&who) {
            Ok(Some(d)) => d,
            Ok(None) => return say(false, 0, 0, Some("no_light_data"), "No data file of the light version was found for this person."),
            Err(why) => {
                self.log.error(&format!("the folder of the light version cannot be used: {why}"), None);
                self.remove_full_after_failed_move(m, token.as_deref());
                return say(false, 0, 0, Some("failed"), "The folder of the light version cannot be used.");
            }
        };
        let params = LightParams { sys_kind: crate::os::os_code(), sys_id: &who, now_ms: m.utc_ms };
        let rep = match self.store.import_user_mode(&dir, &params) {
            Ok(rep) => rep,
            Err(StoreError::MoveTotalsDiffer { days, first }) => {
                self.log.error(&format!("the move from the light version was stopped: {days} day totals are not the same (the first: {first}); nothing was moved"), None);
                self.remove_full_after_failed_move(m, token.as_deref());
                return say(false, 0, 0, Some("totals_differ"), "A day total was not the same after the move, so nothing was moved.");
            }
            Err(e) => {
                self.log.error("the move from the light version failed; nothing was moved", Some(&e));
                self.remove_full_after_failed_move(m, token.as_deref());
                return say(false, 0, 0, Some("failed"), "The data of the light version could not be read, so nothing was moved.");
            }
        };
        // The person's rules, limits and settings came with the data: the engines of this person read them again, as after a restore.
        let person = self
            .store
            .user_for_system(crate::os::os_code(), &who, m.utc_ms)
            .map_err(|e| self.store_fault("could not find the person after the move", &e))?;
        let user_id = UserId::new(&person.uuid_text()).map_err(|e| {
            self.log.error(&format!("the person of the moved data has a bad id: {e}"), None);
            DoorError::internal()
        })?;
        self.user.store_id = person.id;
        self.user.id = user_id;
        self.reload_engines(person.id, m)?;
        let by = if by == CallerKind::Unknown { CallerKind::OsUser } else { by };
        let rules = self.rules_at(m);
        self.emit(Topic::RulesChanged, &RulesChanged { rules, changed_by: by });
        let settings = super::rulesdb::load_settings(&self.store, person.id, &*self.zone).map_err(|e| self.store_fault("could not read the settings after the move", &e))?;
        self.set_web_enabled(settings.website_tracking, m);
        self.sync_os_focus_watch(m);
        self.emit(Topic::SettingsChanged, &SettingsChanged { settings, changed_by: by });
        self.usage_sent = None;
        self.maybe_usage_changed(m, true);
        // The move passed: the token has done its work and is spent.
        if let Some(t) = token.as_deref() {
            if let Err(why) = crate::light_move::spend_move_token(t) {
                self.log.warning(&format!("the move token could not be spent: {why}"));
            }
        }
        if let Some(note) = &rep.note {
            self.log.warning(&format!("the move from the light version is done; {note}"));
        }
        self.log.info(&format!("the move from the light version is done: {} rows, {} days compared, every total the same", rep.rows, rep.days_compared));
        say(true, rep.rows as u64, rep.days_compared as u64, None, "The data of the light version is in the file of this PC; every day total is the same.")
    }

    /// The move did not pass: the light version stays the one that counts, so this full install must not run beside it (two counters,
    /// split data). The service runs as SYSTEM and removes its own install; the light folder and the machine data folder stay.
    /// Any person can call `import.light`, so the removal needs the one-time token that the elevated install of this move made (kept
    /// admin-only by the service's registry key); without it a failed move only reports. And it is allowed only while it can lose
    /// nothing: the service started a short time ago, no family mode is on for anyone, and no move passed before.
    fn remove_full_after_failed_move(&mut self, m: Moment, token: Option<&str>) {
        const FRESH_MS: i64 = 20 * 60_000;
        let Some(presented) = token else {
            self.log.warning("the move did not pass; the call has no move token, so the full install is not removed");
            return;
        };
        match crate::light_move::spend_move_token(presented) {
            Ok(true) => {}
            Ok(false) => {
                self.log.warning("the move did not pass; the move token is not the one of the install, so the full install is not removed");
                return;
            }
            Err(why) => {
                self.log.warning(&format!("the move did not pass; the move token could not be checked ({why}), so the full install is not removed"));
                return;
            }
        }
        let ask = |q: &str| self.store.conn().query_row(q, [], |r| r.get::<_, i64>(0));
        let family = ask("SELECT EXISTS(SELECT 1 FROM setting WHERE key = 'device.family.on' AND value != 0)");
        let moved = ask("SELECT EXISTS(SELECT 1 FROM import_log WHERE src_kind = 2 AND result = 1)");
        let (family, moved) = match (family, moved) {
            (Ok(f), Ok(mv)) => (f != 0, mv != 0),
            (a, b) => {
                let why = a.err().or(b.err()).map(|e| e.to_string()).unwrap_or_default();
                self.log.warning(&format!("the full install is not removed after the failed move: the data file could not be asked ({why})"));
                return;
            }
        };
        if m.utc_ms - self.started_at.utc_ms > FRESH_MS || family || moved {
            self.log.warning("the full install stays after the failed move: this service is not fresh, or family mode is on, or a move passed before");
            return;
        }
        match crate::light_move::remove_full_install() {
            Ok(how) => self.log.info(&format!("the move did not pass: the full install is being removed ({how})")),
            Err(why) => self.log.error(&format!("the full install could not be removed after the failed move: {why}"), None),
        }
    }
}
