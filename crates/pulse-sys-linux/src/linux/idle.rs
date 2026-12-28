//! Idle on GNOME (spec 2.3) through Mutter's idle monitor on the session bus: `AddIdleWatch` gives one notice when the
//! user has been idle for a time (and again after each new idle period), `AddUserActiveWatch` gives one notice when
//! input returns, and `GetIdletime` gives the counter. No add-on is needed. The rules of which notice goes out are in
//! `crate::idle_rules` (no system call there).

use super::clock;
use super::queue::Shared;
use crate::idle_rules::IdleTracker;
use pulse_sys::{EventTimes, SysEvent, SysEventKind};
use pulse_types::model::Stamp;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::message::Type as MsgType;
use zbus::MatchRule;

const NAME: &str = "org.gnome.Mutter.IdleMonitor";
const PATH: &str = "/org/gnome/Mutter/IdleMonitor/Core";

struct State {
    tracker: IdleTracker,
    /// watch id -> threshold in seconds
    idle_ids: HashMap<u32, u32>,
    active_id: Option<u32>,
}

pub struct IdleWatch {
    conn: Connection,
    shared: Arc<Shared>,
    state: Arc<Mutex<State>>,
}

fn proxy(conn: &Connection) -> Result<Proxy<'static>, String> {
    Proxy::new(conn, NAME, PATH, NAME).map_err(|e| format!("the idle monitor proxy: {e}"))
}

/// The times of a moment `ago_ms` back (a threshold that was passed before the notice could be sent).
fn times_ago(ago_ms: u64) -> EventTimes {
    let now = clock::times_now();
    EventTimes {
        wall: Stamp { utc_ms: now.wall.utc_ms - ago_ms as i64, offset_min: now.wall.offset_min },
        mono_ms: now.mono_ms.saturating_sub(ago_ms),
    }
}

/// Add the watch for the return of input, if a notice is out and none is waiting.
fn ensure_active_watch(conn: &Connection, st: &mut State) {
    if !st.tracker.away() || st.active_id.is_some() {
        return;
    }
    match proxy(conn).and_then(|p| p.call::<_, _, u32>("AddUserActiveWatch", &()).map_err(|e| e.to_string())) {
        Ok(id) => st.active_id = Some(id),
        Err(e) => eprintln!("pulse-sys-linux: the watch for the return of input failed: {e}"),
    }
}

impl IdleWatch {
    /// Connect and listen. `Err` when the session has no Mutter idle monitor (not GNOME, or no session bus).
    pub fn start(shared: Arc<Shared>) -> Result<IdleWatch, String> {
        let conn = Connection::session().map_err(|e| format!("the session bus is not there: {e}"))?;
        // The counter is the proof that the monitor answers.
        proxy(&conn)?.call::<_, _, u64>("GetIdletime", &()).map_err(|e| format!("the idle monitor does not answer: {e}"))?;
        let state = Arc::new(Mutex::new(State { tracker: IdleTracker::new(), idle_ids: HashMap::new(), active_id: None }));
        let rule = MatchRule::builder()
            .msg_type(MsgType::Signal)
            .interface(NAME.to_owned())
            .and_then(|b| b.member("WatchFired".to_owned()))
            .map(|b| b.build())
            .map_err(|e| format!("idle rule: {e}"))?;
        let iter = MessageIterator::for_match_rule(rule, &conn, None).map_err(|e| format!("listen for idle watches: {e}"))?;
        let (c, s, sh) = (conn.clone(), state.clone(), shared.clone());
        std::thread::Builder::new()
            .name("pulse-idle".into())
            .spawn(move || {
                for msg in iter {
                    if sh.stopping() {
                        return;
                    }
                    let Ok(m) = msg else {
                        eprintln!("pulse-sys-linux: the idle watch stream failed");
                        return;
                    };
                    let Ok((id,)) = m.body().deserialize::<(u32,)>() else { continue };
                    let mut st = s.lock().unwrap_or_else(|e| e.into_inner());
                    if st.active_id == Some(id) {
                        st.active_id = None;
                        if st.tracker.returned() {
                            sh.push_now(SysEventKind::InputReturned);
                        }
                    } else if let Some(seconds) = st.idle_ids.get(&id).copied() {
                        if st.tracker.passed(seconds) {
                            sh.push_now(SysEventKind::IdleThresholdPassed { seconds });
                        }
                        ensure_active_watch(&c, &mut st);
                    }
                }
            })
            .map_err(|e| format!("the idle thread did not start: {e}"))?;
        Ok(IdleWatch { conn, shared, state })
    }

    /// Replace the thresholds: remove the old watches, add the new ones, and give the notice of each threshold that is
    /// passed already.
    pub fn set_thresholds(&self, seconds: &[u32]) -> Result<(), String> {
        let p = proxy(&self.conn)?;
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for id in st.idle_ids.keys() {
            if let Err(e) = p.call::<_, _, ()>("RemoveWatch", &(*id,)) {
                eprintln!("pulse-sys-linux: could not remove idle watch {id}: {e}");
            }
        }
        st.idle_ids.clear();
        st.tracker.set(seconds);
        let wanted: Vec<u32> = st.tracker.thresholds().to_vec();
        for s in wanted {
            let id: u32 = p
                .call("AddIdleWatch", &(u64::from(s) * 1000,))
                .map_err(|e| format!("the idle monitor refused a watch of {s} s: {e}"))?;
            st.idle_ids.insert(id, s);
        }
        let idle_ms: u64 = p.call("GetIdletime", &()).map_err(|e| format!("the idle counter failed: {e}"))?;
        let idle_s = u32::try_from(idle_ms / 1000).unwrap_or(u32::MAX);
        for s in st.tracker.catch_up(idle_s) {
            let ago = idle_ms.saturating_sub(u64::from(s) * 1000);
            self.shared.push(SysEvent { at: times_ago(ago), kind: SysEventKind::IdleThresholdPassed { seconds: s } });
        }
        ensure_active_watch(&self.conn, &mut st);
        Ok(())
    }

    /// Seconds since the last input.
    pub fn idle_seconds(&self) -> Result<u32, String> {
        let ms: u64 = proxy(&self.conn)?.call("GetIdletime", &()).map_err(|e| format!("the idle counter failed: {e}"))?;
        Ok(u32::try_from(ms / 1000).unwrap_or(u32::MAX))
    }
}
