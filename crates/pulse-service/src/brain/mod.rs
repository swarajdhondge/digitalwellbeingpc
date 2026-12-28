//! The brain: the one thread that owns the state of the service (the store, the counting core, the rule engines, the
//! connections, the timer). Everything else sends it messages (`msg.rs`).
//!
//! The one timer: the brain waits for the next message with one time limit, the earliest of the wake of the
//! counting core, the wake of the rule engines, and the few moments that the service itself needs (the 10 s sound
//! poll, the end of a wait for an answer, the end of a confirm request, the next `usage.changed`, local midnight).
//! No other thread has a timer.

mod account;
mod backup;
mod calls;
mod change;
mod confirm;
mod controls;
mod developer;
mod dashboards;
mod export;
mod family;
mod google;
mod helper;
mod icons;
mod insights;
mod keeper;
mod light;
pub(crate) mod linking;
mod pairing;
pub(crate) mod persist;
mod reads;
pub mod remote;
mod rulesdb;
mod p2;
#[cfg(windows)]
mod sessions;
mod sysconv;
mod tray;
mod users;
mod update;
mod weekly;
mod websites;

use crate::clock::Clock;
use crate::config::{Config, ImportEnv, Importer, StepOutcome, ZoneSource};
use crate::health::HealthBoard;
use crate::ids::RandomAlertIds;
use crate::log::Logger;
use crate::msg::{ConnId, Ctl, Info, Msg, NewConn, WakeInfo};
use crate::os::Identity;
use crate::transport::Closer;
use crate::StartError;
use persist::Persist;
pub(crate) use tray::TrayShown;
use pulse_core::counting::{Core, Input, Moment, Output};
use pulse_core::rules::engine::{EngineOut, Engines};
use pulse_core::rules::zone::ZoneRules;
use pulse_core::rules::Ctx;
use pulse_core::time::{local_day, local_midnight_utc};
use pulse_store::{OpenParams, Store, StoreError, When};
use pulse_types::envelope::{Notification, Response};
use pulse_types::events::*;
use pulse_types::model::*;
use pulse_types::session::{ServiceState, Topic};
use pulse_types::USAGE_CHANGED_MIN_INTERVAL_MS;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::process::Child;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::sync::Arc;
use std::time::Duration;

/// The time that a helper has to answer a command or a poll (door E.6).
pub(crate) const ANSWER_WAIT_MS: u64 = 5_000;
/// The sound poll (door E.6): every 10 s while the session is active.
pub(crate) const SOUND_POLL_MS: u64 = 10_000;
/// A start token works for 60 seconds (door C).
pub(crate) const TOKEN_LIFETIME_MS: u64 = 60_000;
/// The service looks at its helper child every 5 s: the child ended or not.
pub(crate) const HELPER_WATCH_MS: u64 = 5_000;
/// A helper that ran this long counts as a good run: the count of quick ends starts again at 0.
pub(crate) const HELPER_STABLE_MS: u64 = 300_000;
/// The service starts a new helper at once after the first quick end, after 5 s after the second, and every 30 s after
/// the third. After this many quick ends in a row it starts no more until the service itself starts again.
pub(crate) const HELPER_MAX_QUICK_ENDS: u32 = 10;

pub(crate) struct Conn {
    pub id: ConnId,
    pub out: SyncSender<Vec<u8>>,
    pub closer: Arc<dyn Closer>,
    pub identity: Identity,
    pub client: Option<ClientKind>,
    pub client_version: String,
    pub caller: CallerKind,
    pub topics: HashSet<Topic>,
    /// The session of a helper connection, after `helper.hello`.
    pub session: Option<String>,
    /// The next command id on this connection (door E.6: counts up from 1 on the connection).
    pub next_cmd: u64,
    pub pending: BTreeMap<u64, PendingCmd>,
    /// The monotonic moment of `pin.open` for a PIN session. It never moves after that. Unused while the caller is not `pin_session`.
    pub pin_last: u64,
    /// Lines that were not a call (not JSON, or not a request). After `MAX_BAD_LINES` the connection is closed.
    pub bad_lines: u32,
    /// The connection is closing after `MAX_BAD_LINES` junk lines. The lines that were read before the close took effect are
    /// dropped with no answer and no log line, so a flood of junk costs the service no more than 8 lines for each connection.
    pub closing: bool,
    /// Shared with the accept loop; set after a good `helper.hello`, so that the loop never closes this connection to make room.
    pub is_helper: Arc<std::sync::atomic::AtomicBool>,
}

/// `release_free_memory` runs `TRIM_DELAY_MS` after `TRIM_AFTER_CLOSES` connections closed.
const TRIM_AFTER_CLOSES: u32 = 16;
const TRIM_DELAY_MS: u64 = 250;

/// The longest time that `drain_lines` handles queued lines before the timers get their turn.
const DRAIN_MS: u64 = 5;

/// A connection that sends this many lines that are not calls is closed. One client must not keep the service busy with junk.
pub(crate) const MAX_BAD_LINES: u32 = 8;

/// A command that waits for `sys.command_result`.
pub(crate) struct PendingCmd {
    /// The id that the rule engines gave the command (`HelperCmd`), for the answer to find its way back.
    pub engine_id: Option<u64>,
    pub item: Option<CapabilityItem>,
    pub deadline_mono: u64,
}

pub(crate) struct HelperLink {
    pub conn: ConnId,
    pub since: Stamp,
    pub caps: Vec<CapabilityEntry>,
    /// The helper sent its list at least once.
    pub caps_known: bool,
    /// The moment at which the answer to the poll that waits is late.
    pub safety_deadline: Option<u64>,
    pub missed: u32,
    /// `helper.missing` was sent for the polls that got no answer.
    pub missing: bool,
    pub missing_since: Option<(Stamp, u64)>,
    /// The front app that the last `front_app.changed` of this helper told (app, name, full screen); None: nothing.
    pub last_front: Option<(AppKey, String, bool)>,
    /// The moment (UTC ms) of that `front_app.changed`: an event of the helper with the same app and the same moment is the same fact told twice.
    pub last_front_at: Option<i64>,
}

pub(crate) struct StartToken {
    pub token: String,
    pub session_id: String,
    pub expires_mono: u64,
    /// Only this process may use the token. Set when the service started the helper itself (Windows, system mode). None: not bound.
    pub pid: Option<u32>,
}

pub(crate) struct ConfirmEntry {
    pub confirm_id: String,
    pub call: String,
    pub params: Value,
    pub summary: String,
    pub requested_by: ClientKind,
    pub requested_at: Stamp,
    pub expires_at: Stamp,
    pub expires_mono: u64,
}

pub(crate) struct UsageSent {
    pub day: String,
    /// The payload without `as_of`, to see whether a number changed.
    pub numbers: Value,
    pub mono_ms: u64,
}

