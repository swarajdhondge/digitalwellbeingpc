//! The users of the brain (system mode).
//!
//! In user mode the service has one user and the brain has one set of state for that user. In system mode one service serves
//! every user of the PC through the one door, and each user needs a set of state of their own: the counting core, the rule
//! engines, the helpers, the start tokens, the confirm requests, the events and the timers. A user never sees the state of
//! another user (door A, door C: "every read call is bound to the user of the caller").
//!
//! The brain is one thread and holds the state of ONE user in its fields (`user`, `helpers`, `tokens` and so on): all the code
//! of the service reads and writes those fields. The state of the other users waits in `parked`. A message of a connection
//! first brings the state of the user of that connection into the fields (`switch_to`), by swapping the two sets of fields.
//! So no call can reach the data of another user: the user comes from the connection (read from the socket or the pipe), never
//! from the message, and the code that answers sees only the fields of that user. In user mode there is one set and nothing
//! is ever swapped.

use super::*;
use pulse_core::time::local_day;

/// All the state of one user that is not shared with the other users of the PC.
pub(crate) struct Slot {
    pub user: User,
    pub helpers: BTreeMap<String, HelperLink>,
    pub missing: BTreeMap<String, (Stamp, u64)>,
    pub active_session: Option<String>,
    pub p2_from: Option<u64>,
    pub p2_born: u64,
    pub tokens: Vec<StartToken>,
    pub health: HealthBoard,
    pub confirms: Vec<ConfirmEntry>,
    pub outbox: Vec<(Topic, Value)>,
    pub last_caps: Vec<CapabilityEntry>,
    pub usage_sent: Option<UsageSent>,
    pub usage_due: Option<u64>,
    pub last_day: i64,
    pub weekly_last: Option<i64>,
    pub weekly_loaded: bool,
    pub weekly_due: Option<u64>,
    pub helper_child: Option<Child>,
    pub helper_watch_due: Option<u64>,
    pub helper_restart_due: Option<u64>,
    pub helper_started_mono: u64,
    pub helper_quick_ends: u32,
    pub pending_ready: Option<String>,
    pub tray_last: Option<TrayShown>,
    pub want_safety: bool,
    pub want_sound: bool,
    pub sound_due: Option<u64>,
    pub own_sys: (i64, String),
    pub sys_id: String,
    /// The language tag that the helper of this user's session told in `helper.hello` (door E.6). Empty: none was told.
    pub session_language: String,
}

macro_rules! swap_fields {
    ($a:expr, $b:expr; $($f:ident),* $(,)?) => { $( std::mem::swap(&mut $a.$f, &mut $b.$f); )* };
}

impl Slot {
    /// The state of a user who has just come: nothing counted, nothing waiting.
    pub(crate) fn new(user: User, own: &Identity, last_day: i64, last_caps: Vec<CapabilityEntry>) -> Slot {
        Slot {
            user,
            helpers: BTreeMap::new(),
            missing: BTreeMap::new(),
            active_session: None,
            p2_from: None,
            p2_born: 0,
            tokens: Vec::new(),
            health: HealthBoard::new(),
            confirms: Vec::new(),
            outbox: Vec::new(),
            last_caps,
            usage_sent: None,
            usage_due: None,
            last_day,
            weekly_last: None,
            weekly_loaded: false,
            weekly_due: None,
            helper_child: None,
            helper_watch_due: None,
            helper_restart_due: None,
            helper_started_mono: 0,
            helper_quick_ends: 0,
            pending_ready: None,
            tray_last: None,
            want_safety: false,
            want_sound: false,
            sound_due: None,
            own_sys: (own.sys_kind, own.sys_id.clone()),
            sys_id: own.sys_id.clone(),
            session_language: String::new(),
        }
    }
}

impl Brain {
    /// Swap the state of the user in the fields with the state in `s`.
    fn swap_slot(&mut self, s: &mut Slot) {
        swap_fields!(self, s;
            user, helpers, missing, active_session, p2_from, p2_born, tokens, health, confirms, outbox, last_caps, usage_sent, usage_due, last_day,
            weekly_last, weekly_loaded, weekly_due, helper_child, helper_watch_due, helper_restart_due, helper_started_mono,
            helper_quick_ends, pending_ready, tray_last, want_safety, want_sound, sound_due, own_sys, sys_id, session_language);
    }

