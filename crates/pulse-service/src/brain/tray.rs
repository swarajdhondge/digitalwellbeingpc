//! The tray of the helper (door E.6): `do.tray_state` out, `sys.tray_action` in.

use super::*;
use crate::errors::{CallResult, DoorError};
use pulse_core::reports::format::format_compact;
use pulse_types::helper::*;
use serde_json::json;

/// What the tray shows now. The service sends `do.tray_state` again only when this changes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TrayShown {
    status: TrayStatus,
    tooltip: String,
    language: String,
    focus_running: bool,
    break_pending: bool,
    confirms: Vec<TrayConfirm>,
}

impl Brain {
    /// `do.tray_state`: the status, the tooltip and the menu state of the tray icon, when they change.
    pub(crate) fn update_tray(&mut self, m: Moment) {
        let Some(session) = self.active_session.clone() else { return };
        if !self.is_yes(&session, CapabilityItem::Tray) {
            return;
        }
        let ms = match self.live_screen_ms(m) {
            Ok(ms) => ms,
            Err(e) => {
                self.log.error("could not read today's usage for the tray", Some(&e));
                return;
            }
        };
        let status = if self.helpers.get(&session).is_some_and(|l| l.missing) {
            TrayStatus::Attention
        } else if matches!(self.user.session_state, SessionState::Locked | SessionState::Asleep) {
            TrayStatus::Paused
        } else {
            TrayStatus::Recording
        };
        let (focus_running, break_pending) = self.read_engines(m, |e, c| (e.focus.current(c).is_some(), e.breaks.is_pending()));
        let setting = match self.store.setting_text(self.user.store_id, "ui.language") {
            Ok(t) => t.unwrap_or_default(),
            Err(e) => {
                self.log.error("could not read the language for the tray", Some(&e));
                String::new()
            }
        };
        let lang = crate::texts::language_for(&setting, &self.session_language);
        // The tooltip of the approved design: the name, today's time, and a third line only while something runs.
        let mut tooltip = format!("Pulse\n{} {}", pulse_texts::get_in(lang, "Common_Today"), format_compact(ms));
        if focus_running {
            tooltip.push('\n');
            tooltip.push_str(&pulse_texts::get_in(lang, "Focus_FocusSessionActive"));
        } else if break_pending {
            tooltip.push('\n');
            tooltip.push_str(&pulse_texts::get_in(lang, "Shell_TimeBreak"));
        }
        let shown = TrayShown {
            status,
            tooltip,
            language: lang.tag().to_string(),
            focus_running,
            break_pending,
            confirms: self.confirms.iter().map(|c| TrayConfirm { confirm_id: c.confirm_id.clone(), summary: c.summary.clone() }).collect(),
        };
        if self.tray_last.as_ref() == Some(&shown) {
            return;
        }
        self.tray_last = Some(shown.clone());
        self.send_command(&session, "do.tray_state", true, None, Some(CapabilityItem::Tray), |n| {
            Self::command_params(DoTrayState {
                command_id: n,
                status: shown.status,
                tooltip: shown.tooltip,
                language: shown.language,
                focus_running: shown.focus_running,
                break_pending: shown.break_pending,
                confirms: shown.confirms,
            })
        });
    }

    /// `sys.tray_action`: one click on the tray menu. The service runs the change call that the word maps to, as the user
    /// of the session, with the client kind `tray` and the input `click`. The answer is `{}`, or the error of that call.
    /// The helper never calls a change call itself: its connection stays a `helper` connection.
    pub(crate) fn call_sys_tray_action(&mut self, conn: ConnId, p: SysTrayActionParams) -> CallResult {
        let session = self.session_of(conn);
        if !self.allowed(&session, CapabilityItem::Tray) {
            return Err(DoorError::not_allowed("tray_not_allowed"));
        }
        if p.action == TrayAction::Unknown {
            return Err(DoorError::bad_params("unknown_word"));
        }
        if p.action == TrayAction::Exit {
            // The exit of the tray stops the service (door E.6): in system mode that is for an admin only, like `service.stop`.
            if self.run_mode == RunMode::System && !self.call_admin {
                return Err(DoorError::not_allowed("admin_needed"));
            }
            self.stop_after_reply = true;
            return Ok(json!({}));
        }
        if self.importer.running() {
            return Err(DoorError::new(pulse_types::error::ErrorCode::DataNotReady));
        }
        let result = match p.action {
            TrayAction::FocusStart => self.run_change(CallerKind::OsUser, "focus.start", json!({})),
            TrayAction::FocusStop => self.run_change(CallerKind::OsUser, "focus.stop", json!({})),
            TrayAction::BreakSnooze => self.run_change(CallerKind::OsUser, "break.snooze", json!({})),
            TrayAction::BreakDismiss => self.run_change(CallerKind::OsUser, "break.dismiss", json!({})),
            TrayAction::ConfirmYes | TrayAction::ConfirmNo => {
                // The tray menu has no PIN: in family mode the child may not answer what an AI asked for (`confirm.answer` has the
                // family lock, door C). The parent answers in the main screen, in a PIN session.
                if self.user.family.on {
                    return Err(DoorError::new(pulse_types::error::ErrorCode::PinRequired));
                }
                let Some(confirm_id) = p.confirm_id else { return Err(DoorError::bad_params("confirm_id_required")) };
                let answer = if p.action == TrayAction::ConfirmYes { "yes" } else { "no" };
                self.confirm_answer_as(Some(ClientKind::Tray), json!({ "confirm_id": confirm_id, "answer": answer, "input": "click" }))
            }
            TrayAction::CheckUpdates => self.run_change(CallerKind::OsUser, "update.check", json!({})),
            TrayAction::Exit | TrayAction::Unknown => unreachable!("handled above"),
        };
        let m = self.now();
        self.update_tray(m);
        result.map(|_| json!({}))
    }
}
