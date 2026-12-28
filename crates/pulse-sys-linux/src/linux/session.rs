//! Session events (spec 2.4) from the system bus and the session bus, and from the kernel.
//!
//! Sources, each on its own thread that waits for the bus (nothing is polled):
//! - logind `PrepareForSleep` and `PrepareForShutdown` (the manager), `Lock` and `Unlock` of this session, and
//!   `SessionRemoved` for this session;
//! - the screen saver `ActiveChanged` on the session bus (`org.freedesktop.ScreenSaver` for KDE, `org.gnome.ScreenSaver`
//!   for GNOME): logind alone is not reliable for locks;
//! - `org.freedesktop.timedate1` `PropertiesChanged` for the time zone;
//! - the kernel's clock-set notice (`clockset.rs`).
//!
//! Each thread reads both clocks at the moment the system tells it (rule 2).

use super::clock;
use super::clockset::{self, ClockWatch};
use super::queue::Shared;
use crate::session_rules::{self, LockTracker};
use pulse_sys::{SessionKind, SysEventKind};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::message::Type as MsgType;
use zbus::zvariant::{OwnedObjectPath, OwnedValue};
use zbus::{MatchRule, Message};

const LOGIND: &str = "org.freedesktop.login1";
const LOGIND_PATH: &str = "/org/freedesktop/login1";
const LOGIND_MANAGER: &str = "org.freedesktop.login1.Manager";
/// The environment variable of the test aid above.
pub const SESSION_ID_OVERRIDE: &str = "PULSE_LOGIND_SESSION_ID";
const LOGIND_SESSION: &str = "org.freedesktop.login1.Session";

pub struct SessionWatch {
    threads: Vec<JoinHandle<()>>,
}

fn rule(path: Option<&str>, iface: &str, member: &str) -> Result<MatchRule<'static>, zbus::Error> {
    let mut b = MatchRule::builder().msg_type(MsgType::Signal).interface(iface.to_owned())?.member(member.to_owned())?;
    if let Some(p) = path {
        b = b.path(p.to_owned())?;
    }
    Ok(b.build())
}

