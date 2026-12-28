//! The helper side of the door (door E.6): `helper.hello`, the `sys.*` calls, the commands `do.*` back, the polls
//! (the safety check every 5 s and the sound poll every 10 s), the capability list, and `helper.missing`.
//!
//! The service owns the one timer. The helper only reports (door E.6): the service asks it for a look with `do.poll`.

use super::sysconv;
use super::*;
use crate::errors::{CallResult, DoorError};
use pulse_core::rules::engine::HelperCmd;
use pulse_sys::{EventTimes, SysEvent, SysEventKind};
use pulse_types::helper::*;
use pulse_types::session::CapabilitiesResult;
use serde_json::json;

/// What the service says for an item that no helper can do (door E.1: "the service may add a reason").
const NO_HELPER: &str = "No helper in this session.";

/// Why `websites` is `limited` off Windows: only the Windows helper can read the address bar of a browser.
const WEBSITES_WINDOWS_ONLY: &str = "Pulse reads the address bar of the browser to count website time, and can do that on Windows only.";

fn rank(s: CapabilityState) -> u8 {
    match s {
        CapabilityState::Yes => 3,
        CapabilityState::Limited => 2,
        _ => 1,
    }
}

/// A reason that the service adds for an item that is `no` and has none.
fn reason_for_no(item: CapabilityItem) -> Option<&'static str> {
    match item {
        CapabilityItem::IdleCounter => Some("This desktop gives no idle counter."),
        CapabilityItem::CloseApp => Some("Closing apps is built in stage 5."),
        CapabilityItem::ScreenLock | CapabilityItem::ScreenGrey => Some("Screen actions are built in stages 4 and 5."),
        _ => None,
    }
}

fn to_tracker(item: CapabilityItem) -> Option<TrackerName> {
    match item {
        CapabilityItem::FrontAppEvents | CapabilityItem::FrontAppName => Some(TrackerName::AppUsage),
        CapabilityItem::IdleNotice | CapabilityItem::IdleCounter | CapabilityItem::SessionEvents | CapabilityItem::FullscreenState => {
            Some(TrackerName::ScreenTime)
        }
        CapabilityItem::SoundLevel | CapabilityItem::SoundDevice | CapabilityItem::SoundApp => Some(TrackerName::Sound),
        _ => None,
    }
}

impl Brain {
    // ---- the start token and the helper process ------------------------------------------------------------------

    pub(crate) fn issue_token(&mut self, session_id: &str) -> String {
        let token = crate::ids::start_token();
        let expires = self.clock.mono_ms() + TOKEN_LIFETIME_MS;
        self.tokens.push(StartToken { token: token.clone(), session_id: session_id.to_string(), expires_mono: expires, pid: None });
        token
    }

    /// Bind the token to the process that may use it (the slot of the user must be the current one). The helper proves itself with
    /// `helper.hello`; the pipe tells the process of the other end (door item 4).
    pub(crate) fn bind_token_pid(&mut self, token: &str, pid: Option<u32>) {
        if let Some(t) = self.tokens.iter_mut().find(|t| t.token == token) {
            t.pid = pid;
        }
    }

    /// Start the helper as a child of the service, with a start token in its environment (door C, E.6): that is the only variable ( the helper makes
    /// the pipe name and the session number itself). The token is never put on the command line. Nothing starts when no helper program is configured.
    pub(crate) fn start_helper_child(&mut self) {
        // System mode: the service runs as SYSTEM or root and must never start a program as itself in a user's name. On Windows
        // it starts the helper in the user's own session (`sessions.rs`); on macOS and Linux the system starts it (door E.6).
        if self.run_mode != RunMode::User {
            return;
        }
        let Some(program) = self.helper_program.clone() else { return };
        let session = crate::os::own_session_id();
        let token = self.issue_token(&session);
        let spawned = std::process::Command::new(&program)
            .env("PULSE_START_TOKEN", &token)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        match spawned {
            Ok(child) => {
                self.helper_child = Some(child);
                self.helper_started_mono = self.clock.mono_ms();
                self.helper_restart_due = None;
                self.helper_watch_due = Some(self.helper_started_mono + HELPER_WATCH_MS);
                self.log.info("started the helper as a child");
            }
            Err(e) => {
                self.log.error("could not start the helper", Some(&e));
                // A start that fails counts as a quick end: the next try comes later and later, and then stops.
                let now = self.clock.mono_ms();
                self.helper_started_mono = now;
                self.note_helper_end(now);
            }
        }
    }

    /// The child ended (or the service ended it): plan the next start. `HELPER_MAX_QUICK_ENDS` quick ends in a row stop
    /// the restarts; a run of `HELPER_STABLE_MS` or more starts the count again.
    fn note_helper_end(&mut self, now: u64) {
        self.helper_child = None;
        self.helper_watch_due = None;
        if now.saturating_sub(self.helper_started_mono) >= HELPER_STABLE_MS {
            self.helper_quick_ends = 0;
        } else {
            self.helper_quick_ends += 1;
        }
        if self.helper_quick_ends > HELPER_MAX_QUICK_ENDS {
            self.helper_restart_due = None;
            self.log.error(&format!("the helper ended {} times in a row, each within 5 minutes; it is not started again", self.helper_quick_ends), None);
            return;
        }
        let wait = match self.helper_quick_ends {
            0 | 1 => 0,
            2 => 5_000,
            _ => 30_000,
        };
        self.helper_restart_due = Some(now + wait);
    }

    /// Look at the child at the wakes of the service (every 5 s while it runs), and start a new one when it is due.
    pub(crate) fn watch_helper_child(&mut self, now: u64) -> bool {
        if self.helper_program.is_none() || self.state != ServiceState::Running {
            return false;
        }
        let mut did = false;
        if self.helper_watch_due.is_some_and(|d| d <= now) {
            self.helper_watch_due = Some(now + HELPER_WATCH_MS);
            let ended = match self.helper_child.as_mut().map(|c| c.try_wait()) {
                Some(Ok(Some(status))) => Some(format!("the helper child ended ({status})")),
                Some(Err(e)) => Some(format!("could not look at the helper child ({e})")),
                _ => None,
            };
            if let Some(why) = ended {
                self.log.warning(&why);
                self.note_helper_end(now);
                did = true;
            }
        }
        if self.helper_child.is_none() && self.helper_restart_due.is_some_and(|d| d <= now) {
            self.helper_restart_due = None;
            self.start_helper_child();
            did = true;
        }
        did
    }

