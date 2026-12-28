//! The KDE side: the front app, the full-screen state, "front app now" and minimize, through a small KWin
//! script (`linux/kwin-script/`). A KWin script can call a D-Bus method but cannot serve one or send a signal. So the
//! helper owns the bus name `dev.pulse.Kwin` on the session bus, and the scripts call it:
//!
//! - `pulse-focus.js` stays loaded and calls `Report` on each change of the front app or its full-screen state.
//! - `pulse-query.js` and `pulse-minimize.js` run once on request and call `Answer` and `Minimized`.
//!
//! Install: none. The helper writes the scripts into `$XDG_RUNTIME_DIR/pulse-kwin/` (a folder of this user, in memory) and
//! loads them with `org.kde.kwin.Scripting` at each start, and again when KWin restarts. Nothing is left in the user's
//! folders, and no setting of KWin changes. The session bus belongs to one user, so only this user's programs reach the
//! name; the helper is not a door caller. The events carry the app id and the full-screen flag only (no window title).
//!
//! Plasma 5.27 and Plasma 6 differ in two places: the object path of a loaded script (`/<id>` and `/Scripting/Script<id>`,
//! both are tried) and the names inside the scripts (they test which one exists).

use super::queue::Shared;
use crate::caps::{self, KDE_SCRIPT_OFF_REASON};
use crate::names::NameFinder;
use pulse_sys::{CapabilityList, FrontApp, SysError, SysEvent, SysEventKind, Timed, QUERY_TIMEOUT_MS};
use pulse_types::helper::{CommandOutcome, DoMinimizeApp};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::message::Type as MsgType;
use zbus::MatchRule;

const BUS_NAME: &str = "dev.pulse.Kwin";
const BUS_PATH: &str = "/dev/pulse/Kwin";
const FOCUS_JS: &str = include_str!("../../../../linux/kwin-script/pulse-focus.js");
const QUERY_JS: &str = include_str!("../../../../linux/kwin-script/pulse-query.js");
const MINIMIZE_JS: &str = include_str!("../../../../linux/kwin-script/pulse-minimize.js");
const FOCUS_NAME: &str = "pulse-kde-focus";
const QUERY_NAME: &str = "pulse-kde-query";
const MINIMIZE_NAME: &str = "pulse-kde-minimize";
/// KWin reports "no active window" for a moment between the old window and the new one. A "none" is held back this long
/// and dropped when an app follows (measured in the test machine of: the gap is about 0.2 ms).
const NONE_HOLD_MS: u64 = 150;

type Answer = (String, bool);

/// What the scripts say, and where the answers of the one-shot scripts go. One request at a time (`busy`).
struct Inbox {
    answer: Mutex<Option<Sender<Answer>>>,
    minimized: Mutex<Option<Sender<(String, u32)>>>,
}

/// The object that the scripts call.
struct Service {
    shared: Arc<Shared>,
    names: Arc<NameFinder>,
    inbox: Arc<Inbox>,
    /// Changes with each report: a held "none" is sent only when no report came after it.
    generation: Arc<AtomicU64>,
}

#[zbus::interface(name = "dev.pulse.Kwin")]
impl Service {
    fn report(&self, app_id: String, fullscreen: bool, _unix_ms: String) {
        // The time of the script is not used: both clocks are read when the call arrives (rule 2).
        let seq = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        if app_id == "none" {
            let at = super::clock::times_now();
            let (shared, generation) = (self.shared.clone(), self.generation.clone());
            let spawned = std::thread::Builder::new().name("pulse-kde-none".into()).spawn(move || {
                std::thread::sleep(Duration::from_millis(NONE_HOLD_MS));
                if generation.load(Ordering::SeqCst) == seq {
                    shared.push(SysEvent { at, kind: SysEventKind::FrontAppChanged(FrontApp::Nothing) });
                }
            });
            if let Err(e) = spawned {
                eprintln!("pulse-sys-linux: the thread for a held 'no window' did not start: {e}");
                self.shared.push_now(SysEventKind::FrontAppChanged(FrontApp::Nothing));
            }
            return;
        }
        self.shared.push_now(SysEventKind::FrontAppChanged(self.names.front_app(&app_id, fullscreen)));
    }

    fn answer(&self, app_id: String, fullscreen: bool, _unix_ms: String) {
        if let Some(tx) = self.inbox.answer.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send((app_id, fullscreen));
        }
    }

    fn minimized(&self, app_key: String, count: String) {
        let n = count.parse::<u32>().unwrap_or(0);
        if let Some(tx) = self.inbox.minimized.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send((app_key, n));
        }
    }
}

pub struct Kde {
    conn: Connection,
    shared: Arc<Shared>,
    names: Arc<NameFinder>,
    inbox: Arc<Inbox>,
    present: Arc<AtomicBool>,
    dir: PathBuf,
    /// One one-shot script at a time (the file and the script name are shared).
    one_shot: Mutex<()>,
}

fn runtime_dir() -> Result<PathBuf, String> {
    let base = std::env::var("XDG_RUNTIME_DIR").map_err(|_| "XDG_RUNTIME_DIR is not set".to_string())?;
    let dir = Path::new(&base).join("pulse-kwin");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    Ok(dir)
}