/// A thread that reads the signals of one rule and gives each message to `f`.
fn listen<F>(name: &str, conn: &Connection, rule: MatchRule<'static>, shared: Arc<Shared>, mut f: F) -> Result<JoinHandle<()>, String>
where
    F: FnMut(&Message) -> Option<SessionKind> + Send + 'static,
{
    let iter = MessageIterator::for_match_rule(rule, conn, None).map_err(|e| format!("{name}: could not listen: {e}"))?;
    let label = name.to_string();
    std::thread::Builder::new()
        .name(format!("pulse-{label}"))
        .spawn(move || {
            for msg in iter {
                if shared.stopping() {
                    return;
                }
                match msg {
                    Ok(m) => {
                        if let Some(kind) = f(&m) {
                            shared.push_now(SysEventKind::Session(kind));
                        }
                    }
                    Err(e) => {
                        eprintln!("pulse-sys-linux: {label}: the bus stream failed: {e}");
                        return;
                    }
                }
            }
        })
        .map_err(|e| format!("{name}: the thread did not start: {e}"))
}

/// The object path of the session of this process in logind. The id of the session comes from `GetSessionByPID`, then
/// from `XDG_SESSION_ID`.
fn own_session(system: &Connection) -> Option<(String, String)> {
    // A test aid for the test machines (the test script): a check that runs outside the desktop session names the
    // session to watch. The product never sets it.
    if let Ok(id) = std::env::var(SESSION_ID_OVERRIDE) {
        let manager = Proxy::new(system, LOGIND, LOGIND_PATH, LOGIND_MANAGER).ok()?;
        let path: OwnedObjectPath = manager.call("GetSession", &(id.as_str(),)).ok()?;
        return Some((path.to_string(), id));
    }
    let manager = Proxy::new(system, LOGIND, LOGIND_PATH, LOGIND_MANAGER).ok()?;
    let path: Option<OwnedObjectPath> = manager.call("GetSessionByPID", &(std::process::id(),)).ok();
    let path = match path {
        Some(p) => p,
        None => {
            let id = std::env::var("XDG_SESSION_ID").ok()?;
            manager.call("GetSession", &(id.as_str(),)).ok()?
        }
    };
    let path = path.to_string();
    // The path is `/org/freedesktop/login1/session/_3`: `_3` is the escaped id `3`.
    let id = path.rsplit('/').next().map(unescape_path_id).unwrap_or_default();
    Some((path, id))
}

/// logind writes an id in a path with `_xx` for each byte that is not a letter or a digit (`_3` is `3`: a digit at
/// the start is escaped too).
pub fn unescape_path_id(escaped: &str) -> String {
    let b = escaped.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'_' {
            if let Some(v) = escaped.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl SessionWatch {
    /// Start the threads. `Err` names what failed; the part lowers `session_events` then.
    pub fn start(shared: Arc<Shared>) -> Result<SessionWatch, String> {
        let system = Connection::system().map_err(|e| format!("the system bus is not there: {e}"))?;
        let mut threads = Vec::new();
        let tracker = Arc::new(Mutex::new(LockTracker::new()));

        // Sleep and shutdown (the manager).
        threads.push(listen(
            "sleep",
            &system,
            rule(Some(LOGIND_PATH), LOGIND_MANAGER, "PrepareForSleep")
                .map_err(|e| format!("rule PrepareForSleep: {e}"))?,
            shared.clone(),
            |m| m.body().deserialize::<bool>().ok().map(session_rules::sleep_event),
        )?);
        threads.push(listen(
            "shutdown",
            &system,
            rule(Some(LOGIND_PATH), LOGIND_MANAGER, "PrepareForShutdown")
                .map_err(|e| format!("rule PrepareForShutdown: {e}"))?,
            shared.clone(),
            |m| m.body().deserialize::<bool>().ok().and_then(session_rules::shutdown_event),
        )?);

        // This session: lock, unlock, removed.
        let (session_path, session_id) = match own_session(&system) {
            Some(v) => v,
            None => {
                eprintln!("pulse-sys-linux: logind has no session for this process: lock events come from the screen saver only");
                (String::new(), String::new())
            }
        };
        if !session_path.is_empty() {
            let t = tracker.clone();
            threads.push(listen(
                "lock",
                &system,
                rule(Some(&session_path), LOGIND_SESSION, "Lock").map_err(|e| format!("rule Lock: {e}"))?,
                shared.clone(),
                move |_| t.lock().unwrap_or_else(|e| e.into_inner()).set_locked(true),
            )?);
            let t = tracker.clone();
            threads.push(listen(
                "unlock",
                &system,
                rule(Some(&session_path), LOGIND_SESSION, "Unlock").map_err(|e| format!("rule Unlock: {e}"))?,
                shared.clone(),
                move |_| t.lock().unwrap_or_else(|e| e.into_inner()).set_locked(false),
            )?);
            let own = session_id.clone();
            threads.push(listen(
                "removed",
                &system,
                rule(Some(LOGIND_PATH), LOGIND_MANAGER, "SessionRemoved").map_err(|e| format!("rule SessionRemoved: {e}"))?,
                shared.clone(),
                move |m| {
                    let (id, _path): (String, OwnedObjectPath) = m.body().deserialize().ok()?;
                    session_rules::session_removed_event(&id, &own)
                },
            )?);
        }

        // The time zone, from timedate1.
        threads.push(listen(
            "zone",
            &system,
            rule(Some("/org/freedesktop/timedate1"), "org.freedesktop.DBus.Properties", "PropertiesChanged")
                .map_err(|e| format!("rule PropertiesChanged: {e}"))?,
            shared.clone(),
            |m| {
                let (iface, changed, _): (String, HashMap<String, OwnedValue>, Vec<String>) = m.body().deserialize().ok()?;
                let kind = session_rules::zone_event(&iface, &changed)?;
                // `localtime_r` keeps the zone it read first; the next `offset_min_at` reads it again.
                let _ = clock::offset_min_at(0);
                Some(kind)
            },
        )?);

        // The screen saver, on the session bus. A missing session bus only costs the second source of the lock.
        match Connection::session() {
            Ok(session) => {
                for iface in ["org.freedesktop.ScreenSaver", "org.gnome.ScreenSaver"] {
                    let t = tracker.clone();
                    match rule(None, iface, "ActiveChanged").map_err(|e| e.to_string()).and_then(|r| {
                        listen(
                            "screensaver",
                            &session,
                            r,
                            shared.clone(),
                            move |m| {
                                let active = m.body().deserialize::<bool>().ok()?;
                                t.lock().unwrap_or_else(|e| e.into_inner()).set_locked(active)
                            },
                        )
                    }) {
                        Ok(h) => threads.push(h),
                        Err(e) => eprintln!("pulse-sys-linux: screen saver {iface}: {e}"),
                    }
                }
            }
            Err(e) => eprintln!("pulse-sys-linux: no session bus, so no screen saver lock events: {e}"),
        }

        // The clock set by someone: the kernel tells us.
        let clock_watch = ClockWatch::new().map_err(|e| format!("the clock watch did not start: {e}"))?;
        let s = shared.clone();
        threads.push(
            std::thread::Builder::new()
                .name("pulse-clockset".into())
                .spawn(move || {
                    let mut last = clockset::offset_now();
                    while !s.stopping() {
                        match clock_watch.wait(500) {
                            Ok(true) => {
                                let now = clockset::offset_now();
                                let delta = session_rules::clock_delta_ms(last, now);
                                last = now;
                                s.push_now(SysEventKind::Session(SessionKind::ClockChanged { delta_ms: Some(delta) }));
                            }
                            Ok(false) => {}
                            Err(e) => {
                                eprintln!("pulse-sys-linux: the clock watch failed: {e}");
                                return;
                            }
                        }
                    }
                })
                .map_err(|e| format!("the clock thread did not start: {e}"))?,
        );

        Ok(SessionWatch { threads })
    }

    /// Wait for the threads that can stop (the clock thread). The bus threads end with the process.
    pub fn stop(self) {
        for t in self.threads {
            if t.thread().name() == Some("pulse-clockset") {
                let _ = t.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logind_path_ids() {
        assert_eq!(unescape_path_id("_33"), "3");
        assert_eq!(unescape_path_id("_312"), "12");
        assert_eq!(unescape_path_id("c2"), "c2");
    }
}