pub(crate) struct User {
    pub id: UserId,
    pub store_id: i64,
    pub core: Core,
    /// The site core (website time, Windows only, opt-in): site time, beside the counting core.
    pub web: pulse_core::websites::WebCore,
    pub wake_web: Option<u64>,
    /// The counting core runs while a helper is connected (the helper is the only source of events).
    pub counting_on: bool,
    pub engines: Engines,
    /// Apps that stay closed (full version).
    pub keeper: pulse_core::rules::keeper::Keeper,
    pub bedtime: pulse_core::rules::keeper::BedtimeKeeper,
    /// Finds a held app after a rename of its program file.
    pub recognizer: pulse_core::rules::keeper::Recognizer,
    pub persist: Persist,
    pub wake_core: Option<u64>,
    pub wake_engines: Option<u64>,
    pub session_state: SessionState,
    /// Family mode of this user: on or off, the PIN record, the wrong tries.
    pub family: family::Lock,
}

pub struct Brain {
    /// The icons of apps (`icons.rs`).
    pub(crate) icons: icons::IconCache,
    /// Linked PCs: the counters of controls and the engine of the ways.
    pub(crate) link: linking::LinkState,
    /// The account of the paid sync: the server address of this build and the sign-in that runs.
    pub(crate) account: account::AccountEngine,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) zone: Box<dyn ZoneRules>,
    pub(crate) log: Arc<Logger>,
    pub(crate) store: Store,
    pub(crate) importer: Box<dyn Importer>,
    pub(crate) run_mode: RunMode,
    pub(crate) service_version: String,
    pub(crate) data_dir: PathBuf,
    pub(crate) started_at: Stamp,
    pub(crate) user: User,
    pub(crate) conns: BTreeMap<ConnId, Conn>,
    pub(crate) helpers: BTreeMap<String, HelperLink>,
    pub(crate) missing: BTreeMap<String, (Stamp, u64)>,
    pub(crate) active_session: Option<String>,
    /// The P2 rule (`p2.rs`): the monotonic moment up to which the time with no helper is written.
    pub(crate) p2_from: Option<u64>,
    /// When this user's session began (the brain or the user state was made): a session that never gets a helper is silent since then.
    pub(crate) p2_born: u64,
    pub(crate) tokens: Vec<StartToken>,
    pub(crate) health: HealthBoard,
    pub(crate) confirms: Vec<ConfirmEntry>,
    pub(crate) outbox: Vec<(Topic, Value)>,
    pub(crate) ids: RandomAlertIds,
    pub(crate) last_caps: Vec<CapabilityEntry>,
    pub(crate) stats: Info,
    pub(crate) stopping: bool,
    pub(crate) state: ServiceState,
    pub(crate) sound_due: Option<u64>,
    pub(crate) usage_sent: Option<UsageSent>,
    pub(crate) usage_due: Option<u64>,
    pub(crate) last_day: i64,
    /// The weekly summary: the Monday of the week of the last summary, whether it was read, and the next look.
    pub(crate) weekly_last: Option<i64>,
    pub(crate) weekly_loaded: bool,
    pub(crate) weekly_due: Option<u64>,
    pub(crate) helper_program: Option<PathBuf>,
    pub(crate) helper_child: Option<Child>,
    /// When the service looks at the child next (`HELPER_WATCH_MS` after the last look), and when it starts a new one.
    pub(crate) helper_watch_due: Option<u64>,
    pub(crate) helper_restart_due: Option<u64>,
    /// When the allocator gives its free memory back (`os::release_free_memory`): a short time after a burst of closed
    /// connections, so that the threads of the burst have ended. `closed_since_trim` counts the closes since the last time.
    pub(crate) trim_due: Option<u64>,
    pub(crate) closed_since_trim: u32,
    pub(crate) helper_started_mono: u64,
    pub(crate) helper_quick_ends: u32,
    /// A good `helper.hello` was answered: the follow-up (counting, idle thresholds, polls) runs after the answer.
    pub(crate) pending_ready: Option<String>,
    /// `service.stop` was answered: stop after the answer and the events.
    pub(crate) stop_after_reply: bool,
    pub(crate) tray_last: Option<TrayShown>,
    pub(crate) want_safety: bool,
    pub(crate) want_sound: bool,
    pub(crate) import_prev: ImportState,
    pub(crate) import_last: Option<ImportProgress>,
    pub(crate) import_sent: u64,
    pub(crate) import_due: Option<u64>,
    /// The sender of the channel of the brain itself: a job on a thread of its own ends with a message here.
    pub(crate) self_tx: Option<Sender<Msg>>,
    pub(crate) jobs: BTreeMap<u64, backup::Job>,
    pub(crate) next_job: u64,
    /// The job that the call that is handled now has started: its answer comes when the job ends.
    pub(crate) deferred: Option<backup::Deferred>,
    /// Who sent the call that is handled now (the identity of its connection, as the system gave it). An export in system mode is written as
    /// this caller (`export_as`). It is set for the length of one call and is None otherwise.
    pub(crate) call_identity: Option<Identity>,
    /// The program that writes an export as the caller (macOS and Linux); None is the program of the service.
    pub(crate) export_child: Option<PathBuf>,
    /// A restore runs: every call that needs the data returns `data_not_ready` (door D).
    pub(crate) restoring: bool,
    /// The system user of this service (`user.sys_kind`, `user.sys_id`): a restore finds the person again with it.
    pub(crate) own_sys: (i64, String),
    /// The zone of the PC; a job on a thread of its own makes its own zone rules from it.
    pub(crate) zone_src: ZoneSource,
    /// The import of the first start runs: the service is ready only when it ends.
    pub(crate) first_import: bool,
    /// The first-start import failed: the text for the start error.
    pub(crate) first_import_failed: Option<(String, bool)>,
    /// The importer waits (a test holds it): the loop looks again in a moment.
    pub(crate) import_pause: bool,
    pub(crate) sys_id: String,
    /// The start-at-login entry of this system, kept in step with the setting `launch_at_startup`.
    pub(crate) login_entry: Option<Box<dyn crate::startup::LoginEntry>>,
    /// The state of the other users of the PC, parked until a message of one of them comes (system mode, `users.rs`). In user
    /// mode it is empty.
    pub(crate) parked: BTreeMap<String, users::Slot>,
    /// The language tag that the helper of the current user told in `helper.hello`; empty when none was told.
    pub(crate) session_language: String,
    /// The check of the program of a `peer` helper (door C, system mode on macOS and Linux).
    pub(crate) peer_check: Option<Box<dyn crate::peer::PeerCheck>>,
    /// The helpers that the service started in desktop sessions (Windows, system mode, `sessions.rs`).
    #[cfg(windows)]
    pub(crate) session_helpers: BTreeMap<u32, sessions::SessionHelper>,
    #[cfg(windows)]
    pub(crate) failed_sessions: BTreeMap<u32, (u32, u64)>,
    #[cfg(windows)]
    pub(crate) session_scan_due: u64,
    /// The connection that makes the call that is handled now has an elevated token or uid 0 (door C, "admin").
    pub(crate) call_admin: bool,
    /// The connection that makes the call that is handled now (None outside a call of a connection).
    pub(crate) call_conn: Option<ConnId>,
    /// The updater and its state.
    pub(crate) updater: Box<dyn crate::updater::Updater>,
    pub(crate) update_schedule: pulse_update::schedule::Schedule,
    /// The setting `update_mode`, kept in step when it changes.
    pub(crate) update_mode: UpdateMode,
    /// The last view that the faces were told (`update.changed`).
    pub(crate) update_prev: Option<crate::updater::UpdateView>,
    /// The reason of the stop that follows the answer of the call that is handled now (`service.stop`: the person; an
    /// install: `update`).
    pub(crate) stop_reason: StopReason,
    /// Developer mode and the read keys.
    pub(crate) dev: crate::devkeys::DevKeys,
    /// The cost of the hash of a new family PIN.
    pub(crate) pin_cost: crate::family::Cost,
    /// Is the account of a user an administrator? Asked at most once a minute for each user (the lookup may start a process).
    pub(crate) admin_cache: BTreeMap<String, (u64, bool)>,
    /// The tries of `pin.open` that a user has left, and the monotonic time of the last refill (security.
    pub(crate) pin_tries: BTreeMap<String, (u32, u64)>,
    /// Whether the account of each user was an administrator at its last connection (`Identity::account_admin`). Windows cannot tell
    /// that for a user who has no connection, so `family.set` with `user` asks this (door item 8).
    pub(crate) seen_account_admin: BTreeMap<String, bool>,
    /// The monotonic moment of the last `data.doctor` that ran: one a minute (door item 3).
    pub(crate) doctor_last: Option<u64>,
    /// The local web address of developer mode, while it runs (`bridge.rs`).
    pub(crate) bridge: Option<crate::bridge::Bridge>,
    /// The person of this service: the bridge connects as this person, without admin rights.
    pub(crate) own_identity: Identity,
}