fn scripting(conn: &Connection) -> Result<Proxy<'static>, String> {
    Proxy::new(conn, "org.kde.KWin", "/Scripting", "org.kde.kwin.Scripting").map_err(|e| format!("the KWin scripting proxy: {e}"))
}

/// Load the file as the plugin `name` and start it. Plasma 5.27 serves a loaded script at `/<id>`, Plasma 6 at
/// `/Scripting/Script<id>`.
fn load_and_run(conn: &Connection, file: &Path, name: &str) -> Result<(), String> {
    let s = scripting(conn)?;
    // A script that an earlier helper left loaded (a crash) is removed first.
    let _ = s.call::<_, _, bool>("unloadScript", &(name,));
    let path = file.to_str().ok_or_else(|| "the script path is not text".to_string())?;
    let id: i32 = s.call("loadScript", &(path, name)).map_err(|e| format!("KWin loadScript {path}: {e}"))?;
    if id < 0 {
        return Err(format!("KWin did not load {path} (id {id})"));
    }
    let run = |object: String| -> Result<(), String> {
        Proxy::new(conn, "org.kde.KWin", object, "org.kde.kwin.Script")
            .and_then(|p| p.call::<_, _, ()>("run", &()))
            .map_err(|e| e.to_string())
    };
    run(format!("/{id}")).or_else(|e5| {
        run(format!("/Scripting/Script{id}")).map_err(|e6| format!("KWin script run: /{id}: {e5}; /Scripting/Script{id}: {e6}"))
    })
}

fn unload(conn: &Connection, name: &str) {
    if let Err(e) = scripting(conn).and_then(|s| s.call::<_, _, bool>("unloadScript", &(name,)).map_err(|e| e.to_string())) {
        eprintln!("pulse-sys-linux: KWin did not unload {name}: {e}");
    }
}

fn write_script(dir: &Path, file: &str, text: &str) -> Result<PathBuf, String> {
    let p = dir.join(file);
    std::fs::write(&p, text).map_err(|e| format!("cannot write {}: {e}", p.display()))?;
    Ok(p)
}

fn set_present(caps: &Mutex<CapabilityList>, shared: &Shared, present: &AtomicBool, on: bool) {
    present.store(on, Ordering::Relaxed);
    let mut list = caps.lock().unwrap_or_else(|e| e.into_inner());
    let before = list.clone();
    caps::apply_kde_script(&mut list, on);
    if *list != before {
        shared.push_now(SysEventKind::CapabilitiesChanged(list.clone()));
    }
}

