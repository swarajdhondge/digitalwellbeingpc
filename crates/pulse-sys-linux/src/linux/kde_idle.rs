//! Idle on KDE (spec 2.3) through the Wayland protocol `ext-idle-notify-v1`. KDE Plasma gives a normal
//! program no "seconds since the last input" counter (A2), only notices: the compositor says "idled" after the time that
//! the program asked for, and "resumed" at the next input. So there is one notification object for each threshold, and
//! no idle counter. The rules of which notice goes out are in `crate::idle_rules`, as on GNOME.
//!
//! Limits (measured in the test machine of): a threshold that is passed when it is registered gives its notice at
//! once, with the time of that moment (the compositor does not say when the last input was). Idle inhibitors (a video
//! player) can stop the notices in this protocol version.

use super::queue::Shared;
use crate::idle_rules::IdleTracker;
use pulse_sys::SysEventKind;
use std::sync::{Arc, Mutex};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::ext::idle_notify::v1::client::{ext_idle_notification_v1, ext_idle_notifier_v1};

struct State {
    tracker: IdleTracker,
    notices: Vec<ext_idle_notification_v1::ExtIdleNotificationV1>,
}

/// The state that the dispatch thread works on.
struct App {
    state: Arc<Mutex<State>>,
    shared: Arc<Shared>,
}

pub struct KdeIdle {
    conn: Connection,
    qh: QueueHandle<App>,
    seat: wl_seat::WlSeat,
    notifier: ext_idle_notifier_v1::ExtIdleNotifierV1,
    state: Arc<Mutex<State>>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for App {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wl_seat::WlSeat, ()> for App {
    fn event(_: &mut Self, _: &wl_seat::WlSeat, _: wl_seat::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ext_idle_notifier_v1::ExtIdleNotifierV1, ()> for App {
    fn event(_: &mut Self, _: &ext_idle_notifier_v1::ExtIdleNotifierV1, _: ext_idle_notifier_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

/// The user data of a notification is its threshold in seconds.
impl Dispatch<ext_idle_notification_v1::ExtIdleNotificationV1, u32> for App {
    fn event(
        app: &mut Self,
        _: &ext_idle_notification_v1::ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        seconds: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut st = app.state.lock().unwrap_or_else(|e| e.into_inner());
        match event {
            ext_idle_notification_v1::Event::Idled => {
                if st.tracker.passed(*seconds) {
                    app.shared.push_now(SysEventKind::IdleThresholdPassed { seconds: *seconds });
                }
            }
            ext_idle_notification_v1::Event::Resumed => {
                if st.tracker.returned() {
                    app.shared.push_now(SysEventKind::InputReturned);
                }
            }
            _ => {}
        }
    }
}

impl KdeIdle {
    /// Connect and listen. `Err` when there is no Wayland compositor or it has no `ext_idle_notifier_v1`.
    pub fn start(shared: Arc<Shared>) -> Result<KdeIdle, String> {
        let conn = Connection::connect_to_env().map_err(|e| format!("wayland connect: {e}"))?;
        let (globals, mut queue) = registry_queue_init::<App>(&conn).map_err(|e| format!("wayland registry: {e}"))?;
        let qh = queue.handle();
        let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=1, ()).map_err(|e| format!("wl_seat: {e}"))?;
        let notifier: ext_idle_notifier_v1::ExtIdleNotifierV1 =
            globals.bind(&qh, 1..=1, ()).map_err(|e| format!("ext_idle_notifier_v1 is missing: {e}"))?;
        let state = Arc::new(Mutex::new(State { tracker: IdleTracker::new(), notices: Vec::new() }));
        let mut app = App { state: state.clone(), shared: shared.clone() };
        std::thread::Builder::new()
            .name("pulse-kde-idle".into())
            .spawn(move || {
                // The thread ends when the compositor goes or the process ends (the dispatch cannot be woken to stop).
                while !shared.stopping() {
                    if let Err(e) = queue.blocking_dispatch(&mut app) {
                        eprintln!("pulse-sys-linux: the Wayland idle loop ended: {e}");
                        return;
                    }
                }
            })
            .map_err(|e| format!("the idle thread did not start: {e}"))?;
        Ok(KdeIdle { conn, qh, seat, notifier, state })
    }

    /// Replace the thresholds: drop the old notifications, make one for each new threshold. A threshold that is passed
    /// already gives its notice at once (the compositor sends "idled" for it).
    pub fn set_thresholds(&self, seconds: &[u32]) -> Result<(), String> {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        for n in st.notices.drain(..) {
            n.destroy();
        }
        st.tracker.set(seconds);
        let wanted: Vec<u32> = st.tracker.thresholds().to_vec();
        for s in wanted {
            let ms = s.saturating_mul(1000);
            let n = self.notifier.get_idle_notification(ms, &self.seat, &self.qh, s);
            st.notices.push(n);
        }
        drop(st);
        self.conn.flush().map_err(|e| format!("the Wayland connection did not take the idle watches: {e}"))
    }
}