fn stamp(m: Moment) -> Stamp {
    Stamp { utc_ms: m.utc_ms, offset_min: m.offset_min }
}

impl Brain {
    /// Build the state: open the store, find the user, load the rules, start the engines. It runs on the thread of
    /// the brain, because the engines are not `Send`.
    pub fn new(cfg: Config, log: Arc<Logger>, own: Identity, _door_address: String) -> Result<Brain, StartError> {
        let Config { data_dir, run_mode, service_version, clock, zone, helper_program, mut importer, import_sources, fixed_key, door_address: _, login_entry, updater, peer_check, sync_server, pin_cost, export_child } = cfg;
        let dev = crate::devkeys::DevKeys::load(&data_dir).unwrap_or_else(|e| {
            // Safe state: developer mode off, no keys.
            log.error(&format!("developer mode starts off: {e}"), None);
            crate::devkeys::DevKeys::off(&data_dir)
        });
        let zone_src = zone;
        let zone = zone_src.make();
        let now_utc = clock.utc_ms();
        let now_mono = clock.mono_ms();
        let mut params = OpenParams::new(now_utc, crate::os::os_code(), &service_version);
        if let Some(k) = fixed_key {
            params = params.with_fixed_key(k);
        }
        let open_store = || match Store::open_or_recover(&data_dir, &params) {
            Ok(s) => Ok(s),
            Err(StoreError::AlreadyOpen { .. }) => Err(StartError::AlreadyRunning(
                "another Pulse service of this user already has the data folder open for writing".to_string(),
            )),
            Err(e) => Err(StartError::Store(e)),
        };
        let mut store = open_store()?;
        // The scratch folders of a backup or a restore that a stop interrupted.
        for note in pulse_store::remove_scratch_folders(&data_dir) {
            log.warning(&note);
        }
        // A file that a first start made but did not finish (killed in the import, data-format 6.8) holds nothing that
        // Pulse 3 tracked, because the door serves no client before the import ends. Make it again and import again.
        // Only when the file really holds no tracked row: if the mark was lost after the import (a failed write), the
        // service went on and tracked, and that data cannot be made again. Then the file stays and gets the mark (an earlier step,
        // finding 5). A file with rows of an import only is safe to remove: the old folders hold them.
        if !store.open_report().created && !import_sources.is_empty() && !store.first_start_done().map_err(StartError::Store)? {
            if store.has_own_tracked_rows().map_err(StartError::Store)? {
                log.warning("the data file has tracked days but no mark of a finished first start; it is kept and marked");
                store.mark_first_start_done().map_err(StartError::Store)?;
            } else {
                log.warning("an earlier first start did not finish; the data file is made again and the old data is imported again");
                store.abandon_new_file().map_err(StartError::Store)?;
                store = open_store()?;
            }
        }
        let report = store.open_report().clone();
        if report.created {
            log.info("made a new data file");
        }
        if report.unclean_stop {
            log.warning(&format!(
                "the last run did not stop cleanly; {} open rows were closed at their last seen time",
                report.recovered_rows.len()
            ));
        }
        if let Some(n) = &report.restored_from_safety_copy {
            log.warning(&format!("the data file was damaged; a safety copy was put in its place ({n})"));
        }
        if !report.restored_key_files.is_empty() {
            log.warning(&format!("{} key file(s) were written again from the good copy", report.restored_key_files.len()));
        }
        let uref = store
            .user_for_system(own.sys_kind, &own.sys_id, now_utc)
            .map_err(StartError::Store)?;
        let user_id = UserId::new(&uref.uuid_text()).map_err(StartError::Other)?;
        // The first start of Pulse 3 for this person (the file has no `first_start_done` mark): the importer copies the old
        // 2.x folders into the file in steps of the loop, and the door answers `importing` meanwhile.
        // A failed import removes the half-made file and stops with a plain message; the old folders are not changed.
        let first = !store.first_start_done().map_err(StartError::Store)? && !import_sources.is_empty();
        let first_import = first && importer.begin_first_start(import_sources.clone());
        if !first_import {
            importer.set_sources(import_sources);
            let last = store.last_import(uref.id).map_err(StartError::Store)?;
            let skipped = store.skipped_folders(uref.id).map_err(StartError::Store)?;
            importer.remember_last(last, skipped);
            if !store.first_start_done().map_err(StartError::Store)? {
                store.mark_first_start_done().map_err(StartError::Store)?;
            }
        }
        let loaded = rulesdb::load(&store, uref.id, &*zone).map_err(StartError::Store)?;
        let update_mode = rulesdb::load_settings(&store, uref.id, &*zone).map_err(StartError::Store)?.update_mode;
        let moment = Moment { mono_ms: now_mono, utc_ms: now_utc, offset_min: zone.offset_min(now_utc) };
        let snap = reads::Snap::empty();
        let ctx = Ctx { now: moment, zone: &*zone, usage: &snap };
        let mut engines = Engines::new(&loaded.rules, loaded.last_goal_reminder_ms, loaded.categories, Box::new(RandomAlertIds), &ctx);
        engines.limits.restore_more_time(&loaded.more_time);
        let started = engines.start(&ctx);
        let started_at = Stamp { utc_ms: now_utc, offset_min: moment.offset_min };
        let link = linking::LinkState::new(&store);
        let mut brain = Brain {
            icons: icons::IconCache::default(),
            account: account::AccountEngine::new(sync_server.filter(|_| crate::ACCOUNTS_ON)),
            clock,
            zone,
            log,
            store,
            importer,
            run_mode,
            service_version,
            data_dir,
            started_at,
            user: User {
                id: user_id,
                store_id: uref.id,
                core: Core::new(),
                web: pulse_core::websites::WebCore::new(),
                wake_web: None,
                counting_on: false,
                engines,
                keeper: pulse_core::rules::keeper::Keeper::new(),
                bedtime: pulse_core::rules::keeper::BedtimeKeeper::new(),
                recognizer: pulse_core::rules::keeper::Recognizer::new(),
                persist: Persist::new(),
                wake_core: None,
                wake_engines: None,
                session_state: SessionState::Active,
                family: family::Lock::default(),
            },
            link,
            conns: BTreeMap::new(),
            helpers: BTreeMap::new(),
            missing: BTreeMap::new(),
            active_session: None,
            p2_from: None,
            p2_born: now_mono,
            tokens: Vec::new(),
            health: HealthBoard::new(),
            confirms: Vec::new(),
            outbox: Vec::new(),
            ids: RandomAlertIds,
            last_caps: Vec::new(),
            stats: Info::default(),
            stopping: false,
            state: ServiceState::Starting,
            sound_due: None,
            usage_sent: None,
            usage_due: None,
            last_day: local_day(now_utc, moment.offset_min),
            weekly_last: None,
            weekly_loaded: false,
            weekly_due: None,
            helper_program,
            helper_child: None,
            helper_watch_due: None,
            helper_restart_due: None,
            trim_due: None,
            closed_since_trim: 0,
            helper_started_mono: 0,
            helper_quick_ends: 0,
            pending_ready: None,
            stop_after_reply: false,
            tray_last: None,
            want_safety: false,
            want_sound: false,
            import_prev: ImportState::None,
            import_last: None,
            import_sent: 0,
            import_due: None,
            self_tx: None,
            jobs: BTreeMap::new(),
            next_job: 0,
            deferred: None,
            call_identity: None,
            export_child,
            restoring: false,
            own_sys: (own.sys_kind, own.sys_id.clone()),
            zone_src,
            first_import,
            first_import_failed: None,
            import_pause: false,
            sys_id: own.sys_id.clone(),
            login_entry,
            parked: BTreeMap::new(),
            session_language: String::new(),
            peer_check,
            call_admin: false,
            call_conn: None,
            #[cfg(windows)]
            session_helpers: BTreeMap::new(),
            #[cfg(windows)]
            failed_sessions: BTreeMap::new(),
            #[cfg(windows)]
            session_scan_due: 0,
            updater,
            update_schedule: pulse_update::schedule::Schedule::new(now_mono, false),
            update_mode,
            update_prev: None,
            stop_reason: StopReason::UserRequest,
            dev,
            pin_cost,
            admin_cache: BTreeMap::new(),
            pin_tries: BTreeMap::new(),
            seen_account_admin: BTreeMap::new(),
            doctor_last: None,
            bridge: None,
            own_identity: own.clone(),
        };
        brain.load_family();
        brain.apply_engine_out(started, moment);
        brain.daily_jobs(moment);
        brain.suggest_categories(moment);
        brain.last_caps = brain.merged_capabilities();
        brain.state = ServiceState::Running;
        brain.log.info(&format!("service started, door version {}", pulse_types::DOOR_VERSION));
        if !brain.first_import {
            brain.sync_login_entry();
            brain.start_helper_child();
        }
        // System mode on Windows: the first look at the desktop sessions comes with the first message or wake of the loop.
        Ok(brain)
    }