/// Load the event script, with a few tries (KWin takes a moment after it appears on the bus).
fn load_focus_script(conn: &Connection, dir: &Path) -> Result<(), String> {
    let file = write_script(dir, "pulse-focus.js", FOCUS_JS)?;
    let mut last = String::new();
    for _ in 0..5 {
        match load_and_run(conn, &file, FOCUS_NAME) {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    Err(last)
}

impl Kde {
    /// Own the name, load the event script and watch KWin. `Err` when there is no session bus or the name is taken. A
    /// script that does not load is not an error: the list says `limited` until it does.
    pub fn start(shared: Arc<Shared>, caps: Arc<Mutex<CapabilityList>>, names: Arc<NameFinder>) -> Result<Kde, String> {
        let inbox = Arc::new(Inbox { answer: Mutex::new(None), minimized: Mutex::new(None) });
        let service = Service { shared: shared.clone(), names: names.clone(), inbox: inbox.clone(), generation: Arc::new(AtomicU64::new(0)) };
        let conn = zbus::blocking::connection::Builder::session()
            .and_then(|b| b.name(BUS_NAME))
            .and_then(|b| b.serve_at(BUS_PATH, service))
            .and_then(|b| b.build())
            .map_err(|e| format!("the session bus, own {BUS_NAME}: {e} (does another Pulse helper run?)"))?;
        let dir = runtime_dir()?;
        let present = Arc::new(AtomicBool::new(false));

        // The rule is set before the first load, so that no restart of KWin is missed in between.
        let rule = MatchRule::builder()
            .msg_type(MsgType::Signal)
            .interface("org.freedesktop.DBus".to_owned())
            .and_then(|b| b.member("NameOwnerChanged".to_owned()))
            .map(|b| b.build())
            .map_err(|e| format!("KWin rule: {e}"))?;
        let iter = MessageIterator::for_match_rule(rule, &conn, None).map_err(|e| format!("listen for KWin: {e}"))?;
        let (c, sh, cp, pr, d) = (conn.clone(), shared.clone(), caps.clone(), present.clone(), dir.clone());
        std::thread::Builder::new()
            .name("pulse-kwin-owner".into())
            .spawn(move || {
                for msg in iter {
                    if sh.stopping() {
                        return;
                    }
                    let Ok(m) = msg else {
                        eprintln!("pulse-sys-linux: the KWin name stream failed");
                        return;
                    };
                    let Ok((name, _old, new)) = m.body().deserialize::<(String, String, String)>() else { continue };
                    if name != "org.kde.KWin" {
                        continue;
                    }
                    if new.is_empty() {
                        set_present(&cp, &sh, &pr, false);
                    } else {
                        // KWin is back: its scripts are gone, so load the event script again.
                        match load_focus_script(&c, &d) {
                            Ok(()) => set_present(&cp, &sh, &pr, true),
                            Err(e) => {
                                eprintln!("pulse-sys-linux: the KWin script did not load after KWin came back: {e}");
                                set_present(&cp, &sh, &pr, false);
                            }
                        }
                    }
                }
            })
            .map_err(|e| format!("the KWin name thread did not start: {e}"))?;

        match load_focus_script(&conn, &dir) {
            Ok(()) => set_present(&caps, &shared, &present, true),
            Err(e) => {
                eprintln!("pulse-sys-linux: the KWin script did not load: {e}");
                set_present(&caps, &shared, &present, false);
            }
        }
        Ok(Kde { conn, shared, names, inbox, present, dir, one_shot: Mutex::new(()) })
    }

    pub fn present(&self) -> bool {
        self.present.load(Ordering::Relaxed)
    }

    /// Run a one-shot script file and wait for its answer on `rx` (at most `QUERY_TIMEOUT_MS`).
    fn run_one_shot<T>(&self, name: &str, file: &Path, rx: Receiver<T>) -> Result<T, SysError> {
        load_and_run(&self.conn, file, name).map_err(SysError::Failed)?;
        let got = rx.recv_timeout(Duration::from_millis(QUERY_TIMEOUT_MS));
        unload(&self.conn, name);
        got.map_err(|_| SysError::Timeout)
    }

    /// The front app now (spec 2.2): the one-shot script `pulse-query.js`.
    pub fn front_now(&self) -> Result<Timed<FrontApp>, SysError> {
        if !self.present() {
            return Err(SysError::Failed(KDE_SCRIPT_OFF_REASON.to_string()));
        }
        let _one = self.one_shot.lock().unwrap_or_else(|e| e.into_inner());
        let file = write_script(&self.dir, "pulse-query.js", QUERY_JS).map_err(SysError::Failed)?;
        let (tx, rx): (Sender<Answer>, Receiver<Answer>) = channel();
        *self.inbox.answer.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        let r = self.run_one_shot(QUERY_NAME, &file, rx);
        self.inbox.answer.lock().unwrap_or_else(|e| e.into_inner()).take();
        let (id, fullscreen) = r?;
        Ok(Timed { at: super::clock::times_now(), value: self.names.front_app(&id, fullscreen) })
    }

    /// Minimize every window of the app. The call returns at once; the result is a `CommandResult` event.
    pub fn minimize(self: &Arc<Self>, c: DoMinimizeApp) -> Result<(), SysError> {
        if !self.present() {
            self.shared.push_now(SysEventKind::CommandResult {
                command_id: c.command_id,
                outcome: CommandOutcome::Failed,
                detail: KDE_SCRIPT_OFF_REASON.to_string(),
            });
            return Err(SysError::Failed(KDE_SCRIPT_OFF_REASON.to_string()));
        }
        let key = c.app.as_str().to_string();
        // The key goes into the text of a script: only the signs of a desktop file name are allowed.
        if key.is_empty() || !key.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-')) {
            let detail = "the app key has signs that a KWin script does not take".to_string();
            self.shared.push_now(SysEventKind::CommandResult { command_id: c.command_id, outcome: CommandOutcome::Failed, detail: detail.clone() });
            return Err(SysError::Failed(detail));
        }
        let me = self.clone();
        std::thread::Builder::new()
            .name("pulse-minimize".into())
            .spawn(move || {
                let r = me.minimize_now(&key);
                let (outcome, detail) = match r {
                    Ok(n) if n > 0 => (CommandOutcome::Done, String::new()),
                    Ok(_) => (CommandOutcome::Failed, "the app has no window to minimize".to_string()),
                    Err(e) => (CommandOutcome::Failed, format!("the KWin script did not minimize the app: {e}")),
                };
                me.shared.push_now(SysEventKind::CommandResult { command_id: c.command_id, outcome, detail });
            })
            .map_err(|e| SysError::Failed(format!("the minimize thread did not start: {e}")))?;
        Ok(())
    }

    fn minimize_now(&self, key: &str) -> Result<u32, SysError> {
        let _one = self.one_shot.lock().unwrap_or_else(|e| e.into_inner());
        let file = write_script(&self.dir, "pulse-minimize.js", &MINIMIZE_JS.replace("KEY_HERE", key)).map_err(SysError::Failed)?;
        let (tx, rx) = channel();
        *self.inbox.minimized.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
        let r = self.run_one_shot(MINIMIZE_NAME, &file, rx);
        self.inbox.minimized.lock().unwrap_or_else(|e| e.into_inner()).take();
        r.map(|(_, n)| n)
    }

    /// Unload the event script (the helper stops).
    pub fn stop(&self) {
        if self.present() {
            unload(&self.conn, FOCUS_NAME);
        }
    }
}
