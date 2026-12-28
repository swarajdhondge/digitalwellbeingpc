//! The P2 rule (spec/door.md E.5 `helper.missing`): when a session is active and no helper has been heard
//! for 60 s, that time counts as use of every app that has a Block limit, so the limits keep running out. Without this rule a
//! child could end the helper and every limit would stop. The service writes the time as closed `app_use` rows with the flag
//! `TRACKING_OFF`, so the history shows "tracking was off" for the span (`usage.timeline`, `tracking_off`).
//!
//! A session that never gets a helper is silent since the session began (`p2_born`).
//!
//! The 60 s start from the moment the service noted the helper as missing (its connection ended, or the third safety check got no
//! answer). The first 60 s are not counted: a helper that restarts counts nothing. The rows are written every 30 s at most.

use super::*;
use pulse_store::{flags, NewDetail, NewRow};

/// A helper that is gone this long makes the P2 rule start.
pub(crate) const P2_GRACE_MS: u64 = 60_000;
/// The span that one write covers at most.
pub(crate) const P2_CHUNK_MS: u64 = 30_000;

impl Brain {
    /// The moment at which the helper of the active session was noted as missing, or None when a helper is heard (or none was ever seen).
    fn p2_silent_since(&self) -> Option<u64> {
        if self.state != ServiceState::Running || matches!(self.user.session_state, SessionState::Locked | SessionState::Asleep) {
            return None;
        }
        if self.helpers.values().any(|l| !l.missing) {
            return None;
        }
        let gone = self.missing.values().map(|(_, mono)| *mono);
        let hung = self.helpers.values().filter_map(|l| l.missing_since.as_ref().map(|(_, mono)| *mono));
        // No helper was ever heard in this session: the silence began with the session.
        let never = (self.helpers.is_empty() && self.missing.is_empty()).then_some(self.p2_born);
        gone.chain(hung).chain(never).min()
    }

    /// The next moment at which the rule has something to write.
    pub(crate) fn p2_wake(&self) -> Option<u64> {
        let since = self.p2_silent_since()?;
        Some(match self.p2_from {
            Some(from) => from + P2_CHUNK_MS,
            None => since + P2_GRACE_MS,
        })
    }

    /// Write the time since the last write as use of the apps with a Block limit. True when something changed.
    pub(crate) fn p2_step(&mut self, now: u64) -> bool {
        let Some(since) = self.p2_silent_since() else {
            self.p2_from = None;
            return false;
        };
        let start = since + P2_GRACE_MS;
        if now < start {
            return false;
        }
        let from = *self.p2_from.get_or_insert(start);
        if now.saturating_sub(from) < P2_CHUNK_MS {
            return false;
        }
        self.p2_from = Some(now);
        let apps = self.user.engines.limits.block_limit_apps();
        if apps.is_empty() {
            return false;
        }
        let m = self.now();
        let span = now - from;
        let (start_ms, end_ms) = (m.utc_ms - span as i64, m.utc_ms);
        let uid = self.user.store_id;
        let written = self.store.transaction(|t| {
            for (key, name) in &apps {
                let app_id = t.app_id(key.as_str(), name, "")?;
                t.save_closed_row(&NewRow { user: uid, start_ms, off_min: m.offset_min, detail: NewDetail::App { app_id } }, end_ms, flags::TRACKING_OFF, None, None)?;
            }
            Ok(())
        });
        if let Err(e) = written {
            self.log.error("could not write the time with no helper", Some(&e));
            return false;
        }
        self.log.warning("no helper for more than 60 s: the time counts as use of the apps with a Block limit");
        // The rules and the numbers of the door see the new time now.
        self.user.wake_engines = Some(now);
        self.usage_due.get_or_insert(now);
        true
    }
}
