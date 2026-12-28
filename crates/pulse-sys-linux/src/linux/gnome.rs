//! The GNOME add-on side: the front app, the full-screen state and minimize, through the Pulse add-on
//! (`linux/gnome-extension/`) on the session bus. The session bus belongs to one user, so only this user's programs
//! reach the add-on, and the add-on is not a caller of the door.
//!
//! The add-on is on or off while the helper runs (the person switches it on in the Extensions app). Two threads wait:
//! one for `FocusChanged`, one for the owner of the add-on's bus name. When the owner appears or goes, the capability
//! list changes (`caps::apply_addon`) and the helper sends it again as `CapabilitiesChanged`.
//!
//! The events carry the desktop file id and the full-screen flag only. No window title is read or sent.

use super::queue::Shared;
use crate::caps::{self, ADDON_OFF_REASON};
use crate::names::NameFinder;
use pulse_sys::{CapabilityList, FrontApp, SysError, SysEventKind, Timed, QUERY_TIMEOUT_MS};
use pulse_types::helper::{CommandOutcome, DoMinimizeApp};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::message::Type as MsgType;
use zbus::MatchRule;

const ADDON: &str = "dev.pulse.Addon";
const PATH: &str = "/dev/pulse/Addon";

pub struct Addon {
    conn: Connection,
    shared: Arc<Shared>,
    names: Arc<NameFinder>,
    present: Arc<AtomicBool>,
}

/// Run a bus call on its own thread and wait at most `QUERY_TIMEOUT_MS` (a stuck shell must not hang the helper).
fn within_timeout<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, SysError> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("pulse-query".into())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .map_err(|e| SysError::Failed(format!("the query thread did not start: {e}")))?;
    match rx.recv_timeout(Duration::from_millis(QUERY_TIMEOUT_MS)) {
        Ok(r) => r.map_err(SysError::Failed),
        Err(_) => Err(SysError::Timeout),
    }
}

fn addon_proxy(conn: &Connection) -> Result<Proxy<'static>, String> {
    Proxy::new(conn, ADDON, PATH, ADDON).map_err(|e| format!("the add-on proxy: {e}"))
}

fn signal_rule(interface: &str, member: &str) -> Result<MatchRule<'static>, zbus::Error> {
    Ok(MatchRule::builder().msg_type(MsgType::Signal).interface(interface.to_owned())?.member(member.to_owned())?.build())
}

/// Set the add-on state in the shared list and tell the helper when it changed.
fn set_present(caps: &Mutex<CapabilityList>, shared: &Shared, present: &AtomicBool, on: bool) {
    present.store(on, Ordering::Relaxed);
    let mut list = caps.lock().unwrap_or_else(|e| e.into_inner());
    let before = list.clone();
    caps::apply_addon(&mut list, on);
    if *list != before {
        shared.push_now(SysEventKind::CapabilitiesChanged(list.clone()));
    }
}

