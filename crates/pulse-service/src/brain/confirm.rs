//! The confirm flow for changes that an AI asked for (door E.4). An `mcp` client never changes anything directly: the
//! service keeps the checked call, builds the summary itself, and a person answers in a face.

use super::calls::{parse, to_value};
use super::change::{parse_change, summary_of};
use super::*;
use crate::errors::{CallResult, DoorError};
use pulse_types::confirm::*;
use pulse_types::error::ErrorCode;
use pulse_types::registry::CallSpec;
use pulse_types::CONFIRM_EXPIRY_SECONDS;

/// At most this many requests wait for one user (door E.4).
const MAX_WAITING: usize = 10;

impl Brain {
    /// An `mcp` client called a change call: check the parameters, keep the call, answer `needs_confirm`.
    pub(crate) fn need_confirm(&mut self, conn: ConnId, spec: &CallSpec, client: ClientKind, params: Value) -> CallResult {
        let m = self.now();
        // `insights.act` asks for the one change call of an insight: that call is what a person confirms and what runs.
        let (call, params) = if spec.name == "insights.act" {
            let (_, call, call_params) = self.resolve_insight_action(params, m)?;
            (call, call_params)
        } else {
            (spec.name.to_string(), params)
        };
        let change = parse_change(&call, params.clone())?;
        if self.confirms.len() >= MAX_WAITING {
            return Err(DoorError::busy(30_000));
        }
        let expires_at = Stamp { utc_ms: m.utc_ms + i64::from(CONFIRM_EXPIRY_SECONDS) * 1000, offset_min: m.offset_min };
        let entry = ConfirmEntry {
            confirm_id: crate::ids::confirm_id(),
            call,
            params,
            summary: summary_of(&change, &|k| match self.store.app_by_key(k) {
                Ok(Some(a)) => Some(a.name),
                _ => None,
            }),
            requested_by: client,
            requested_at: super::stamp(m),
            expires_at: expires_at.clone(),
            expires_mono: m.mono_ms + u64::from(CONFIRM_EXPIRY_SECONDS) * 1000,
        };
        let err = DoorError::needs_confirm(entry.confirm_id.clone(), entry.summary.clone(), expires_at);
        let request = request_of(&entry);
        self.confirms.push(entry);
        self.emit(Topic::ConfirmRequested, &ConfirmRequested { request });
        self.update_tray(m);
        let _ = conn;
        Err(err)
    }

    pub(crate) fn confirm_pending(&self) -> CallResult {
        to_value(&ConfirmPendingResult { requests: self.confirms.iter().map(request_of).collect() })
    }

    pub(crate) fn confirm_answer(&mut self, conn: ConnId, params: Value) -> CallResult {
        let client = self.conns.get(&conn).and_then(|c| c.client);
        self.confirm_answer_as(client, params)
    }

    /// The answer of a person, from a connection of this client kind. The tray menu answers as `tray` (`sys.tray_action`).
    pub(crate) fn confirm_answer_as(&mut self, client: Option<ClientKind>, params: Value) -> CallResult {
        let p: ConfirmAnswerParams = parse(params)?;
        if p.answer == Answer::Unknown || p.input == InputMethod::Unknown {
            return Err(DoorError::bad_params("unknown_word"));
        }
        // `tray` and `screen` answer with a click, `cli` with typed text (door E.4, step 5).
        let input_ok = match client {
            Some(ClientKind::Tray | ClientKind::Screen) => p.input == InputMethod::Click,
            Some(ClientKind::Cli) => p.input == InputMethod::Typed,
            _ => false,
        };
        if !input_ok {
            return Err(DoorError::not_allowed("input_not_allowed"));
        }
        let Some(pos) = self.confirms.iter().position(|c| c.confirm_id == p.confirm_id) else {
            return Err(DoorError::new(ErrorCode::UnknownConfirm));
        };
        // A confirm id works once (door E.4 step 9): it leaves the list before the call runs.
        let entry = self.confirms.remove(pos);
        let m = self.now();
        self.update_tray(m);
        if p.answer == Answer::No {
            self.emit(Topic::ConfirmClosed, &ConfirmClosed { confirm_id: entry.confirm_id.clone(), outcome: ConfirmOutcome::Declined });
            return to_value(&ConfirmAnswerResult { confirm_id: entry.confirm_id, outcome: ConfirmOutcome::Declined, result: None });
        }
        // The saved call runs as the user of the request. The person answered; the AI did not.
        let result = parse_change(&entry.call, entry.params.clone()).and_then(|c| self.execute(CallerKind::OsUser, c));
        self.emit(Topic::ConfirmClosed, &ConfirmClosed { confirm_id: entry.confirm_id.clone(), outcome: ConfirmOutcome::Approved });
        let value = result?;
        // A change that ends on a thread of its own is answered then, with the answer of this call around it.
        if let Some(d) = self.deferred.as_mut() {
            d.confirm = Some(entry.confirm_id.clone());
            return Ok(Value::Null);
        }
        to_value(&ConfirmAnswerResult { confirm_id: entry.confirm_id, outcome: ConfirmOutcome::Approved, result: Some(value) })
    }

    /// A request that nobody answers expires after 300 s (door E.4 step 8).
    pub(crate) fn expire_confirms(&mut self, now: u64) -> bool {
        let before = self.confirms.len();
        let (expired, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.confirms).into_iter().partition(|c| c.expires_mono <= now);
        self.confirms = kept;
        if !expired.is_empty() {
            let m = self.now();
            self.update_tray(m);
        }
        for c in &expired {
            self.emit(Topic::ConfirmClosed, &ConfirmClosed { confirm_id: c.confirm_id.clone(), outcome: ConfirmOutcome::Expired });
        }
        before != self.confirms.len()
    }
}

fn request_of(e: &ConfirmEntry) -> ConfirmRequest {
    ConfirmRequest {
        confirm_id: e.confirm_id.clone(),
        call: e.call.clone(),
        summary: e.summary.clone(),
        requested_by: e.requested_by,
        requested_at: e.requested_at.clone(),
        expires_at: e.expires_at.clone(),
    }
}
