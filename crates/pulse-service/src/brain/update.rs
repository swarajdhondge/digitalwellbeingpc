//! The updater in the brain: the three calls, the schedule, the event, the notice "update ready", the install at
//! the start of the service in the mode "Automatic" and the hand-over to the updater program.
//!
//! The real work (a feed folder, a copy, the SHA-256) is in `crate::updater` and `pulse-update`, on a thread of its own.
//! This file decides when, and tells the faces by the event `update.changed`, so that no face polls.

use super::calls::to_value;
use super::*;
use crate::errors::{CallResult, DoorError};
use crate::updater::UpdateView;
use pulse_core::rules::alerts::{AlertEvent, HelperAlert};
use pulse_core::rules::engine::HelperCmd;
use pulse_core::rules::{AlertDraft, AlertOp, ButtonDraft};
use pulse_store::SettingValue;
use pulse_types::helper::DoClearAlert;
use pulse_types::update::{UpdateState, UpdateStatusResult};
use pulse_update::schedule;

/// The setting that holds the version for which an automatic install was started (2.x `AutoInstallVersion`).
const AUTO_INSTALL_KEY: &str = "device.update.auto_install";
/// The setting that holds the last version for which the notice "update ready" was shown (2.x `LastNotifiedUpdateVersion`).
const LAST_NOTIFIED_KEY: &str = "device.update.last_notified";

impl Brain {
    fn update_stamp(&self, ms: i64) -> Stamp {
        Stamp { utc_ms: ms, offset_min: self.zone.offset_min(ms) }
    }

    fn status_of(&self, v: &UpdateView) -> UpdateStatusResult {
        UpdateStatusResult {
            state: v.state,
            current_version: v.current_version.clone(),
            available_version: v.available_version.clone(),
            last_checked: v.last_checked_ms.map(|ms| self.update_stamp(ms)),
            reason: v.reason.clone(),
            message: v.message.clone(),
        }
    }

    /// `update.status`.
    pub(crate) fn update_status(&self) -> CallResult {
        to_value(&self.status_of(&self.updater.view()))
    }

    /// System mode: the service serves every user of the PC, so only an admin may check or install, like `service.stop`.
    fn need_admin_in_system_mode(&self) -> Result<(), DoorError> {
        if self.run_mode == RunMode::System && !self.call_admin {
            return Err(DoorError::not_allowed("admin_needed"));
        }
        Ok(())
    }

    /// `update.check`: the check runs on a thread; the answer is the state now (door E.3).
    pub(crate) fn update_check(&mut self) -> CallResult {
        self.need_admin_in_system_mode()?;
        let download = self.update_mode != UpdateMode::Manual;
        self.updater.start_check(download)?;
        self.update_schedule.checked(self.clock.mono_ms());
        self.pump_update_state();
        self.update_status()
    }

    /// `update.install`: download when needed, then hand over and stop (the stop comes after the answer).
    pub(crate) fn update_install(&mut self) -> CallResult {
        self.need_admin_in_system_mode()?;
        self.updater.request_install()?;
        if self.updater.install_ready() {
            self.hand_over_update(false)?;
        }
        self.pump_update_state();
        self.update_status()
    }

    /// Hand over to the updater program. `now`: stop at once (the install was asked earlier, by a call that was answered long
    /// ago); else the stop follows the answer of the call that is handled now.
    fn hand_over_update(&mut self, now: bool) -> Result<(), DoorError> {
        let version = self.updater.view().available_version.unwrap_or_default();
        if let Err(why) = self.updater.hand_over(std::process::id(), &[crate::startup::STARTUP_ARG]) {
            self.log.error(&format!("could not hand over to the updater: {why}"), None);
            return Err(DoorError::internal());
        }
        self.log.info(&format!("handing over to the updater for version {version}"));
        if now {
            self.shutdown(StopReason::Update);
            self.stopping = true;
        } else {
            self.stop_reason = StopReason::Update;
            self.stop_after_reply = true;
        }
        Ok(())
    }

    /// Tell the faces when the view changed, raise the notice "update ready" once for each version, and hand over when an
    /// install that waited for the download is ready. Returns whether something happened.
    pub(crate) fn pump_update(&mut self) -> bool {
        let did = self.pump_update_state();
        if self.state != ServiceState::Stopping && self.updater.install_ready() {
            if let Err(e) = self.hand_over_update(true) {
                self.log.error(&format!("the install that was asked for failed: {e}"), None);
            }
            return true;
        }
        did
    }

    fn pump_update_state(&mut self) -> bool {
        let view = self.updater.view();
        if self.update_prev.as_ref() == Some(&view) {
            return false;
        }
        let first = self.update_prev.is_none();
        self.update_prev = Some(view.clone());
        if !first {
            let status = self.status_of(&view);
            self.emit(Topic::UpdateChanged, &status);
        }
        if view.state == UpdateState::Ready && self.update_mode == UpdateMode::DownloadAndAsk {
            if let Some(v) = view.available_version.clone() {
                self.notice_update_ready(&v);
            }
        }
        // In the mode "Automatic" the package is installed at the next start of the service.
        true
    }