    // ---- the loop ---------------------------------------------------------------------------------------------

    /// The sender of the brain's own channel, for the jobs on threads of their own.
    pub fn set_self_sender(&mut self, tx: Sender<Msg>) {
        // The thread of the updater wakes the brain with a message to itself.
        let wake_tx = std::sync::Mutex::new(tx.clone());
        let wake: crate::updater::Waker = Arc::new(move || {
            if let Ok(tx) = wake_tx.lock() {
                let _ = tx.send(Msg::UpdateChanged);
            }
        });
        self.updater.set_runtime(self.log.clone(), wake);
        self.self_tx = Some(tx);
        if let Err(e) = self.bridge_sync() {
            self.log.warning(&format!("the local web address did not start: {e}"));
        }
    }

    /// Handle messages until the service stops. This is the only place where the service waits.
    pub fn run(mut self, rx: Receiver<Msg>, ready: Sender<Result<(), StartError>>) {
        if !self.first_import {
            let _ = ready.send(Ok(()));
            // The notice "installed" after an automatic install, and the install of a package that waits (mode "Automatic").
            self.update_at_start();
        }
        // A message that ended a batch of lines (see `drain_lines`): it is handled first in the next turn, after the timer work.
        let mut carry: Option<Msg> = None;
        loop {
            self.run_due();
            if let Some((why, disk_full)) = self.first_import_failed.take() {
                // Data-format 6.8: the half-made file is removed and the service does not start with an empty file.
                self.log.error("the import of the old Pulse data failed", None);
                let Brain { store, log, .. } = self;
                if let Err(x) = store.abandon_new_file() {
                    log.error("the half-made data file could not be removed", Some(&x));
                }
                let _ = ready.send(Err(if disk_full { StartError::DiskFull(why) } else { StartError::Other(why) }));
                return;
            }
            if self.first_import && !self.importer.running() {
                self.first_import = false;
                let _ = ready.send(Ok(()));
            }
            if self.stopping {
                break;
            }
            let importing = self.importer.running();
            let wait = if importing { Some(Duration::from_millis(if self.import_pause { 20 } else { 0 })) } else { self.timer_wait() };
            let msg = match wait {
                _ if carry.is_some() => carry.take(),
                Some(d) => match rx.recv_timeout(d) {
                    Ok(m) => Some(m),
                    Err(RecvTimeoutError::Timeout) => {
                        if !importing {
                            self.stats.timer_wakes += 1;
                        }
                        None
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                },
                None => match rx.recv() {
                    Ok(m) => Some(m),
                    Err(_) => break,
                },
            };
            if let Some(m) = msg {
                self.handle(m);
                carry = self.drain_lines(&rx);
            }
            if self.stopping {
                break;
            }
        }
        self.shutdown(StopReason::UserRequest);
        self.close_store();
    }

    /// Handle the lines that wait in the queue one after the other, without the timer work between them. One turn of the loop above
    /// costs about 20 microseconds (the due times of every user are worked out); a flood of 5000 junk lines would hold the door
    /// for 100 ms (found in a Linux test machine). Only `Line` and `Closed` messages are taken here, and for at most
    /// `DRAIN_MS`, so a due timer waits a few milliseconds at most and a test clock (which moves only with a `Ctl`) sees the
    /// same order as before.
    /// Returns the first message that is not a line: the loop above handles it in its next turn.
    fn drain_lines(&mut self, rx: &Receiver<Msg>) -> Option<Msg> {
        let start = std::time::Instant::now();
        let limit = Duration::from_millis(DRAIN_MS);
        while start.elapsed() < limit && !self.stopping {
            match rx.try_recv() {
                Ok(m @ (Msg::Line { .. } | Msg::Closed { .. })) => self.handle(m),
                Ok(other) => return Some(other),
                Err(_) => return None,
            }
        }
        None
    }

    /// How long the one timer sleeps. A test clock never moves by itself: then the brain waits for the next message.
    fn timer_wait(&mut self) -> Option<Duration> {
        if !self.clock.is_real() {
            return None;
        }
        let at = self.wake_info().timer?;
        let now = self.clock.mono_ms();
        Some(Duration::from_millis(at.saturating_sub(now).max(1)))
    }

    /// The moments that ask for the one timer: the earliest of all users.
    pub(crate) fn wake_info(&mut self) -> WakeInfo {
        let mut all = self.wake_info_one();
        if !self.parked.is_empty() {
            let back = self.sys_id.clone();
            for key in self.user_keys().into_iter().skip(1) {
                self.switch_to(&key);
                let w = self.wake_info_one();
                all.counting = [all.counting, w.counting].into_iter().flatten().min();
                all.engines = [all.engines, w.engines].into_iter().flatten().min();
                all.service = [all.service, w.service].into_iter().flatten().min();
                all.timer = [all.timer, w.timer].into_iter().flatten().min();
            }
            self.switch_to(&back);
        }
        all
    }

    fn wake_info_one(&self) -> WakeInfo {
        let counting = if self.user.counting_on { self.user.wake_core } else { None };
        let engines = self.user.wake_engines;
        let service = self.service_wake();
        let web = if self.user.counting_on { self.user.wake_web } else { None };
        let timer = [counting, web, engines, service].into_iter().flatten().min();
        WakeInfo { counting, engines, service, timer }
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Open(n) => self.open_conn(n),
            Msg::Line { conn, .. } if self.conns.get(&conn).is_some_and(|c| c.closing) => {
                // A connection that is closing after junk: its later lines are dropped (see `Conn::closing`).
            }
            Msg::Line { conn, bytes, .. } => {
                // The user of the connection comes first: from here on the fields hold the state of that user only.
                if let Some(owner) = self.owner_of(conn) {
                    self.switch_to(&owner);
                }
                self.call_admin = self.conns.get(&conn).is_some_and(|c| c.identity.admin);
                self.call_conn = Some(conn);
                self.handle_line(conn, bytes);
                self.call_admin = false;
                self.call_conn = None;
            }
            Msg::TooLong { conn } => {
                self.log.warning("a line was longer than the limit; the connection is closed");
                self.reply_error(conn, None, crate::conn::too_long_error());
                self.close_after_flush(conn);
            }
            Msg::Closed { conn } => self.conn_gone(conn),
            Msg::Ctl(c) => self.ctl(c),
            Msg::Job(d) => self.job_done(*d),
            Msg::UpdateChanged => {
                self.pump_update();
            }
        }
        self.send_polls();
    }

