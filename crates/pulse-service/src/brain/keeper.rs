//! Limits that hold (full version only).
//!
//! The engines say which apps are held ([`pulse_core::rules::engine::EngineOut::hold`]). [`Keeper`] says what to do with them
//! (a warning of 30 s, a close, a close again within 5 s). This file does it: it reads the process list of the system, asks
//! the helper to close the app where the helper can, and ends the process itself otherwise. The service runs as SYSTEM or root,
//! so a user cannot stop it, and the check does not depend on the helper (a killed helper changes nothing).
//!
//! Nothing here reads the wall clock: the deadlines are monotonic, so a change of the clock or of the time zone moves none.
//! The program file is matched to the app key with the 2.x rule (the file name without folder and extension, lower case),
//! and also by identity, so that a renamed program is still the app: Windows by the original file
//! name of the version resource and the signer, macOS by the signing id, Linux by the inode of the program file
//! ([`pulse_core::rules::keeper::Recognizer`]). A copy of a program on Linux has another inode and is not found.

use super::Brain;
use crate::os::{self, Identity};
use pulse_core::counting::Moment;
use pulse_core::rules::keeper::{Act, BedAct, Held};
use pulse_core::rules::AlertDraft;
use pulse_types::model::{AlertKind, AppKey, ClickTarget};
use std::collections::BTreeMap;

impl Brain {
    /// Apply the list of held apps that the engines gave. Answers the next monotonic moment to look again, or None.
    pub(crate) fn keeper_run(&mut self, held: &[Held], m: Moment) -> Option<u64> {
        let who = Identity { sys_kind: self.own_sys.0, sys_id: self.own_sys.1.clone(), admin: false, account_admin: false, pid: None, audit_token: None, impersonation: None };
        // The processes are listed only when an app is held: a person with no held app costs nothing.
        let procs: Vec<(String, Vec<String>, u32)> = if held.is_empty() {
            Vec::new()
        } else {
            os::processes()
                .into_iter()
                .filter(|p| os::same_user(&who, &p.owner))
                .map(|p| (pulse_core::identity::normalize_key(Some(&p.exe)), p.ids, p.pid))
                .collect()
        };
        self.user.recognizer.retain(held);
        self.user.recognizer.learn(held, &procs.iter().map(|(n, i, _)| (n.clone(), i.clone())).collect::<Vec<_>>());
        let recognizer = &self.user.recognizer;
        let runs = |app: &AppKey| procs.iter().any(|(n, i, _)| recognizer.is_app(app, n, i));
        let (acts, next) = self.user.keeper.step(held, &runs, m.mono_ms);
        for act in acts {
            match act {
                Act::Warn { app, name, seconds } => {
                    self.log.info(&format!("limit reached: {} will be closed in {seconds} s", app.as_str()));
                    self.keeper_alert("Notify_AppCloseWarn", &name, Some(seconds), m);
                }
                Act::Close { app, name, force, announce, .. } => {
                    let pids: Vec<u32> = procs.iter().filter(|(n, i, _)| self.user.recognizer.is_app(&app, n, i)).map(|(_, _, p)| *p).collect();
                    self.close_held_app(&app, force, &pids);
                    if announce {
                        self.keeper_alert("Notify_AppClosed", &name, None, m);
                    }
                }
            }
        }
        next
    }

    /// Bedtime acts at its start: the full version warns, then locks the screen; the light version greys it where the
    /// system allows. A screen action the helper cannot do is logged, never retried. Answers the next moment to look again.
    pub(crate) fn bedtime_run(&mut self, active: bool, lock: bool, m: Moment) -> Option<u64> {
        use pulse_types::helper::ScreenAction;
        let full = self.run_mode == crate::RunMode::System;
        let (acts, next) = self.user.bedtime.step(active, full, lock, m.mono_ms);
        for act in acts {
            let action = match act {
                BedAct::Warn { seconds } => {
                    self.log.info(&format!("bedtime started: the screen locks in {seconds} s"));
                    self.keeper_alert("Notify_BedtimeLockWarn", "", Some(seconds), m);
                    continue;
                }
                BedAct::Lock => ScreenAction::Lock,
                BedAct::GreyOn => ScreenAction::GreyOn,
                BedAct::GreyOff => ScreenAction::GreyOff,
            };
            if let Err(e) = self.owner_command(crate::msg::OwnerCommand::ScreenAction(action)) {
                self.log.error("bedtime: the screen action did not run", Some(&e));
            }
        }
        next
    }

    /// Close one app. The helper closes it where its capability says it can; the service ends the process itself when there
    /// is no such helper, and always on a forced close (the helper may be gone, or the app may ignore a polite close).
    fn close_held_app(&mut self, app: &AppKey, force: bool, pids: &[u32]) {
        let by_helper = self.owner_command(crate::msg::OwnerCommand::CloseApp { app: app.clone(), force }).is_ok();
        if by_helper && !force {
            return;
        }
        for pid in pids {
            match os::end_process(*pid, force) {
                Ok(()) => self.log.info(&format!("closed {} (process {pid}, {})", app.as_str(), if force { "forced" } else { "polite" })),
                Err(e) => self.log.error(&format!("could not close {} (process {pid})", app.as_str()), Some(&e)),
            }
        }
    }

    /// Tell the person who closes the app and why (an alert of the kind `limit`).
    fn keeper_alert(&mut self, body_key: &'static str, name: &str, seconds: Option<u64>, m: Moment) {
        let mut args = BTreeMap::new();
        args.insert("app".to_string(), name.to_string());
        if let Some(s) = seconds {
            args.insert("seconds".to_string(), s.to_string());
        }
        let draft = AlertDraft {
            kind: AlertKind::Limit,
            title_key: if body_key == "Notify_BedtimeLockWarn" { "WindDown_NotifyTitle" } else { "Notify_AppLimitTitle" },
            body_key,
            args,
            click: ClickTarget::Limits,
            toast: true,
            sound: true,
            buttons: Vec::new(),
        };
        let out = self.with_engines(m, |e, c| e.raise_alert(c, draft));
        self.apply_engine_out(out, m);
    }
}
