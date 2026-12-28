//! The helpers in the desktop sessions (Windows, system mode, door E.6): the service runs in session 0 as SYSTEM and starts one
//! helper in the session of each signed-in user, with a start token in the environment of the helper.
//!
//! The service looks at the sessions every `SESSION_SCAN_MS`. A session that is active and has no helper of this service gets
//! one. The token goes into the state of the user of that session, so the helper can prove itself only for that user (door C).
//! A helper that ends too fast is started again after 5 s at most, and never given up on: the user of the session can end their
//! own helper, and that must not switch Pulse off for them (door item 1).

use super::*;
use crate::os::{SessionProcess, UserToken};

/// How often the service looks at the desktop sessions.
pub(crate) const SESSION_SCAN_MS: u64 = 3_000;

/// A helper that this service started in a session.
pub(crate) struct SessionHelper {
    proc: SessionProcess,
    started_mono: u64,
    quick_ends: u32,
    /// The service does not start another one before this moment.
    retry_at: u64,
    /// The helper ended: wait for `retry_at`. False while it runs.
    ended: bool,
}

impl Brain {
    /// The next time that the service looks at the sessions.
    pub(crate) fn session_wake(&self) -> Option<u64> {
        (self.run_mode == RunMode::System && self.helper_program.is_some()).then_some(self.session_scan_due)
    }

    /// Look at the desktop sessions and start a helper where one is missing. Runs between two messages of the door.
    pub(crate) fn scan_sessions(&mut self, now: u64) -> bool {
        if self.run_mode != RunMode::System || self.state != ServiceState::Running || self.session_scan_due > now {
            return false;
        }
        self.session_scan_due = now + SESSION_SCAN_MS;
        let Some(program) = self.helper_program.clone() else { return false };
        let active = match crate::os::active_sessions() {
            Ok(a) => a,
            Err(e) => {
                self.log.error("could not list the desktop sessions", Some(&e));
                return false;
            }
        };
        // A session that is gone: forget its helper.
        self.session_helpers.retain(|id, _| active.contains(id));
        self.failed_sessions.retain(|id, _| active.contains(id));
        let mut did = false;
        for id in active {
            let due = match self.session_helpers.get_mut(&id) {
                None => true,
                Some(h) if h.ended => h.retry_at <= now,
                Some(h) => {
                    if h.proc.is_running() {
                        false
                    } else {
                        h.ended = true;
                        let quick = now.saturating_sub(h.started_mono) < HELPER_STABLE_MS;
                        h.quick_ends = if quick { h.quick_ends + 1 } else { 0 };
                        h.retry_at = now
                            + match h.quick_ends {
                                0 | 1 => 0,
                                _ => 5_000,
                            };
                        self.log.warning("the helper of a desktop session ended");
                        false
                    }
                }
            };
            if !due {
                continue;
            }
            let quick_ends = self.session_helpers.get(&id).map_or(0, |h| h.quick_ends);
            // A start that failed before waits 5 s. There is no last try.
            if let Some((_, retry)) = self.failed_sessions.get(&id).copied() {
                if retry > now {
                    continue;
                }
            }
            did = true;
            if let Err(e) = self.start_session_helper(id, &program, now, quick_ends) {
                self.log.error("could not start the helper of a desktop session", Some(&e));
                let fails = self.failed_sessions.get(&id).map_or(0, |f| f.0) + 1;
                self.failed_sessions.insert(id, (fails, now + 5_000));
            }
        }
        did
    }

    fn start_session_helper(&mut self, session: u32, program: &std::path::Path, now: u64, quick_ends: u32) -> std::io::Result<()> {
        let (who, token): (Identity, UserToken) = crate::os::session_user(session)?;
        // The state of this user must exist before the helper comes: the token is kept in it.
        self.add_user(&who).map_err(std::io::Error::other)?;
        let back = self.sys_id.clone();
        self.switch_to(&who.sys_id);
        let token_text = self.issue_token(&session.to_string());
        self.switch_to(&back);
        let proc = crate::os::start_in_session(&token, program, &[("PULSE_START_TOKEN", token_text.as_str()), ("PULSE_RUN_MODE", "system")])?;
        // The token works for this process only (door item 4): a program that read it out of the environment
        // cannot be the helper.
        self.switch_to(&who.sys_id);
        self.bind_token_pid(&token_text, Some(proc.pid()));
        self.switch_to(&back);
        self.failed_sessions.remove(&session);
        self.session_helpers.insert(
            session,
            SessionHelper { proc, started_mono: now, quick_ends, retry_at: 0, ended: false },
        );
        self.log.info("started the helper in a desktop session");
        Ok(())
    }
}