    fn ctl(&mut self, c: Ctl) {
        match c {
            Ctl::Sync(reply) => {
                self.run_due();
                let _ = reply.send(());
            }
            Ctl::Stop(reply) => {
                self.shutdown(StopReason::SystemShutdown);
                self.stopping = true;
                let _ = reply.send(());
            }
            Ctl::Command { what, reply } => {
                let _ = reply.send(self.owner_command(what));
            }
            Ctl::IssueToken { user, session_id, pid, reply } => {
                // A user that is not known has no slot: the reply is dropped and the caller sees no token.
                if let Some(u) = user {
                    if !self.has_user(&u) {
                        return;
                    }
                    self.switch_to(&u);
                }
                let token = self.issue_token(&session_id);
                self.bind_token_pid(&token, pid);
                let _ = reply.send(token);
            }
            Ctl::Link { req, reply } => {
                let _ = reply.send(self.link_request(req));
            }
            Ctl::Info(reply) => {
                let mut info = self.stats.clone();
                info.wake = self.wake_info();
                info.connections = self.conns.len();
                info.helpers = self.helpers.len() + self.parked.values().map(|s| s.helpers.len()).sum::<usize>();
                info.state_running = self.state == ServiceState::Running;
                let _ = reply.send(info);
            }
        }
    }

    // ---- time -------------------------------------------------------------------------------------------------

    pub(crate) fn now(&self) -> Moment {
        let (mono, utc) = self.clock.both_ms();
        Moment { mono_ms: mono, utc_ms: utc, offset_min: self.zone.offset_min(utc) }
    }

    pub(crate) fn when(&self, m: Moment) -> When {
        When { now_ms: m.utc_ms, today: local_day(m.utc_ms, m.offset_min) }
    }

    /// Run everything that is due: the wake of the counting core, the wake of the engines and the moments of the
    /// service. After this the state is current for the clock as it stands.
    pub(crate) fn run_due(&mut self) {
        #[cfg(windows)]
        {
            let now = self.clock.mono_ms();
            self.scan_sessions(now);
        }
        if self.parked.is_empty() {
            self.run_due_one();
        } else {
            self.for_each_user(|b| b.run_due_one());
        }
    }

    /// `run_due` for the user whose state is in the fields.
    fn run_due_one(&mut self) {
        for _ in 0..64 {
            let now = self.clock.mono_ms();
            let mut did = false;
            if self.user.counting_on && self.user.wake_core.is_some_and(|w| w <= now) {
                self.user.wake_core = None;
                let m = self.now();
                let out = self.user.core.step(Input::Wake(m));
                self.apply_core_out(out, m);
                // The rules look at every change of the usage (engines `on_wake` is cheap and idempotent).
                did = true;
            }
            if self.user.counting_on && self.user.wake_web.is_some_and(|w| w <= now) {
                self.run_web_wake();
                did = true;
            }
            if self.user.wake_engines.is_some_and(|w| w <= now) {
                self.user.wake_engines = None;
                let m = self.now();
                let out = self.with_engines(m, |e, c| e.on_wake(c));
                self.apply_engine_out(out, m);
                did = true;
            }
            if self.run_service_due(now) {
                did = true;
            }
            if !did {
                break;
            }
        }
        self.send_polls();
        self.flush_events();
    }

    /// The wakes that the service has itself.
    fn service_wake(&self) -> Option<u64> {
        let mut w: Vec<u64> = Vec::new();
        w.extend(self.sound_due);
        w.extend(self.usage_due);
        w.extend(self.import_due);
        w.extend(self.weekly_wake());
        w.extend(self.link_wake());
        w.extend(self.account_wake());
        w.extend(self.confirms.iter().map(|c| c.expires_mono));
        for l in self.helpers.values() {
            w.extend(l.safety_deadline);
        }
        for c in self.conns.values().filter(|c| self.conn_is_current(c)) {
            w.extend(c.pending.values().map(|p| p.deadline_mono));
        }
        w.extend(self.tokens.iter().map(|t| t.expires_mono));
        w.extend(self.helper_watch_due);
        w.extend(self.helper_restart_due);
        w.extend(self.p2_wake());
        w.extend(self.trim_due);
        #[cfg(windows)]
        w.extend(self.session_wake());
        w.extend(self.update_wake());
        // Local midnight: the day of `usage.changed` and the daily jobs change there (door E.5).
        let m = self.now();
        let next_midnight = local_midnight_utc(local_day(m.utc_ms, m.offset_min) + 1, m.offset_min);
        w.push(m.mono_ms + (next_midnight - m.utc_ms).max(1) as u64);
        w.into_iter().min()
    }