    /// The notice "Pulse {version} is ready" (kind `update`): once for each version (2.x `LastNotifiedUpdateVersion`).
    fn notice_update_ready(&mut self, version: &str) {
        let uid = self.user.store_id;
        let last = self.store.setting_text(uid, LAST_NOTIFIED_KEY).ok().flatten().unwrap_or_default();
        if last == version {
            return;
        }
        if let Err(e) = self.store.set_setting(uid, LAST_NOTIFIED_KEY, Some(SettingValue::Text(version.to_string())), self.clock.utc_ms()) {
            self.log.error("could not save the last notified update version", Some(&e));
            return;
        }
        let m = self.now();
        self.raise_update_alert("Notify_UpdateReadyTitle", "Notify_UpdateReadyBody", version, m);
    }

    fn raise_update_alert(&mut self, title_key: &'static str, body_key: &'static str, version: &str, m: Moment) {
        let draft = AlertDraft {
            kind: AlertKind::Update,
            title_key,
            body_key,
            args: [("version".to_string(), version.to_string())].into(),
            click: ClickTarget::Settings,
            toast: true,
            sound: false,
            // "Restart now" on the notice that a download waits for a yes: the door call `update.install`.
            buttons: if body_key == "Notify_UpdateReadyBody" {
                vec![ButtonDraft { id: "restart_now", text_key: "Settings_RestartNow", target: None }]
            } else {
                Vec::new()
            },
        };
        self.raise_draft(draft, m);
    }

    /// Raise one alert of the service itself (not of an engine): to the book, to the faces, and to the helper as a toast.
    pub(crate) fn raise_draft(&mut self, draft: AlertDraft, m: Moment) {
        let book = self.user.engines.book.apply(vec![AlertOp::Raise(draft)], m, &mut self.ids);
        for e in book.events {
            match e {
                AlertEvent::Raised(a) => self.emit(Topic::AlertRaised, &AlertRaised { alert: a }),
                AlertEvent::Cleared { id, reason, at } => self.emit(Topic::AlertCleared, &AlertCleared { id, reason, at }),
            }
        }
        let cmds: Vec<HelperCmd> = book
            .helper
            .into_iter()
            .map(|h| match h {
                HelperAlert::Show { alert, sound } => HelperCmd::ShowAlert { command_id: 0, alert, sound },
                HelperAlert::Clear { id } => HelperCmd::ClearAlert(DoClearAlert { command_id: 0, alert_id: id }),
            })
            .collect();
        self.send_engine_commands(&cmds);
    }

    /// The moment the service wakes for the next background check (none in the mode "only when I check", and none when the
    /// build cannot update).
    pub(crate) fn update_wake(&self) -> Option<u64> {
        if self.updater.view().state == UpdateState::Unavailable {
            return None;
        }
        self.update_schedule.wake(self.update_mode)
    }

    /// A background check is due: start it. The next one is 24 h after.
    pub(crate) fn step_update(&mut self, now: u64) -> bool {
        let mut did = self.pump_update();
        if self.updater.view().state != UpdateState::Unavailable && self.update_schedule.due(self.update_mode, now) {
            self.update_schedule.checked(now);
            let download = self.update_mode != UpdateMode::Manual;
            if let Err(e) = self.updater.start_check(download) {
                self.log.warning(&format!("the background update check did not start: {e}"));
            }
            self.pump_update_state();
            did = true;
        }
        did
    }

    /// At the start of the service: the notice "installed" when an automatic install just ended, and the install of a package
    /// that waits, in the mode "Automatic" (2.x rows 228: only that mode installs at the start).
    pub(crate) fn update_at_start(&mut self) {
        let uid = self.user.store_id;
        let now_ms = self.clock.utc_ms();
        let current = self.updater.view().current_version;
        let auto = self.store.setting_text(uid, AUTO_INSTALL_KEY).ok().flatten().unwrap_or_default();
        if !auto.is_empty() && auto == current {
            let m = self.now();
            self.raise_update_alert("Notify_UpdateInstalledTitle", "Notify_UpdateInstalledBody", &current, m);
            if let Err(e) = self.store.set_setting(uid, AUTO_INSTALL_KEY, Some(SettingValue::Text(String::new())), now_ms) {
                self.log.error("could not clear the automatic install mark", Some(&e));
            }
            return;
        }
        let Some(pending) = self.updater.pending_version() else { return };
        if !schedule::installs_at_start(self.update_mode) {
            return;
        }
        if auto == pending {
            // The install of this version was started before and it did not end in this version: do not loop. The person can
            // install it with `update.install`.
            self.log.warning("an automatic install of the waiting update did not finish before; it waits for the person");
            return;
        }
        if let Err(e) = self.store.set_setting(uid, AUTO_INSTALL_KEY, Some(SettingValue::Text(pending.clone())), now_ms) {
            self.log.error("could not save the automatic install mark", Some(&e));
            return;
        }
        self.pump_update_state();
        if let Err(e) = self.hand_over_update(true) {
            self.log.error(&format!("the automatic install failed to start: {e}"), None);
        }
    }
}