impl Addon {
    /// Listen for the add-on. `Err` when there is no session bus. A missing add-on is not an error: the list says
    /// `limited` until it appears.
    pub fn start(shared: Arc<Shared>, caps: Arc<Mutex<CapabilityList>>, names: Arc<NameFinder>) -> Result<Addon, String> {
        let conn = Connection::session().map_err(|e| format!("the session bus is not there: {e}"))?;
        let present = Arc::new(AtomicBool::new(false));

        // Both rules are set before the first look, so that no change is missed in between.
        let focus_rule = signal_rule(ADDON, "FocusChanged").map_err(|e| format!("add-on rule: {e}"))?;
        let focus_iter =
            MessageIterator::for_match_rule(focus_rule, &conn, None).map_err(|e| format!("listen for the add-on: {e}"))?;
        let owner_rule = signal_rule("org.freedesktop.DBus", "NameOwnerChanged").map_err(|e| format!("owner rule: {e}"))?;
        let owner_iter =
            MessageIterator::for_match_rule(owner_rule, &conn, None).map_err(|e| format!("listen for the add-on name: {e}"))?;

        let (sh, nm) = (shared.clone(), names.clone());
        std::thread::Builder::new()
            .name("pulse-addon-focus".into())
            .spawn(move || {
                for msg in focus_iter {
                    if sh.stopping() {
                        return;
                    }
                    let Ok(m) = msg else {
                        eprintln!("pulse-sys-linux: the add-on stream failed");
                        return;
                    };
                    // unix_ms of the add-on is not used: both clocks are read when the signal arrives (rule 2).
                    let Ok((id, fullscreen, _ms)) = m.body().deserialize::<(String, bool, i64)>() else { continue };
                    sh.push_now(SysEventKind::FrontAppChanged(nm.front_app(&id, fullscreen)));
                }
            })
            .map_err(|e| format!("the add-on thread did not start: {e}"))?;

        let (sh, nm, c, cp, pr) = (shared.clone(), names.clone(), conn.clone(), caps.clone(), present.clone());
        std::thread::Builder::new()
            .name("pulse-addon-owner".into())
            .spawn(move || {
                for msg in owner_iter {
                    if sh.stopping() {
                        return;
                    }
                    let Ok(m) = msg else {
                        eprintln!("pulse-sys-linux: the add-on name stream failed");
                        return;
                    };
                    let Ok((name, _old, new)) = m.body().deserialize::<(String, String, String)>() else { continue };
                    if name != ADDON {
                        continue;
                    }
                    set_present(&cp, &sh, &pr, !new.is_empty());
                    if !new.is_empty() {
                        push_front_now(&c, &sh, &nm);
                    }
                }
            })
            .map_err(|e| format!("the add-on name thread did not start: {e}"))?;

        let on = Proxy::new(&conn, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus")
            .and_then(|p| p.call::<_, _, bool>("NameHasOwner", &(ADDON,)))
            .map_err(|e| format!("the bus did not answer: {e}"))?;
        set_present(&caps, &shared, &present, on);
        let addon = Addon { conn, shared, names, present };
        if on {
            push_front_now(&addon.conn, &addon.shared, &addon.names);
        }
        Ok(addon)
    }

    pub fn present(&self) -> bool {
        self.present.load(Ordering::Relaxed)
    }

    /// The front app now (spec 2.2): the method `Focused` of the add-on.
    pub fn front_now(&self) -> Result<Timed<FrontApp>, SysError> {
        if !self.present() {
            return Err(SysError::Failed(ADDON_OFF_REASON.to_string()));
        }
        let conn = self.conn.clone();
        let (id, fullscreen) = within_timeout(move || read_focused(&conn))?;
        Ok(Timed { at: super::clock::times_now(), value: self.names.front_app(&id, fullscreen) })
    }

    /// Minimize every window of the app. The call returns at once; the result is a `CommandResult` event.
    pub fn minimize(&self, c: DoMinimizeApp) -> Result<(), SysError> {
        if !self.present() {
            self.shared.push_now(SysEventKind::CommandResult {
                command_id: c.command_id,
                outcome: CommandOutcome::Failed,
                detail: ADDON_OFF_REASON.to_string(),
            });
            return Err(SysError::Failed(ADDON_OFF_REASON.to_string()));
        }
        let (conn, shared) = (self.conn.clone(), self.shared.clone());
        let key = c.app.as_str().to_string();
        std::thread::Builder::new()
            .name("pulse-minimize".into())
            .spawn(move || {
                let r = addon_proxy(&conn).and_then(|p| p.call::<_, _, bool>("Minimize", &(key.as_str(),)).map_err(|e| e.to_string()));
                let (outcome, detail) = match r {
                    Ok(true) => (CommandOutcome::Done, String::new()),
                    Ok(false) => (CommandOutcome::Failed, "the app has no window to minimize".to_string()),
                    Err(e) => (CommandOutcome::Failed, format!("the add-on did not minimize the app: {e}")),
                };
                shared.push_now(SysEventKind::CommandResult { command_id: c.command_id, outcome, detail });
            })
            .map_err(|e| SysError::Failed(format!("the minimize thread did not start: {e}")))?;
        Ok(())
    }
}

fn read_focused(conn: &Connection) -> Result<(String, bool), String> {
    let (id, fullscreen, _ms): (String, bool, i64) =
        addon_proxy(conn)?.call("Focused", &()).map_err(|e| format!("the add-on did not answer: {e}"))?;
    Ok((id, fullscreen))
}

/// One event for the app in front when the add-on appears, so the core does not wait for the next switch.
fn push_front_now(conn: &Connection, shared: &Shared, names: &NameFinder) {
    match read_focused(conn) {
        Ok((id, fullscreen)) => shared.push_now(SysEventKind::FrontAppChanged(names.front_app(&id, fullscreen))),
        Err(e) => eprintln!("pulse-sys-linux: the first front app of the add-on could not be read: {e}"),
    }
}