    /// The system ids of all users that the brain holds, the current one first.
    pub(crate) fn user_keys(&self) -> Vec<String> {
        let mut v = vec![self.sys_id.clone()];
        v.extend(self.parked.keys().cloned());
        v
    }

    pub(crate) fn has_user(&self, sys_id: &str) -> bool {
        self.sys_id == sys_id || self.parked.contains_key(sys_id)
    }

    /// Bring the state of this user into the fields. Nothing happens when it is there already, or when the user is not known.
    pub(crate) fn switch_to(&mut self, sys_id: &str) {
        if self.sys_id == sys_id {
            return;
        }
        let Some(mut next) = self.parked.remove(sys_id) else { return };
        self.swap_slot(&mut next);
        // `next` holds the state of the user that was current: park it under its own name.
        let key = next.sys_id.clone();
        self.parked.insert(key, next);
    }

    /// The system id of the user of a connection (read from the socket or the pipe, door C).
    pub(crate) fn owner_of(&self, conn: ConnId) -> Option<String> {
        self.conns.get(&conn).map(|c| c.identity.sys_id.clone())
    }

    /// Is this connection one of the current user?
    pub(crate) fn conn_is_current(&self, c: &Conn) -> bool {
        c.identity.sys_id == self.sys_id
    }

    /// Make the state of a user who comes for the first time: find or make the person in the data file (the system id is the
    /// key, door C), load the rules, start the engines. The new user is the current user afterwards.
    pub(crate) fn add_user(&mut self, who: &Identity) -> Result<(), String> {
        if self.has_user(&who.sys_id) {
            return Ok(());
        }
        let now = self.clock.utc_ms();
        let uref = self.store.user_for_system(who.sys_kind, &who.sys_id, now).map_err(|e| e.to_string())?;
        let user_id = UserId::new(&uref.uuid_text())?;
        let loaded = rulesdb::load(&self.store, uref.id, &*self.zone).map_err(|e| e.to_string())?;
        let moment = Moment { mono_ms: self.clock.mono_ms(), utc_ms: now, offset_min: self.zone.offset_min(now) };
        let snap = reads::Snap::empty();
        let ctx = Ctx { now: moment, zone: &*self.zone, usage: &snap };
        let mut engines = Engines::new(&loaded.rules, loaded.last_goal_reminder_ms, loaded.categories, Box::new(RandomAlertIds), &ctx);
        let started = engines.start(&ctx);
        let user = User {
            id: user_id,
            store_id: uref.id,
            core: Core::new(),
            counting_on: false,
            engines,
            keeper: pulse_core::rules::keeper::Keeper::new(),
            bedtime: pulse_core::rules::keeper::BedtimeKeeper::new(),
                recognizer: pulse_core::rules::keeper::Recognizer::new(),
            persist: Persist::new(),
            wake_core: None,
            web: pulse_core::websites::WebCore::new(),
            wake_web: None,
            wake_engines: None,
            session_state: SessionState::Active,
            family: family::Lock::default(),
        };
        let mut slot = Slot::new(user, who, local_day(now, moment.offset_min), Vec::new());
        slot.p2_born = moment.mono_ms;
        self.parked.insert(who.sys_id.clone(), slot);
        self.switch_to(&who.sys_id);
        self.load_family();
        self.apply_engine_out(started, moment);
        self.daily_jobs(moment);
        self.suggest_categories(moment);
        self.last_caps = self.merged_capabilities();
        self.log.info("a new user of this PC came to the door");
        Ok(())
    }

    /// Do the work of `f` for each user in turn, with the state of that user in the fields. The user that was current stays
    /// current afterwards.
    pub(crate) fn for_each_user(&mut self, mut f: impl FnMut(&mut Brain)) {
        let back = self.sys_id.clone();
        for key in self.user_keys() {
            self.switch_to(&key);
            f(self);
        }
        self.switch_to(&back);
    }
}