    /// A helper that hangs is ended by the service when it is its own child; `watch_helper_child` starts a new one.
    fn end_hung_helper_child(&mut self) {
        let Some(mut child) = self.helper_child.take() else { return };
        self.log.warning("the helper child does not answer; it is ended");
        let _ = child.kill();
        let _ = child.wait();
        let now = self.clock.mono_ms();
        self.note_helper_end(now);
    }

    /// A data call of the helper came (an answer to a poll, or an event): the helper is not missing any more. `helper.back`,
    /// and the count starts again with this call.
    pub(crate) fn helper_alive(&mut self, conn: ConnId) {
        let session = self.session_of(conn);
        let m = self.now();
        let Some(l) = self.helpers.get_mut(&session).filter(|l| l.conn == conn) else { return };
        if !l.missing {
            return;
        }
        l.missing = false;
        l.missed = 0;
        let Some((_, since_mono)) = l.missing_since.take() else { return };
        self.emit(Topic::HelperBack, &HelperBack { session_id: session.clone(), at: stamp(m), missing_ms: m.mono_ms.saturating_sub(since_mono) });
        if self.active_session.as_deref() == Some(session.as_str()) {
            if !self.user.counting_on {
                self.start_counting(m);
            }
            if !matches!(self.user.session_state, SessionState::Locked | SessionState::Asleep) {
                self.sound_due = Some(m.mono_ms);
            }
            self.ask_safety_check(m.mono_ms);
            self.update_tray(m);
        }
    }

    // ---- the capability list ------------------------------------------------------------------------------------

    /// A helper that is connected and has not sent its list: nothing is promised.
    fn blank_caps() -> Vec<CapabilityEntry> {
        CapabilityItem::ALL
            .iter()
            .map(|item| CapabilityEntry {
                item: *item,
                state: if *item == CapabilityItem::LocalOffset { CapabilityState::Yes } else { CapabilityState::No },
                reason: None,
                missing: None,
            })
            .collect()
    }

    fn baseline() -> Vec<CapabilityEntry> {
        CapabilityItem::ALL
            .iter()
            .map(|item| match item {
                // The service answers the offset query itself, from the zone rules of the PC (door E.6).
                CapabilityItem::LocalOffset => CapabilityEntry { item: *item, state: CapabilityState::Yes, reason: None, missing: None },
                _ => CapabilityEntry {
                    item: *item,
                    state: CapabilityState::No,
                    reason: Some(NO_HELPER.to_string()),
                    missing: None,
                },
            })
            .collect()
    }

    /// The list of the helpers of this user, merged (door E.1): the best state of each item. With no helper, every item
    /// that needs a helper is `no` with the reason "No helper in this session.".
    pub(crate) fn merged_capabilities(&self) -> Vec<CapabilityEntry> {
        let mut out = self.merged_from_helpers();
        // Start at login is done by the service itself (its login entry), not by a helper: with the entry in place the
        // item is `yes` also where no helper is connected (Linux test machine with no desktop: the list said `no`, against the contract).
        // A helper that says `limited` keeps its word; only `no` is raised.
        if self.login_entry.is_some() {
            if let Some(e) = out.iter_mut().find(|e| e.item == CapabilityItem::StartAtLogin && e.state == CapabilityState::No) {
                *e = CapabilityEntry { item: e.item, state: CapabilityState::Yes, reason: None, missing: None };
            }
        }
        // `websites` is not an item of the system part: on Windows it is `yes` while a helper that reads the front app is there
        // (the helper reads the address bar), else `no`; on Linux and macOS it is `limited` with the plain reason (2.x has no
        // website time there either).
        let helper_there = out.iter().any(|e| e.item == CapabilityItem::FrontAppEvents && e.state == CapabilityState::Yes);
        if let Some(e) = out.iter_mut().find(|e| e.item == CapabilityItem::Websites) {
            *e = if !cfg!(windows) {
                CapabilityEntry {
                    item: e.item,
                    state: CapabilityState::Limited,
                    reason: Some(WEBSITES_WINDOWS_ONLY.to_string()),
                    missing: Some("Windows".to_string()),
                }
            } else if helper_there {
                CapabilityEntry { item: e.item, state: CapabilityState::Yes, reason: None, missing: None }
            } else {
                CapabilityEntry { item: e.item, state: CapabilityState::No, reason: Some(NO_HELPER.to_string()), missing: None }
            };
        }
        out
    }

    fn merged_from_helpers(&self) -> Vec<CapabilityEntry> {
        let mut out = Self::baseline();
        if self.helpers.is_empty() {
            return out;
        }
        for e in &mut out {
            let best = self
                .helpers
                .values()
                .filter_map(|l| l.caps.iter().find(|c| c.item == e.item))
                .max_by_key(|c| rank(c.state))
                .cloned();
            if let Some(b) = best {
                *e = b;
            } else if e.item != CapabilityItem::LocalOffset {
                e.reason = Some(NO_HELPER.to_string());
            }
            if e.item == CapabilityItem::LocalOffset {
                *e = CapabilityEntry { item: e.item, state: CapabilityState::Yes, reason: None, missing: None };
            }
            if e.state == CapabilityState::No && e.reason.is_none() {
                e.reason = reason_for_no(e.item).map(str::to_string);
            }
            if e.state == CapabilityState::Yes {
                e.reason = None;
                e.missing = None;
            }
        }
        out
    }

    /// Send `capabilities.changed` when the merged list is not the one that was sent last.
    pub(crate) fn check_capabilities(&mut self) {
        let now = self.merged_capabilities();
        if now != self.last_caps {
            self.last_caps = now.clone();
            self.emit(Topic::CapabilitiesChanged, &CapabilitiesChanged { items: now });
        }
    }