    fn run_service_due(&mut self, now: u64) -> bool {
        let mut did = false;
        if self.trim_due.is_some_and(|d| d <= now) {
            self.trim_due = None;
            self.closed_since_trim = 0;
            let began = std::time::Instant::now();
            crate::os::release_free_memory();
            // The allocator may hold its locks while it gives memory back; a slow call would stall every thread (macOS test machine, flood).
            if began.elapsed() >= std::time::Duration::from_millis(20) {
                self.log.warning(&format!("giving free memory back took {} ms", began.elapsed().as_millis()));
            }
        }
        did |= self.poll_deadlines(now);
        did |= self.watch_helper_child(now);
        did |= self.p2_step(now);
        did |= self.command_deadlines(now);
        did |= self.expire_confirms(now);
        did |= self.step_import();
        did |= self.pump_import(now);
        did |= self.step_update(now);
        did |= self.account_step(now);
        did |= self.link_step(now);
        if self.sound_due.is_some_and(|d| d <= now) {
            self.sound_poll_now(now);
            did = true;
        }
        let m = self.now();
        let day = local_day(m.utc_ms, m.offset_min);
        if day != self.last_day {
            self.last_day = day;
            self.daily_jobs(m);
            self.maybe_usage_changed(m, true);
            did = true;
        } else if self.usage_due.is_some_and(|d| d <= now) {
            self.usage_due = None;
            self.maybe_usage_changed(m, false);
            did = true;
        }
        self.check_weekly(m);
        let before = self.tokens.len();
        self.tokens.retain(|t| t.expires_mono > now);
        did || before != self.tokens.len()
    }

    // ---- the two inputs of the engines -------------------------------------------------------------------------

    /// Run one call of the engines with the usage as it is at `m`.
    pub(crate) fn with_engines<T>(&mut self, m: Moment, f: impl FnOnce(&mut Engines, &Ctx) -> T) -> T {
        let snap = reads::snapshot(&self.store, &self.user, m);
        let ctx = Ctx { now: m, zone: &*self.zone, usage: &snap };
        // Full version: a reached block holds the app closed. The light version minimizes, as in stage 1.
        self.user.engines.set_close_limits(self.run_mode == RunMode::System);
        f(&mut self.user.engines, &ctx)
    }

    /// Write what the counting core said, keep its wake, and ask for the front app when it wants it.
    pub(crate) fn apply_core_out(&mut self, out: Output, m: Moment) {
        match self.user.persist.apply_counting(&mut self.store, self.user.store_id, &out.calls) {
            Ok(0) => {}
            Ok(n) => self.log.warning(&format!("{n} counting calls named a row that was never saved")),
            Err(e) => {
                self.log.error("could not write the rows of the counting core", Some(&e));
                let at = stamp(m);
                self.health.record_heartbeat(TrackerName::ScreenTime, at.clone(), m.mono_ms, Some("could not save rows"));
                self.health.record_heartbeat(TrackerName::AppUsage, at, m.mono_ms, Some("could not save rows"));
            }
        }
        self.user.wake_core = out.next_wake_mono_ms;
        // A heartbeat for each tracker that has an open row: the "last seen" note was written.
        let at = stamp(m);
        let rows = self.user.core.open_rows();
        if rows.iter().any(|r| r.table == pulse_core::counting::RowTable::ScreenSeg) {
            self.health.record_heartbeat(TrackerName::ScreenTime, at.clone(), m.mono_ms, None);
        }
        if rows.iter().any(|r| r.table == pulse_core::counting::RowTable::AppUse) {
            self.health.record_heartbeat(TrackerName::AppUsage, at, m.mono_ms, None);
        }
        if out.query_front {
            self.ask_safety_check(m.mono_ms);
        }
        self.feed_web_context(m);
        self.update_tray(m);
        self.maybe_usage_changed(m, false);
    }

    /// Give out what the engines said: rows and values to the store, alert events to the faces, commands to the helper.
    pub(crate) fn apply_engine_out(&mut self, out: EngineOut, m: Moment) {
        match self.user.persist.apply_rows(&mut self.store, self.user.store_id, &out.rows) {
            Ok(0) => {}
            Ok(n) => self.log.warning(&format!("{n} rule row calls named a row that was never saved")),
            Err(e) => self.log.error("could not write the rows of the rules", Some(&e)),
        }
        for s in &out.saves {
            match s {
                pulse_core::rules::Save::GoalLastReminder(v) => {
                    let value = v.map(pulse_store::SettingValue::Int);
                    if let Err(e) = self.store.set_setting(self.user.store_id, "device.goal.last_reminder_ms", value, m.utc_ms) {
                        self.log.error("could not save the last goal reminder", Some(&e));
                    }
                }
                pulse_core::rules::Save::LimitMoreTime(text) => {
                    let value = Some(pulse_store::SettingValue::Text(text.clone()));
                    if let Err(e) = self.store.set_setting(self.user.store_id, "device.limits.more_time", value, m.utc_ms) {
                        self.log.error("could not save the limits that took more time", Some(&e));
                    }
                }
            }
        }
        for e in &out.alert_events {
            match e {
                pulse_core::rules::alerts::AlertEvent::Raised(a) => self.emit(Topic::AlertRaised, &AlertRaised { alert: a.clone() }),
                pulse_core::rules::alerts::AlertEvent::Cleared { id, reason, at } => {
                    self.emit(Topic::AlertCleared, &AlertCleared { id: id.clone(), reason: *reason, at: at.clone() })
                }
            }
        }
        self.send_engine_commands(&out.helper);
        for cue in &out.sounds {
            let pulse_core::rules::SoundCue::FocusCompleted = cue;
            // `do.play_sound` (door E.6). A cue that no helper can play (no helper, or `show_alert` is `no`) is
            // counted as unplayed, and nothing else happens.
            if !self.play_sound(pulse_types::helper::PlayCue::FocusCompleted) {
                self.stats.unplayed_focus_sounds += 1;
            }
        }
        self.user.wake_engines = out.next_wake_mono_ms;
        if let Some(held) = &out.hold {
            // The keeper looks again every 5 s while an app is held (an app that starts again is closed again).
            if let Some(next) = self.keeper_run(held, m) {
                self.user.wake_engines = Some(self.user.wake_engines.map_or(next, |w| w.min(next)));
            }
        }
        if let Some(active) = out.bedtime_active {
            if let Some(next) = self.bedtime_run(active, out.bedtime_lock, m) {
                self.user.wake_engines = Some(self.user.wake_engines.map_or(next, |w| w.min(next)));
            }
        }
        self.update_tray(m);
    }

    // ---- connections and events --------------------------------------------------------------------------------

    fn open_conn(&mut self, n: NewConn) {
        // The user of the connection gets a state of their own the first time they come (system mode, `users.rs`).
        if let Err(why) = self.add_user(&n.identity) {
            self.log.error(&format!("could not set up a user of this PC: {why}"), None);
            let e = crate::errors::DoorError::not_allowed("unknown_user");
            let _ = n.out.try_send(crate::conn::line_of(&serde_json::to_value(e.response(None)).unwrap_or_default()));
            let _ = n.out.try_send(Vec::new());
            return;
        }
        self.seen_account_admin.insert(n.identity.sys_id.clone(), n.identity.account_admin);
        self.conns.insert(
            n.id,
            Conn {
                id: n.id,
                out: n.out,
                closer: n.closer,
                identity: n.identity,
                client: None,
                client_version: String::new(),
                caller: n.caller,
                topics: HashSet::new(),
                session: None,
                next_cmd: 1,
                pending: BTreeMap::new(),
                pin_last: 0,
                bad_lines: 0,
                closing: false,
                is_helper: n.is_helper,
            },
        );
    }