    /// May the service send a command that needs this item? Where no list has come yet, yes (the helper answers
    /// `not_supported` if it cannot).
    pub(crate) fn allowed(&self, session: &str, item: CapabilityItem) -> bool {
        match self.helpers.get(session) {
            None => false,
            Some(l) if !l.caps_known => true,
            Some(l) => l.caps.iter().find(|c| c.item == item).is_none_or(|c| c.state != CapabilityState::No),
        }
    }

    /// Is this item `yes` for the helper of this session? A `limited` tray (plain GNOME has no tray area) gets no tray commands:
    /// the helper answers `not_supported` and the service would then lower the item to `no`, against the contract (spec 2.9).
    /// Where no list has come yet, no: the first tray command went out before the list and GNOME lowered the tray to `no`
    /// (test run 2026-12-15: "command 1 failed: tray is not supported"). `call_sys_capabilities` asks for the tray again.
    pub(crate) fn is_yes(&self, session: &str, item: CapabilityItem) -> bool {
        match self.helpers.get(session) {
            None => false,
            Some(l) => l.caps.iter().find(|c| c.item == item).is_some_and(|c| c.state == CapabilityState::Yes),
        }
    }

    pub(crate) fn capabilities_result(&self) -> CapabilitiesResult {
        CapabilitiesResult { items: self.merged_capabilities() }
    }

    // ---- commands to the helper ---------------------------------------------------------------------------------

    /// Send a command to the helper of a session. `build` gets the command id of the connection. Returns false when
    /// there is no helper. A command that expects `sys.command_result` is kept until the answer, or 5 s.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn send_command(
        &mut self,
        session: &str,
        method: &str,
        expects_result: bool,
        engine_id: Option<u64>,
        item: Option<CapabilityItem>,
        build: impl FnOnce(u64) -> Value,
    ) -> bool {
        let Some(conn) = self.helpers.get(session).map(|l| l.conn) else { return false };
        let now = self.clock.mono_ms();
        let Some(c) = self.conns.get_mut(&conn) else { return false };
        let id = c.next_cmd;
        c.next_cmd += 1;
        if expects_result {
            c.pending.insert(id, PendingCmd { engine_id, item, deadline_mono: now + ANSWER_WAIT_MS });
        }
        let note = json!({ "jsonrpc": "2.0", "method": method, "params": build(id) });
        self.stats.commands_sent += 1;
        self.send_line(conn, crate::conn::line_of(&note));
        true
    }

    /// `do.play_sound`: true when the command went to the helper of the active session.
    pub(crate) fn play_sound(&mut self, cue: pulse_types::helper::PlayCue) -> bool {
        let Some(session) = self.active_session.clone() else { return false };
        if !self.allowed(&session, CapabilityItem::ShowAlert) {
            return false;
        }
        self.send_command(&session, "do.play_sound", true, None, Some(CapabilityItem::ShowAlert), |n| {
            Self::command_params(pulse_types::helper::DoPlaySound { command_id: n, cue })
        })
    }

    pub(crate) fn command_params<P: serde::Serialize>(p: P) -> Value {
        serde_json::to_value(p).unwrap_or(Value::Null)
    }

    /// The commands that the engines asked for (`HelperCmd`), with the words of an alert.
    pub(crate) fn send_engine_commands(&mut self, cmds: &[HelperCmd]) {
        let Some(session) = self.active_session.clone() else { return };
        for c in cmds {
            match c {
                HelperCmd::ShowAlert { command_id, alert, sound } => {
                    if !self.allowed(&session, CapabilityItem::ShowAlert) {
                        continue;
                    }
                    // The words follow the language setting of the user (empty: the system), read now so that a change
                    // of the setting counts for the next alert.
                    let setting = super::rulesdb::load_settings(&self.store, self.user.store_id, &*self.zone).map(|s| s.language).unwrap_or_default();
                    let lang = crate::texts::language_for(&setting, &self.session_language);
                    let (title, body) = (
                        crate::texts::text_for(lang, &alert.title_key, &alert.args),
                        crate::texts::text_for(lang, &alert.body_key, &alert.args),
                    );
                    let (id, kind, click, sound) = (alert.id.clone(), alert.kind, alert.click, *sound);
                    // The labels of the buttons in the same language.
                    let buttons: Vec<DoAlertButton> = alert
                        .buttons
                        .iter()
                        .map(|b| DoAlertButton { id: b.id.clone(), text: crate::texts::text_for(lang, &b.text_key, &alert.args) })
                        .collect();
                    self.send_command(&session, "do.show_alert", true, Some(*command_id), Some(CapabilityItem::ShowAlert), |n| {
                        Self::command_params(DoShowAlert { command_id: n, alert_id: id, kind, title, body, click, sound, buttons })
                    });
                }
                HelperCmd::ClearAlert(c) => {
                    if !self.allowed(&session, CapabilityItem::ShowAlert) {
                        continue;
                    }
                    let id = c.alert_id.clone();
                    self.send_command(&session, "do.clear_alert", true, Some(c.command_id), Some(CapabilityItem::ShowAlert), |n| {
                        Self::command_params(DoClearAlert { command_id: n, alert_id: id })
                    });
                }
                HelperCmd::MinimizeApp(c) => {
                    if !self.allowed(&session, CapabilityItem::MinimizeApp) {
                        // Nothing can minimize here: tell the engine at once, so that it does not ask again.
                        self.engine_command_failed(c.command_id);
                        continue;
                    }
                    let app = c.app.clone();
                    self.send_command(&session, "do.minimize_app", true, Some(c.command_id), Some(CapabilityItem::MinimizeApp), |n| {
                        Self::command_params(DoMinimizeApp { command_id: n, app })
                    });
                }
            }
        }
    }

    /// A command of an engine failed: the engine learns it as `CommandResult` (the failed set of 2.x).
    fn engine_command_failed(&mut self, engine_id: u64) {
        let m = self.now();
        let ev = SysEvent {
            at: EventTimes { wall: stamp(m), mono_ms: m.mono_ms },
            kind: SysEventKind::CommandResult { command_id: engine_id, outcome: CommandOutcome::Failed, detail: String::new() },
        };
        let out = self.with_engines(m, |e, c| e.on_event(c, &ev));
        self.apply_engine_out(out, m);
    }

    /// `do.close_app` and `do.screen_action`: only where the capability list of the helper allows it (door E.6).
    pub(crate) fn owner_command(&mut self, what: crate::msg::OwnerCommand) -> Result<(), DoorError> {
        use crate::msg::OwnerCommand;
        let item = match &what {
            OwnerCommand::CloseApp { .. } => CapabilityItem::CloseApp,
            OwnerCommand::ScreenAction(ScreenAction::Lock) => CapabilityItem::ScreenLock,
            OwnerCommand::ScreenAction(_) => CapabilityItem::ScreenGrey,
        };
        let Some(session) = self.active_session.clone() else { return Err(DoorError::not_available(item)) };
        if !self.helpers.get(&session).is_some_and(|l| l.caps.iter().any(|c| c.item == item && c.state != CapabilityState::No)) {
            return Err(DoorError::not_available(item));
        }
        let sent = match what {
            OwnerCommand::CloseApp { app, force } => self.send_command(&session, "do.close_app", true, None, Some(item), |n| {
                Self::command_params(DoCloseApp { command_id: n, app, force })
            }),
            OwnerCommand::ScreenAction(action) => self.send_command(&session, "do.screen_action", true, None, Some(item), |n| {
                Self::command_params(DoScreenAction { command_id: n, action })
            }),
        };
        if sent { Ok(()) } else { Err(DoorError::not_available(item)) }
    }

    // ---- polls -------------------------------------------------------------------------------------------------

    /// The core wants the front app: the next `do.poll` carries a safety check (door E.6).
    pub(crate) fn ask_safety_check(&mut self, _now: u64) {
        self.want_safety = true;
    }

    /// The 10 s sound poll. It runs while the session is active or locked (2.x: sound monitoring does not pause on lock,
    /// the project notes section 6), and nothing runs while it is asleep.
    pub(crate) fn sound_poll_now(&mut self, now: u64) {
        self.sound_due = None;
        let Some(session) = self.active_session.clone() else { return };
        if self.user.session_state == SessionState::Asleep || !self.allowed(&session, CapabilityItem::SoundLevel) {
            return;
        }
        self.want_sound = true;
        self.sound_due = Some(now + SOUND_POLL_MS);
    }

    /// Send the polls that are wanted, in one `do.poll`: `["safety_check", "sound"]` when both are due. One safety check
    /// waits at a time.
    pub(crate) fn send_polls(&mut self) {
        let (want_safety, want_sound) = (std::mem::take(&mut self.want_safety), std::mem::take(&mut self.want_sound));
        if !want_safety && !want_sound {
            return;
        }
        let Some(session) = self.active_session.clone() else { return };
        let now = self.clock.mono_ms();
        let mut what = Vec::new();
        let safety_ok = self.helpers.get(&session).is_some_and(|l| l.safety_deadline.is_none()) && self.allowed(&session, CapabilityItem::FrontAppName);
        if want_safety && safety_ok {
            what.push(PollKind::SafetyCheck);
        }
        if want_sound {
            what.push(PollKind::Sound);
        }
        if what.is_empty() {
            return;
        }
        let with_safety = what.contains(&PollKind::SafetyCheck);
        if self.send_command(&session, "do.poll", false, None, None, |n| Self::command_params(DoPoll { command_id: n, what })) && with_safety {
            if let Some(l) = self.helpers.get_mut(&session) {
                l.safety_deadline = Some(now + ANSWER_WAIT_MS);
            }
        }
    }

    /// Three safety-check polls in a row with no answer make `helper.missing` (door E.5).
    pub(crate) fn poll_deadlines(&mut self, now: u64) -> bool {
        let late: Vec<String> =
            self.helpers.iter().filter(|(_, l)| l.safety_deadline.is_some_and(|d| d <= now)).map(|(s, _)| s.clone()).collect();
        let mut did = false;
        for s in late {
            did = true;
            let m = self.now();
            let mut went_missing = false;
            if let Some(l) = self.helpers.get_mut(&s) {
                l.safety_deadline = None;
                l.missed += 1;
                if l.missed >= 3 && !l.missing {
                    l.missing = true;
                    l.missing_since = Some((stamp(m), m.mono_ms));
                    went_missing = true;
                }
            }
            if went_missing {
                self.log.warning("a helper did not answer three safety checks in a row");
                self.emit(Topic::HelperMissing, &HelperMissing { session_id: s.clone(), since: stamp(m) });
                // The count stops now: a helper that hangs sends no lock, sleep or idle notice, so the time after this
                // is not known (door E.5: missing never means no data). The time between its last answer and now
                // (up to 20 s: one poll after the answer, then three waits of 5 s) is already in the rows.
                if self.active_session.as_deref() == Some(s.as_str()) {
                    self.stop_counting(m);
                }
                self.end_hung_helper_child();
                self.update_tray(m);
            }
            // Ask again at once, at the moment of the deadline: a helper that hangs is asked every 5 s.
            self.want_safety = true;
        }
        did
    }

    /// A command that nobody answers in 5 s counts as failed (door E.6).
    pub(crate) fn command_deadlines(&mut self, now: u64) -> bool {
        let mut failed: Vec<(Option<u64>, Option<CapabilityItem>)> = Vec::new();
        let current = self.sys_id.clone();
        for c in self.conns.values_mut().filter(|c| c.identity.sys_id == current) {
            let due: Vec<u64> = c.pending.iter().filter(|(_, p)| p.deadline_mono <= now).map(|(id, _)| *id).collect();
            for id in due {
                if let Some(p) = c.pending.remove(&id) {
                    failed.push((p.engine_id, p.item));
                }
            }
        }
        let did = !failed.is_empty();
        for (engine_id, item) in failed {
            self.log.warning(&format!("a command to the helper got no answer ({})", item.map_or("none", |i| i.wire_name())));
            if let Some(e) = engine_id {
                self.engine_command_failed(e);
            }
        }
        did
    }

    // ---- helper.hello and the end of a helper ---------------------------------------------------------------------

    pub(crate) fn call_helper_hello(&mut self, conn: ConnId, p: HelperHelloParams) -> CallResult {
        if self.conns.get(&conn).is_some_and(|c| c.session.is_some()) {
            return Err(DoorError::bad_params("already_said_helper_hello"));
        }
        if p.session_id.is_empty() {
            return Err(DoorError::bad_field("field_missing", "session_id"));
        }
        let now = self.now();
        match p.proof {
            HelperProof::StartToken => {
                let Some(token) = p.start_token.as_deref() else {
                    return Err(DoorError::bad_field("field_missing", "start_token"));
                };
                // Every token is compared, with a compare that takes the same time for any input.
                let mut found = None;
                let caller_pid = self.conns.get(&conn).and_then(|c| c.identity.pid);
                for (i, t) in self.tokens.iter().enumerate() {
                    let same = crate::ids::same_secret(&t.token, token);
                    // A token that is bound to a process works for that process only: a program of the user that read the token out
                    // of the environment of the new helper gets `bad_token`, and the token stays for the real helper.
                    let process_ok = t.pid.is_none() || t.pid == caller_pid;
                    if same && process_ok && t.session_id == p.session_id && t.expires_mono > now.mono_ms {
                        found = Some(i);
                    }
                }
                match found {
                    // One use: the token is gone after the first good hello (door C).
                    Some(i) => {
                        self.tokens.remove(i);
                    }
                    None => return Err(DoorError::not_allowed("bad_token")),
                }
            }
            // The peer proof is for system mode on macOS and Linux (door C). User mode starts its helper itself. The program on the
            // other end of the socket is looked at, never the user id alone (wrong way).
            HelperProof::Peer => {
                if self.run_mode != RunMode::System {
                    return Err(DoorError::not_allowed("peer_proof_is_for_system_mode"));
                }
                let who = self.conns.get(&conn).map(|c| c.identity.clone()).ok_or_else(DoorError::internal)?;
                let Some(check) = self.peer_check.as_ref() else { return Err(DoorError::not_allowed("peer_proof_not_available")) };
                if let Err(reason) = check.check(&who, &p.session_id) {
                    self.log.warning(&format!("a peer helper was refused: {reason}"));
                    return Err(DoorError::not_allowed(reason));
                }
            }
            _ => return Err(DoorError::bad_params("unknown_proof")),
        }
        // A new helper for a session replaces the old one: the old connection closes (door E.6).
        if let Some(old) = self.helpers.remove(&p.session_id) {
            self.conn_gone(old.conn);
        }
        if let Some(c) = self.conns.get_mut(&conn) {
            c.caller = CallerKind::Helper;
            c.is_helper.store(true, std::sync::atomic::Ordering::SeqCst);
            c.session = Some(p.session_id.clone());
        }
        self.helpers.insert(
            p.session_id.clone(),
            HelperLink {
                conn,
                since: stamp(now),
                caps: Self::blank_caps(),
                caps_known: false,
                safety_deadline: None,
                missed: 0,
                missing: false,
                missing_since: None,
                last_front: None,
                last_front_at: None,
            },
        );
        if let Some((since, since_mono)) = self.missing.remove(&p.session_id) {
            let _ = since;
            self.emit(
                Topic::HelperBack,
                &HelperBack { session_id: p.session_id.clone(), at: stamp(now), missing_ms: now.mono_ms.saturating_sub(since_mono) },
            );
        }
        self.active_session = Some(p.session_id.clone());
        self.pending_ready = Some(p.session_id.clone());
        // The words of this user's alerts follow the language of the session (door E.6), for the time of this helper.
        if let Some(tag) = p.language.as_deref().filter(|t| !t.trim().is_empty() && t.len() <= 35) {
            self.session_language = tag.to_string();
        }
        Ok(serde_json::to_value(HelperHelloResult { user: self.user.id.clone(), now: stamp(now) }).unwrap_or(Value::Null))
    }

    /// What follows a good `helper.hello`, after its answer has been queued: the counting core starts, the idle
    /// thresholds go to the helper, the first polls go out.
    pub(crate) fn helper_ready(&mut self, session: &str) {
        let m = self.now();
        if !self.user.counting_on {
            self.start_counting(m);
        }
        let thresholds: Vec<u32> = self.user.core.idle_thresholds().to_vec();
        if self.allowed(session, CapabilityItem::IdleNotice) {
            self.send_command(session, "do.watch_idle", true, None, Some(CapabilityItem::IdleNotice), |n| {
                Self::command_params(DoWatchIdle { command_id: n, thresholds_s: thresholds })
            });
        }
        self.sync_os_focus_watch(m);
        self.sync_website_watch(m);
        self.ask_safety_check(m.mono_ms);
        self.sound_due = Some(m.mono_ms);
        self.check_capabilities();
        self.update_tray(m);
    }

    /// `do.os_focus_watch`: the helper reads the focus mode of the system only while the setting
    /// `device.os.windows_focus_link` is on and the PC is not asleep. Sent when the helper is ready, when the setting
    /// changes and when the PC goes to sleep or wakes.
    pub(crate) fn sync_os_focus_watch(&mut self, m: Moment) {
        let Some(session) = self.active_session.clone() else { return };
        let on = self.rules_at(m).focus.os_focus_integration && self.user.session_state != SessionState::Asleep;
        self.send_command(&session, "do.os_focus_watch", true, None, None, |n| Self::command_params(DoOsFocusWatch { command_id: n, on }));
    }

    /// The counting core runs while a helper is connected (the helper is the only source of events).
    pub(crate) fn start_counting(&mut self, m: Moment) {
        self.user.core = Core::new();
        self.user.persist.counting_reset();
        self.user.counting_on = true;
        let out = self.user.core.step(Input::Start(m));
        self.apply_core_out(out, m);
        self.sync_web_enabled(m);
    }

    pub(crate) fn stop_counting(&mut self, m: Moment) {
        if !self.user.counting_on {
            return;
        }
        let out = self.user.core.step(Input::Stop(m));
        self.apply_core_out(out, m);
        self.stop_web(m);
        self.user.counting_on = false;
        self.user.wake_core = None;
        self.user.persist.counting_reset();
        // The sound session needs the samples of the helper: with no helper it ends.
        let o = self.with_engines(m, |e, c| e.sound.stop(c));
        if let Err(e) = self.user.persist.apply_rows(&mut self.store, self.user.store_id, &o.rows) {
            self.log.error("could not write the end of the sound session", Some(&e));
        }
        self.sound_due = None;
    }

    /// The connection of a helper ended.
    pub(crate) fn helper_left(&mut self, session: &str, conn: ConnId) {
        if self.helpers.get(session).is_none_or(|l| l.conn != conn) {
            return;
        }
        self.helpers.remove(session);
        let m = self.now();
        self.missing.insert(session.to_string(), (stamp(m), m.mono_ms));
        self.log.warning("a helper connection ended");
        self.emit(Topic::HelperMissing, &HelperMissing { session_id: session.to_string(), since: stamp(m) });
        if self.active_session.as_deref() == Some(session) {
            self.active_session = self.helpers.keys().next_back().cloned();
        }
        if self.helpers.is_empty() {
            self.stop_counting(m);
        }
        self.check_capabilities();
        self.update_tray(m);
    }

    // ---- the sys.* calls -----------------------------------------------------------------------------------------

    /// Is this helper the one that feeds the core (the helper of the active session)?
    pub(crate) fn is_active(&self, conn: ConnId) -> bool {
        let session = self.conns.get(&conn).and_then(|c| c.session.clone());
        session.is_some() && session == self.active_session
    }

    pub(crate) fn session_of(&self, conn: ConnId) -> String {
        self.conns.get(&conn).and_then(|c| c.session.clone()).unwrap_or_default()
    }

    /// Give an event of the system part to the counting core and to the engines.
    pub(crate) fn feed_event(&mut self, ev: SysEvent) {
        let utc = ev.at.wall.utc_ms;
        let m = Moment { mono_ms: ev.at.mono_ms, utc_ms: utc, offset_min: self.zone.offset_min(utc) };
        if self.user.counting_on {
            let out = self.user.core.step(Input::Event { event: &ev, offset_min: m.offset_min });
            self.apply_core_out(out, m);
        }
        let out = self.with_engines(m, |e, c| e.on_event(c, &ev));
        self.apply_engine_out(out, m);
        self.update_tray(m);
    }

    pub(crate) fn call_sys_capabilities(&mut self, conn: ConnId, p: SysCapabilitiesParams) -> CallResult {
        for e in &p.items {
            if e.item == CapabilityItem::Unknown || e.state == CapabilityState::Unknown {
                return Err(DoorError::bad_params("unknown_word"));
            }
            if e.state == CapabilityState::Limited && (e.reason.is_none() || e.missing.is_none()) {
                return Err(DoorError::bad_params("limited_needs_reason_and_missing"));
            }
        }
        let session = self.session_of(conn);
        if let Some(l) = self.helpers.get_mut(&session) {
            let full = CapabilityItem::ALL.iter().filter(|i| **i != CapabilityItem::Websites).all(|i| p.items.iter().any(|e| e.item == *i));
            if full || !l.caps_known {
                // A helper that never named an item cannot do it.
                l.caps = Self::blank_caps();
            }
            for e in p.items {
                if let Some(slot) = l.caps.iter_mut().find(|c| c.item == e.item) {
                    *slot = e;
                }
            }
            l.caps_known = true;
        }
        self.check_capabilities();
        let m = self.now();
        self.update_tray(m);
        Ok(json!({}))
    }

    /// A stamp of the helper with the offset of the service's own zone (door E.6): the helper's offset is not used.
    fn zone_stamp(&self, at: &Stamp) -> Stamp {
        Stamp { utc_ms: at.utc_ms, offset_min: self.zone.offset_min(at.utc_ms) }
    }

    /// Tell the faces which app is in front, when it is not the one that the last `front_app.changed` of this session
    /// told (door E.5). `force`: the call is an event of the helper, which always tells.
    fn tell_front_app(&mut self, session: &str, front: Option<&FrontAppReport>, at: &Stamp, force: bool) {
        let now_front = front.map(|f| (f.app.clone(), f.name.clone(), f.fullscreen));
        let Some(l) = self.helpers.get_mut(session) else { return };
        if l.last_front == now_front && (!force || l.last_front_at == Some(at.utc_ms)) {
            // A safety check and an event of the helper that name the same app at the same moment are one fact (test run 2026-12-15:
            // the two came 1 ms apart and the faces got the event twice).
            return;
        }
        l.last_front = now_front;
        l.last_front_at = Some(at.utc_ms);
        let at = self.zone_stamp(at);
        self.emit(
            Topic::FrontAppChanged,
            &FrontAppChanged {
                session_id: session.to_string(),
                app: front.map(|f| f.app.clone()),
                name: front.map(|f| f.name.clone()),
                fullscreen: front.is_some_and(|f| f.fullscreen),
                at,
            },
        );
    }

    pub(crate) fn call_sys_front_app(&mut self, conn: ConnId, p: SysFrontAppParams) -> CallResult {
        if self.is_active(conn) {
            let session = self.session_of(conn);
            self.tell_front_app(&session, p.front_app.as_ref(), &p.at, true);
            self.feed_event(sysconv::front_app(&p));
        }
        Ok(json!({}))
    }

    pub(crate) fn call_sys_idle_notice(&mut self, conn: ConnId, p: SysIdleNoticeParams) -> CallResult {
        let Some(ev) = sysconv::idle_notice(&p) else { return Err(DoorError::bad_params("unknown_word")) };
        if self.is_active(conn) {
            let session = self.session_of(conn);
            let state = if p.state == IdleState::Idle { SessionState::Idle } else { SessionState::Active };
            let at = self.zone_stamp(&p.at);
            self.set_session_state(&session, state, at);
            self.feed_event(ev);
        }
        Ok(json!({}))
    }

    fn set_session_state(&mut self, session: &str, state: SessionState, at: Stamp) {
        if self.user.session_state == state {
            return;
        }
        self.user.session_state = state;
        self.emit(Topic::SessionChanged, &SessionChanged { session_id: session.to_string(), state, at });
    }

    pub(crate) fn call_sys_session(&mut self, conn: ConnId, p: SysSessionParams) -> CallResult {
        let Some(ev) = sysconv::session(&p) else { return Err(DoorError::bad_params("unknown_word")) };
        if matches!(p.event, SessionEvent::ZoneChange | SessionEvent::ClockChange) {
            // The offset of the new zone comes from the zone rules of the PC (door E.6).
            crate::os::refresh_zone();
        }
        // A lock or a sign-out of the screen ends every PIN session of that user (review 2026-12-20, door item 2; it is what
        // "until I lock it" also relies on).
        if matches!(p.event, SessionEvent::Lock | SessionEvent::SignOut | SessionEvent::RemoteDisconnect) {
            if let Some(user) = self.conns.get(&conn).map(|c| c.identity.sys_id.clone()) {
                for c in self.conns.values_mut().filter(|c| c.identity.sys_id == user && c.caller == CallerKind::PinSession) {
                    c.caller = CallerKind::OsUser;
                    self.log.info("a PIN session ended: the screen was locked");
                }
            }
        }
        if self.is_active(conn) {
            let session = self.session_of(conn);
            let new_state = match p.event {
                SessionEvent::Lock | SessionEvent::SignOut | SessionEvent::RemoteDisconnect => Some(SessionState::Locked),
                SessionEvent::Sleep => Some(SessionState::Asleep),
                SessionEvent::Unlock | SessionEvent::Wake | SessionEvent::RemoteConnect => Some(SessionState::Active),
                _ => None,
            };
            if let Some(s) = new_state {
                let at = self.zone_stamp(&p.at);
                let was_asleep = self.user.session_state == SessionState::Asleep;
                let was_live = !matches!(self.user.session_state, SessionState::Locked | SessionState::Asleep);
                self.set_session_state(&session, s, at);
                // The reader of the address bar stops on lock, sign-out, disconnect and sleep, and starts again at the return
                // only if the setting is on (2.x).
                if was_live != !matches!(s, SessionState::Locked | SessionState::Asleep) {
                    let m = self.now();
                    self.sync_website_watch(m);
                }
                // The watch of the system's focus mode stops while the PC sleeps and starts again at the wake.
                if was_asleep != (s == SessionState::Asleep) {
                    let m = self.now();
                    self.sync_os_focus_watch(m);
                }
                // The sound poll pauses only while asleep (2.x keeps it on lock); the other polls follow the same state and
                // start again at the unlock. A lock keeps the 10 s sound poll that is running.
                if s == SessionState::Asleep {
                    self.sound_due = None;
                } else if s != SessionState::Locked || self.sound_due.is_none() {
                    self.sound_due = Some(self.clock.mono_ms());
                }
            }
            self.feed_event(ev);
        }
        Ok(json!({}))
    }

    /// The system's focus mode went on or off. Only the helper of the active session counts. "On" starts a
    /// focus session when the setting is on and no session runs (2.x `OnWindowsFocusActiveChanged`, rows 154 to 156).
    pub(crate) fn call_sys_os_focus(&mut self, conn: ConnId, p: SysOsFocusParams) -> CallResult {
        if self.is_active(conn) && !self.importer.running() && !self.restoring {
            let m = Moment { mono_ms: p.mono_ms, utc_ms: p.at.utc_ms, offset_min: self.zone.offset_min(p.at.utc_ms) };
            if let Some((_, out)) = self.with_engines(m, |e, c| e.focus_os_changed(c, p.active)) {
                self.apply_engine_out(out, m);
            }
        }
        Ok(json!({}))
    }

    pub(crate) fn call_sys_sound(&mut self, conn: ConnId, p: SysSoundParams) -> CallResult {
        // Only the helper of the active session reports sound; the others are ignored (door E.6).
        if self.is_active(conn) {
            let m_at = Stamp { utc_ms: p.at.utc_ms, offset_min: self.zone.offset_min(p.at.utc_ms) };
            self.health.record_heartbeat(TrackerName::Sound, m_at, p.mono_ms, None);
            self.feed_event(sysconv::sound(&p));
        }
        Ok(json!({}))
    }

    pub(crate) fn call_sys_alert_clicked(&mut self, conn: ConnId, p: SysAlertClickedParams) -> CallResult {
        if !self.is_active(conn) {
            return Ok(json!({}));
        }
        // A button runs its door call first; a failure (a PIN is needed, an import runs) is the answer of this call and
        // the helper does not retry. The alert clears as for a click.
        let button_result = match p.button.as_deref() {
            Some(button) => Some(self.run_alert_button(&p.alert_id, button)),
            None => None,
        };
        self.feed_event(sysconv::alert_clicked(&p));
        match button_result {
            Some(Err(e)) => Err(e),
            _ => Ok(json!({})),
        }
    }

    /// The call that a button of an alert maps to, run as the person of the session (as the tray menu does) with the rules of the
    /// call: family lock and the busy checks of the call itself (door E.6 `sys.alert_clicked`). A button that the alert does not
    /// have, or an alert that the service does not know any more, runs nothing.
    fn run_alert_button(&mut self, alert_id: &str, button: &str) -> CallResult {
        let Some(target) = self.user.engines.book.button_target(alert_id, button) else {
            self.log.info(&format!("a press on the button {button} of an alert that the service does not know was ignored"));
            return Ok(json!({}));
        };
        let (method, params) = match (button, target) {
            ("more_time", Some(app)) => ("limit.more_time", json!({ "app": app })),
            ("start_focus", _) => ("focus.start", json!({})),
            ("back_to_work", Some(app)) => ("focus.back_to_work", json!({ "app": app })),
            ("restart_now", _) => ("update.install", json!({})),
            _ => return Err(DoorError::bad_params("unknown_button")),
        };
        let spec = pulse_types::registry::find_call(method).ok_or_else(DoorError::internal)?;
        if spec.family_lock && self.user.family.on && super::family::lock_applies(method, &params) {
            return Err(DoorError::new(pulse_types::error::ErrorCode::PinRequired));
        }
        if self.importer.running() || self.restoring {
            return Err(DoorError::new(pulse_types::error::ErrorCode::DataNotReady));
        }
        let result = self.run_change(CallerKind::OsUser, method, params);
        let m = self.now();
        self.update_tray(m);
        result.map(|_| json!({}))
    }

    pub(crate) fn call_sys_safety_check(&mut self, conn: ConnId, p: SysSafetyCheckParams) -> CallResult {
        let session = self.session_of(conn);
        if let Some(l) = self.helpers.get_mut(&session) {
            l.safety_deadline = None;
            l.missed = 0;
        }
        if self.is_active(conn) && self.user.counting_on {
            // A lost idle notice is repaired here (door E.6 `sys.safety_check`): the idle time says what the notices said.
            if let Some(idle_s) = p.idle_seconds {
                self.repair_idle(&session, &p, idle_s);
            }
            let answer = sysconv::front_from_safety_check(&p);
            let utc = p.at.utc_ms;
            let m = Moment { mono_ms: p.mono_ms, utc_ms: utc, offset_min: self.zone.offset_min(utc) };
            let out = self.user.core.step(Input::FrontAnswer { answer: &answer, offset_min: m.offset_min });
            self.apply_core_out(out, m);
            let out = self.with_engines(m, |e, c| e.on_front_answer(c, &answer));
            self.apply_engine_out(out, m);
        }
        // The app in front, when it is another one than the last event told (door E.5): a face draws it from the event.
        if self.is_active(conn) {
            self.tell_front_app(&session, p.front_app.as_ref(), &p.at, false);
        }
        Ok(json!({}))
    }

    /// The idle time of a safety check against the state that the notices made. At or over a threshold while the session
    /// is `active`: the notice of each threshold that is passed was lost, so feed it at the moment it passed
    /// (`mono_ms - (idle - threshold)`). Idle under the first threshold while the session is `idle`: the notice of the
    /// return was lost, feed it at the moment of the last input (the core cannot go back before its own time).
    fn repair_idle(&mut self, session: &str, p: &SysSafetyCheckParams, idle_s: u32) {
        let thresholds: Vec<u32> = self.user.core.idle_thresholds().to_vec();
        let Some(first) = thresholds.iter().copied().min() else { return };
        let event = |seconds_ago: u64, kind: SysEventKind| {
            let mono_ms = p.mono_ms.saturating_sub(seconds_ago * 1000);
            let utc_ms = p.at.utc_ms - (p.mono_ms - mono_ms) as i64;
            SysEvent { at: EventTimes { wall: Stamp { utc_ms, offset_min: p.at.offset_min }, mono_ms }, kind }
        };
        match self.user.session_state {
            SessionState::Active if idle_s >= first => {
                let mut passed: Vec<u32> = thresholds.into_iter().filter(|t| *t <= idle_s).collect();
                passed.sort_unstable();
                for t in passed {
                    let ev = event(u64::from(idle_s - t), SysEventKind::IdleThresholdPassed { seconds: t });
                    self.log.warning("an idle notice was lost; the idle time of the safety check repaired it");
                    let at = self.zone_stamp(&ev.at.wall);
                    self.set_session_state(session, SessionState::Idle, at);
                    self.feed_event(ev);
                }
            }
            SessionState::Idle if idle_s < first => {
                let ev = event(u64::from(idle_s), SysEventKind::InputReturned);
                self.log.warning("a notice of the return of input was lost; the idle time of the safety check repaired it");
                let at = self.zone_stamp(&ev.at.wall);
                self.set_session_state(session, SessionState::Active, at);
                self.feed_event(ev);
            }
            _ => {}
        }
    }

    pub(crate) fn call_sys_command_result(&mut self, conn: ConnId, p: SysCommandResultParams) -> CallResult {
        let pending = self.conns.get_mut(&conn).and_then(|c| c.pending.remove(&p.command_id));
        let Some(pending) = pending else {
            // A late answer to a command that already counted as failed: nothing to do.
            return Ok(json!({}));
        };
        match p.outcome {
            CommandOutcome::Done => {}
            CommandOutcome::NotSupported => {
                // The helper cannot do it: the item is `no` from now on, and the faces are told (door E.6).
                if let Some(item) = pending.item {
                    let session = self.session_of(conn);
                    if let Some(l) = self.helpers.get_mut(&session) {
                        if let Some(slot) = l.caps.iter_mut().find(|c| c.item == item) {
                            slot.state = CapabilityState::No;
                            slot.reason = None;
                            slot.missing = None;
                        }
                        l.caps_known = true;
                    }
                    self.check_capabilities();
                }
                if let Some(e) = pending.engine_id {
                    self.engine_command_failed(e);
                }
            }
            _ => {
                self.log.warning(&format!("a command to the helper failed ({})", pending.item.map_or("none", |i| i.wire_name())));
                if let Some(e) = pending.engine_id {
                    self.engine_command_failed(e);
                }
            }
        }
        Ok(json!({}))
    }

    pub(crate) fn call_sys_error(&mut self, _conn: ConnId, p: SysErrorParams) -> CallResult {
        // The log gets the item name only (door E.6 and G). The text goes to the tracker health.
        self.log.warning(&format!("the helper reports a fault in {}", p.item.wire_name()));
        if let Some(t) = to_tracker(p.item) {
            let m = self.now();
            self.health.record_heartbeat(t, stamp(m), m.mono_ms, Some(&p.text));
        }
        Ok(json!({}))
    }
}