    /// The connection ended (the other side closed it, or it was dropped here).
    fn conn_gone(&mut self, id: ConnId) {
        let Some(c) = self.conns.remove(&id) else { return };
        c.closer.close();
        // A burst of closed connections (a flood) leaves free memory in the arenas of their threads: give it back soon.
        self.closed_since_trim += 1;
        if self.closed_since_trim >= TRIM_AFTER_CLOSES && self.trim_due.is_none() {
            self.trim_due = Some(self.clock.mono_ms() + TRIM_DELAY_MS);
        }
        if let Some(session) = c.session {
            // The helper belongs to the user of the connection: that user's state is the one that changes.
            self.switch_to(&c.identity.sys_id);
            self.helper_left(&session, id);
        }
    }

    /// Put a line in the queue of a connection. A full queue drops the connection (door E.5): a subscriber that does
    /// not read can never block the service, the other subscribers or the tracking.
    pub(crate) fn send_line(&mut self, conn: ConnId, line: Vec<u8>) {
        let Some(c) = self.conns.get(&conn) else { return };
        match c.out.try_send(line) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                let kind = c.client.map_or("unknown", |k| k.wire_name());
                // Only the client kind and the words "buffer full" (door E.5 and G).
                self.log.warning(&format!("dropped a subscriber ({kind}): buffer full"));
                self.stats.dropped_subscribers += 1;
                self.drop_conn(conn);
            }
            Err(TrySendError::Disconnected(_)) => self.conn_gone(conn),
        }
    }

    pub(crate) fn drop_conn(&mut self, id: ConnId) {
        self.conn_gone(id);
    }

    /// End the connection after the lines that wait.
    /// A line that was not a call: answer it, count it, and close the connection after `MAX_BAD_LINES` of them.
    pub(crate) fn bad_line(&mut self, conn: ConnId, id: Option<pulse_types::envelope::Id>, e: crate::errors::DoorError) {
        self.reply_error(conn, id, e);
        let over = self.conns.get_mut(&conn).is_some_and(|c| {
            c.bad_lines += 1;
            let over = c.bad_lines >= MAX_BAD_LINES;
            c.closing = over;
            over
        });
        if over {
            self.log.warning("a connection sent too many lines that are not calls; it is closed");
            self.close_after_flush(conn);
        }
    }

    pub(crate) fn close_after_flush(&mut self, id: ConnId) {
        if let Some(c) = self.conns.get(&id) {
            // The queue may be full: then the connection is dropped at once.
            if c.out.try_send(Vec::new()).is_err() {
                self.drop_conn(id);
            }
        }
    }

    pub(crate) fn reply_ok(&mut self, conn: ConnId, id: pulse_types::envelope::Id, result: Value) {
        let v = serde_json::to_value(Response { jsonrpc: pulse_types::envelope::JsonRpc, id, result }).unwrap_or(Value::Null);
        self.send_line(conn, crate::conn::line_of(&v));
    }

    pub(crate) fn reply_error(&mut self, conn: ConnId, id: Option<pulse_types::envelope::Id>, e: crate::errors::DoorError) {
        let v = serde_json::to_value(e.response(id)).unwrap_or(Value::Null);
        self.send_line(conn, crate::conn::line_of(&v));
    }

    /// Keep an event. It is sent to the subscribers when the call that caused it has been answered (door E:
    /// "the answer of a change call comes first, then the event").
    pub(crate) fn emit<P: Serialize>(&mut self, topic: Topic, params: &P) {
        let note = Notification { jsonrpc: pulse_types::envelope::JsonRpc, method: topic.wire_name().to_string(), params };
        match serde_json::to_value(&note) {
            Ok(v) => self.outbox.push((topic, v)),
            Err(e) => self.log.error("could not write an event", Some(&e)),
        }
    }

    pub(crate) fn flush_events(&mut self) {
        let events = std::mem::take(&mut self.outbox);
        for (topic, value) in events {
            let line = crate::conn::line_of(&value);
            // An event of a user goes to the connections of that user only (door A, door C).
            let ids: Vec<ConnId> = self
                .conns
                .values()
                .filter(|c| c.topics.contains(&topic) && c.caller != CallerKind::Helper && self.conn_is_current(c))
                .map(|c| c.id)
                .collect();
            for id in ids {
                self.send_line(id, line.clone());
            }
        }
    }

    fn has_subscriber(&self, topic: Topic) -> bool {
        self.conns.values().any(|c| c.topics.contains(&topic) && self.conn_is_current(c))
    }

    /// Call the importer with the data file, the person, the clock and the zone.
    pub(crate) fn with_importer<T>(&mut self, f: impl FnOnce(&mut dyn Importer, &mut ImportEnv<'_>) -> T) -> T {
        let now_ms = self.clock.utc_ms();
        let mut env = ImportEnv {
            store: &mut self.store,
            user: self.user.store_id,
            now_ms,
            zone: &*self.zone,
            data_dir: &self.data_dir,
            sys_id: &self.sys_id,
        };
        f(&mut *self.importer, &mut env)
    }

    /// Run one step of the import. The door is answered between two steps.
    fn step_import(&mut self) -> bool {
        if !self.importer.running() {
            return false;
        }
        let outcome = self.with_importer(|imp, env| imp.step(env));
        self.import_pause = false;
        match outcome {
            StepOutcome::Idle => false,
            StepOutcome::Waiting => {
                self.import_pause = true;
                false
            }
            // One step in each turn: `run_due_one` repeats while work was done (up to 64 times), and 64 steps of about 150 ms would
            // hold the door for 10 seconds. The main loop does not wait while an import runs (it looks at the door
            // with a zero wait), so the next step follows at once.
            StepOutcome::More => false,
            StepOutcome::Done { first_start } => {
                self.log.info("the import of the old Pulse data is done");
                self.after_import(first_start);
                true
            }
            StepOutcome::Failed { first_start, unreadable, disk_full, error } => {
                self.log.error(&format!("the import of the old Pulse data failed: {error}"), None);
                if first_start && unreadable {
                    //: no old folder can be read. The new empty file stays, the failure rows tell the door, and the
                    // service starts as on a PC with no old data. The old folders are not changed.
                    self.log.warning("no old Pulse data could be read; Pulse starts with an empty data file");
                    self.after_import(true);
                } else if first_start {
                    self.first_import_failed = Some((error, disk_full));
                }
                true
            }
        }
    }

    /// The import wrote rules and settings: the first start loads them into the engines and starts the work that waited.
    fn after_import(&mut self, first_start: bool) {
        if !first_start {
            return;
        }
        if let Err(e) = self.store.mark_first_start_done() {
            self.log.error("could not mark the first start as done", Some(&e));
        }
        let m = self.now();
        match rulesdb::load(&self.store, self.user.store_id, &*self.zone) {
            Ok(loaded) => {
                let engines = {
                    let snap = reads::Snap::empty();
                    let ctx = Ctx { now: m, zone: &*self.zone, usage: &snap };
                    let mut e = Engines::new(&loaded.rules, loaded.last_goal_reminder_ms, loaded.categories, Box::new(RandomAlertIds), &ctx);
                    e.limits.restore_more_time(&loaded.more_time);
                    e
                };
                self.user.engines = engines;
                let started = self.with_engines(m, |e, c| e.start(c));
                self.apply_engine_out(started, m);
            }
            Err(e) => self.log.error("could not load the rules after the import", Some(&e)),
        }
        self.suggest_categories(m);
        self.last_caps = self.merged_capabilities();
        self.sync_login_entry();
        self.start_helper_child();
    }

    /// `import.progress` (door E.5): while an import runs, at most once a second; one more event at the end.
    fn pump_import(&mut self, now: u64) -> bool {
        let st = self.importer.state();
        let mut did = false;
        match st.state {
            ImportState::Running => {
                if let Some(p) = st.progress.clone() {
                    let changed = self.import_last.as_ref() != Some(&p);
                    if changed && now >= self.import_sent + 1000 {
                        self.import_sent = now;
                        self.import_last = Some(p.clone());
                        self.import_due = None;
                        self.emit(Topic::ImportProgress, &p);
                        did = true;
                    } else if changed {
                        self.import_due = Some(self.import_sent + 1000);
                    }
                }
            }
            ImportState::Done | ImportState::Failed if self.import_prev == ImportState::Running => {
                let (done, total) = self.import_last.as_ref().map_or((0, 0), |p| (p.done_rows, p.total_rows));
                let phase = if st.state == ImportState::Done { ImportPhase::Done } else { ImportPhase::Failed };
                self.emit(Topic::ImportProgress, &ImportProgress { phase, done_rows: done, total_rows: total });
                self.import_last = None;
                self.import_due = None;
                did = true;
            }
            _ => {}
        }
        if st.state != ImportState::Running {
            self.import_last = None;
            self.import_due = None;
        }
        self.import_prev = st.state;
        did
    }

    // ---- usage.changed -----------------------------------------------------------------------------------------

    /// Send `usage.changed` when a number changed and the last one is at least 5 s old (door E.5). At local midnight
    /// (`midnight`) a new one is sent at once for the new day.
    pub(crate) fn maybe_usage_changed(&mut self, m: Moment, midnight: bool) {
        if !self.has_subscriber(Topic::UsageChanged) {
            return;
        }
        let result = match self.usage_today_at(m) {
            Ok(r) => r,
            Err(e) => {
                self.log.error("could not read today's usage", Some(&e));
                return;
            }
        };
        let mut numbers = serde_json::to_value(&result).unwrap_or(Value::Null);
        if let Some(o) = numbers.as_object_mut() {
            o.remove("as_of");
        }
        let day = result.day.as_str().to_string();
        let new_day = self.usage_sent.as_ref().is_none_or(|s| s.day != day);
        if !new_day && self.usage_sent.as_ref().is_some_and(|s| s.numbers == numbers) {
            return;
        }
        let min = u64::from(USAGE_CHANGED_MIN_INTERVAL_MS);
        if let Some(s) = &self.usage_sent {
            let age = m.mono_ms.saturating_sub(s.mono_ms);
            if !new_day && !midnight && age < min {
                // Too soon: the one timer asks for the moment at which it may go.
                self.usage_due = Some(s.mono_ms + min);
                return;
            }
        }
        self.usage_due = None;
        self.usage_sent = Some(UsageSent { day, numbers, mono_ms: m.mono_ms });
        self.emit(Topic::UsageChanged, &result);
    }

    // ---- start and stop ----------------------------------------------------------------------------------------

    /// The jobs of a new local day: the daily safety copy and retention (data-format 2.5, 5.1).
    fn daily_jobs(&mut self, m: Moment) {
        let when = self.when(m);
        match self.store.daily_safety_copy_if_due(&when) {
            Ok(Some(_)) => self.log.info("made the daily safety copy"),
            Ok(None) => {}
            Err(e) => self.log.error("could not make the daily safety copy", Some(&e)),
        }
        match self.store.retention_due(self.user.store_id, when.today) {
            Ok(true) => match self.store.run_retention(&when) {
                Ok(r) => {
                    for rr in &r.open_rows_deleted {
                        self.user.persist.rows_deleted(std::slice::from_ref(rr));
                    }
                    if r.rows_deleted > 0 {
                        self.log.info(&format!("retention removed {} rows", r.rows_deleted));
                    }
                }
                Err(e) => self.log.error("retention failed", Some(&e)),
            },
            Ok(false) => {}
            Err(e) => self.log.error("could not check retention", Some(&e)),
        }
    }

    /// Stop: tell the subscribers, close the rows, close the data file (a clean stop, data-format 4.3).
    pub(crate) fn shutdown(&mut self, reason: StopReason) {
        if self.state == ServiceState::Stopping {
            return;
        }
        self.state = ServiceState::Stopping;
        if let Some(b) = self.bridge.take() {
            b.stop();
        }
        // Each user: tell the subscribers of that user, close the rows (the files are of the PC and close once, below).
        self.for_each_user(|b| {
            let m = b.now();
            b.emit(Topic::ServiceStopping, &ServiceStopping { reason, in_ms: 500 });
            b.flush_events();
            if b.user.counting_on {
                let out = b.user.core.step(Input::Stop(m));
                b.apply_core_out(out, m);
                b.stop_web(m);
                b.user.counting_on = false;
            }
            let out = b.with_engines(m, |e, c| e.stop(c));
            b.apply_engine_out(out, m);
        });
        for id in self.conns.keys().copied().collect::<Vec<_>>() {
            self.close_after_flush(id);
        }
        // The pipe of a connection closes when the last holder lets go, and a client sees the end of the stream only then.
        // The brain holds one end of each connection: wait (1 s at most) until the writers have sent the lines that waited,
        // then let go, so that the helper reads the end of the stream and ends by itself.
        let end = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while std::time::Instant::now() < end
            && self.conns.values().any(|c| !matches!(c.out.try_send(Vec::new()), Err(TrySendError::Disconnected(_))))
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        self.conns.clear();
        // The helper children (user mode starts them; system mode does not).
        let mut children: Vec<Child> = Vec::new();
        self.for_each_user(|b| children.extend(b.helper_child.take()));
        for mut child in children {
            // The helper is our child. The door closes after the lines that wait, and the helper ends by itself with exit
            // code 0. Wait a little for that; kill it only when it does not end (a killed process has exit code 1).
            let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while matches!(child.try_wait(), Ok(None)) && std::time::Instant::now() < end {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            if matches!(child.try_wait(), Ok(None)) {
                self.log.warning("the helper did not end after the door closed; it is killed");
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        self.log.info("service stopped");
    }

    /// `Store::close` needs the store by value, so the brain takes it out when the thread ends.
    pub fn close_store(self) {
        let Brain { store, log, .. } = self;
        if let Err(e) = store.close() {
            log.error("could not close the data file cleanly", Some(&e));
        }
    }
}
