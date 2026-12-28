//! The main thread of the helper: it runs the run loop. `NSWorkspace` and the distributed notifications are delivered on
//! it, and so are the idle waits. Everything is registered and read on this one thread (system part rule 6). The other
//! threads (the helper loop) talk to it through [`Shared`].

use super::{clock, ffi, notify, tray, windows};
use crate::front::{AppFacts, front_app_from_facts};
use block2::RcBlock;
use objc2::{class, msg_send};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2_app_kit::{NSRunningApplication, NSWorkspace, NSWorkspaceApplicationKey};
use objc2_foundation::{
    NSDate, NSDefaultRunLoopMode, NSDistributedNotificationCenter, NSNotification, NSNotificationCenter, NSObjectProtocol,
    NSRunLoop, NSString,
};
use pulse_sys::{CapabilityList, EventTimes, FrontApp, SessionKind, SysEvent, SysEventKind, SysItem};
use pulse_sys_windows::tray_menu::{self, Choice, Entry};
use pulse_types::helper::DoTrayState;
use pulse_sys_windows::idle::{IdleNote, IdleWatch};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// A function that wakes the helper loop when an event is waiting.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// The longest wait of the run loop. A stop or a new list of thresholds also stops the wait at once.
const MAX_WAIT: Duration = Duration::from_secs(5);
/// A second wake notice within this time is the same wake.
const WAKE_DEDUPE_MS: u64 = 10_000;
/// Two clock change notices this close are one change.
const CLOCK_CHANGE_DEDUPE_MS: u64 = 500;

/// What the main thread and the helper loop share.
pub(crate) struct Shared {
    events: Mutex<VecDeque<SysEvent>>,
    waker: Mutex<Option<Waker>>,
    thresholds: Mutex<Option<Vec<u32>>>,
    stop: AtomicBool,
    ready: Mutex<Option<Result<(), String>>>,
    ready_cv: Condvar,
    /// The `CFRunLoop` of the main thread, as a number (0 until the loop runs).
    run_loop: AtomicUsize,
    /// The `NSApplication` of the main thread, as a number (0 when the loop runs without a window session).
    app: AtomicUsize,
    /// The main thread has a window session: the menu bar icon can be shown.
    gui: AtomicBool,
    /// The newest tray state that the main thread has not shown yet.
    tray_pending: Mutex<Option<DoTrayState>>,
    /// The menu that is on the screen now, for the number that a click gives back.
    menu_entries: Mutex<Vec<Entry>>,
    /// The answer to the question of the notification permission: 0 not known yet, 1 allowed, 2 refused.
    alerts_auth: AtomicU8,
    /// The capability list after `start` (a late refusal of the permission changes it and sends the new list).
    caps: Mutex<Option<CapabilityList>>,
}

impl Shared {
    pub fn new(waker: Option<Waker>) -> Arc<Self> {
        Arc::new(Shared {
            events: Mutex::new(VecDeque::new()),
            waker: Mutex::new(waker),
            thresholds: Mutex::new(None),
            stop: AtomicBool::new(false),
            ready: Mutex::new(None),
            ready_cv: Condvar::new(),
            run_loop: AtomicUsize::new(0),
            app: AtomicUsize::new(0),
            gui: AtomicBool::new(false),
            tray_pending: Mutex::new(None),
            menu_entries: Mutex::new(Vec::new()),
            alerts_auth: AtomicU8::new(0),
            caps: Mutex::new(None),
        })
    }

    pub fn push(&self, at: EventTimes, kind: SysEventKind) {
        if let Ok(mut q) = self.events.lock() {
            q.push_back(SysEvent { at, kind });
        } else {
            eprintln!("pulse-helper: the event queue is broken; an event was dropped");
            return;
        }
        if let Ok(w) = self.waker.lock() {
            if let Some(w) = w.as_ref() {
                w();
            }
        }
    }

    pub fn push_now(&self, kind: SysEventKind) {
        self.push(clock::times_now(), kind);
    }

    pub fn pop(&self) -> Option<SysEvent> {
        self.events.lock().ok().and_then(|mut q| q.pop_front())
    }

    /// Make the run loop leave its wait, so that it looks at the stop flag and at new thresholds.
    fn nudge(&self) {
        let rl = self.run_loop.load(Ordering::SeqCst);
        if rl != 0 {
            // SAFETY: `rl` is the run loop of the main thread, taken in `MainLoop::run`; CFRunLoopStop is safe from any thread.
            unsafe { ffi::CFRunLoopStop(rl as *mut c_void) };
        }
        // The wait for events of AppKit does not end by that: an application event does.
        tray::wake_app(self.app.load(Ordering::SeqCst));
    }

    pub fn gui(&self) -> bool {
        self.gui.load(Ordering::SeqCst)
    }

    /// A new state for the menu bar icon (from the helper loop). The main thread shows it at its next turn.
    pub fn set_tray(&self, state: DoTrayState) -> bool {
        if !self.gui() {
            return false;
        }
        match self.tray_pending.lock() {
            Ok(mut t) => *t = Some(state),
            Err(_) => return false,
        }
        self.nudge();
        true
    }

    fn take_tray(&self) -> Option<DoTrayState> {
        self.tray_pending.lock().ok().and_then(|mut t| t.take())
    }

    pub fn set_menu_entries(&self, entries: Vec<Entry>) {
        if let Ok(mut m) = self.menu_entries.lock() {
            *m = entries;
        }
    }

    /// An item of the menu was chosen (main thread): the event for it.
    pub fn menu_picked(&self, id: u16) {
        let choice = self.menu_entries.lock().ok().and_then(|m| tray_menu::choice_of(&m, id));
        match choice {
            Some(Choice::Open) => self.push_now(SysEventKind::TrayOpen),
            Some(Choice::OpenAt(page)) => self.push_now(SysEventKind::TrayOpenAt(page)),
            Some(Choice::Action(action, confirm_id)) => self.push_now(SysEventKind::TrayAction { action, confirm_id }),
            None => eprintln!("pulse-helper: a menu item with the number {id} was chosen, and the menu has none"),
        }
    }

    /// `Some(true)`: the person allowed notifications. `Some(false)`: refused. `None`: not asked or not answered yet.
    pub fn alerts_state(&self) -> Option<bool> {
        match self.alerts_auth.load(Ordering::SeqCst) {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        }
    }

    /// The answer of macOS to the question of the notification permission (any thread). A refusal changes the list.
    pub fn alerts_answered(&self, granted: bool) {
        self.alerts_auth.store(if granted { 1 } else { 2 }, Ordering::SeqCst);
        if granted {
            return;
        }
        let list = self.caps.lock().ok().and_then(|mut c| {
            let list = c.as_mut()?;
            for item in notify::ITEMS {
                list.set(item, notify::off_in_settings());
            }
            Some(list.clone())
        });
        if let Some(list) = list {
            self.push_now(SysEventKind::CapabilitiesChanged(list));
        }
    }

    /// The list that `start` gave (for a late change).
    pub fn set_caps(&self, list: CapabilityList) {
        if let Ok(mut c) = self.caps.lock() {
            *c = Some(list);
        }
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.nudge();
    }

    pub fn set_thresholds(&self, seconds: Vec<u32>) {
        if let Ok(mut t) = self.thresholds.lock() {
            *t = Some(seconds);
        }
        self.nudge();
    }

    fn take_thresholds(&self) -> Option<Vec<u32>> {
        self.thresholds.lock().ok().and_then(|mut t| t.take())
    }

    fn set_ready(&self, result: Result<(), String>) {
        if let Ok(mut r) = self.ready.lock() {
            *r = Some(result);
        }
        self.ready_cv.notify_all();
    }

    /// Wait until the main thread has registered its notices. `Err(None)`: it did not in time.
    pub fn wait_ready(&self, limit: Duration) -> Result<(), Option<String>> {
        let Ok(guard) = self.ready.lock() else { return Err(Some("the start state is broken".to_string())) };
        let Ok((guard, _)) = self.ready_cv.wait_timeout_while(guard, limit, |r| r.is_none()) else {
            return Err(Some("the start state is broken".to_string()));
        };
        match guard.as_ref() {
            Some(Ok(())) => Ok(()),
            Some(Err(text)) => Err(Some(text.clone())),
            None => Err(None),
        }
    }
}

/// The facts of a running app, for `crate::front`.
pub(crate) fn facts_of(app: &NSRunningApplication) -> AppFacts {
    AppFacts {
        bundle_id: app.bundleIdentifier().map(|s| s.to_string()),
        localized_name: app.localizedName().map(|s| s.to_string()),
        path: app.bundleURL().and_then(|u| u.path()).map(|p| p.to_string()),
    }
}

/// The front app for a running app, with the full-screen state of its windows.
pub(crate) fn resolve_app(app: &NSRunningApplication) -> FrontApp {
    // A window list that cannot be read counts as "not full screen": the item is `limited` then (see `MacSystemPart::start`).
    // SAFETY: `processIdentifier` takes no argument and returns a pid_t (an i32). The typed method of objc2-app-kit needs
    // its `libc` feature, which is not in the approved list.
    let pid: i32 = unsafe { msg_send![app, processIdentifier] };
    let fullscreen = windows::is_fullscreen(pid).unwrap_or(false);
    front_app_from_facts(&facts_of(app), fullscreen)
}

/// The front app now, for the query (2.2).
pub(crate) fn front_now() -> FrontApp {
    match NSWorkspace::sharedWorkspace().frontmostApplication() {
        Some(app) => resolve_app(&app),
        None => FrontApp::Nothing,
    }
}

struct UiState {
    shared: Arc<Shared>,
    idle: IdleWatch,
    /// Look at the idle state at the next turn of the loop (after a wake or an unlock).
    idle_now: bool,
    idle_error_sent: bool,
    last_wake_mono: Option<u64>,
    last_clock_change_mono: Option<u64>,
}

impl UiState {
    fn front(&mut self, front: FrontApp) {
        // Every activation is sent, also for the app that is already in front: in 2.x each one ends the app row and
        // starts a new one, and the core does the same (as on Windows).
        self.shared.push_now(SysEventKind::FrontAppChanged(front));
    }

    fn session(&mut self, kind: SessionKind) {
        let resume = matches!(kind, SessionKind::Unlocked | SessionKind::WokeUp | SessionKind::RemoteConnected);
        self.shared.push_now(SysEventKind::Session(kind));
        if resume {
            // 2.x starts the app tracker again on every resume and reads the front app then; the core does the same
            // with this report. The idle state is looked at again too: the user may be idle across the sleep.
            let front = front_now();
            self.front(front);
            self.idle_now = true;
        }
    }

    fn wake(&mut self) {
        let now = clock::mono_ms();
        if self.last_wake_mono.is_some_and(|t| now.saturating_sub(t) < WAKE_DEDUPE_MS) {
            return;
        }
        self.last_wake_mono = Some(now);
        self.session(SessionKind::WokeUp);
    }

    fn clock_changed(&mut self) {
        let now = clock::mono_ms();
        if self.last_clock_change_mono.is_none_or(|t| now.saturating_sub(t) >= CLOCK_CHANGE_DEDUPE_MS) {
            clock::refresh_zone();
            self.session(SessionKind::ClockChanged { delta_ms: None });
        }
        self.last_clock_change_mono = Some(now);
    }

    fn zone_changed(&mut self) {
        clock::refresh_zone();
        self.session(SessionKind::TimeZoneChanged);
    }

    /// One look at the idle state. Gives the moment of the next look.
    fn idle_tick(&mut self) -> Option<Instant> {
        self.idle_now = false;
        let Some(idle_ms) = clock::idle_ms() else {
            if !self.idle_error_sent {
                self.idle_error_sent = true;
                self.shared.push_now(SysEventKind::Error {
                    item: SysItem::IdleNotices,
                    text: "macOS would not tell the time of the last input.".to_string(),
                });
            }
            return Some(Instant::now() + Duration::from_secs(1));
        };
        self.idle_error_sent = false;
        let now = clock::mono_ms();
        for note in self.idle.check(now, idle_ms) {
            match note {
                IdleNote::Passed { seconds, due_mono_ms } => {
                    self.shared.push(clock::times_at_mono(due_mono_ms), SysEventKind::IdleThresholdPassed { seconds });
                }
                IdleNote::Returned { at_mono_ms } => {
                    self.shared.push(clock::times_at_mono(at_mono_ms), SysEventKind::InputReturned);
                }
            }
        }
        self.idle.next_check_in_ms(now, idle_ms).map(|ms| Instant::now() + Duration::from_millis(ms))
    }
}

type Token = Retained<ProtocolObject<dyn NSObjectProtocol>>;

/// Register one notice. The block runs on the thread that posts the notice: the main thread.
fn observe(center: &NSNotificationCenter, name: &str, st: &Rc<RefCell<UiState>>, f: fn(&mut UiState, &NSNotification)) -> Token {
    let st = st.clone();
    let label = name.to_string();
    let block = RcBlock::new(move |note: NonNull<NSNotification>| {
        // SAFETY: the notification center passes a valid notification for the call.
        let note = unsafe { note.as_ref() };
        match st.try_borrow_mut() {
            Ok(mut state) => f(&mut state, note),
            Err(_) => eprintln!("pulse-helper: the notice {label} came while the state was busy; it was dropped"),
        }
    });
    let name = NSString::from_str(name);
    // SAFETY: the name is a valid string; the center keeps its own copy of the block.
    unsafe { center.addObserverForName_object_queue_usingBlock(Some(&*name), None, None, &block) }
}

fn on_activate(st: &mut UiState, note: &NSNotification) {
    // SAFETY: NSWorkspaceApplicationKey is a valid static key.
    let app = note
        .userInfo()
        .and_then(|info| info.objectForKey(unsafe { NSWorkspaceApplicationKey }))
        .and_then(|o: Retained<AnyObject>| o.downcast::<NSRunningApplication>().ok());
    match app {
        Some(app) => {
            let front = resolve_app(&app);
            st.front(front);
        }
        None => st.shared.push_now(SysEventKind::Error {
            item: SysItem::FrontAppEvent,
            text: "macOS gave an activation notice with no app.".to_string(),
        }),
    }
}

/// The run loop of the main thread. Make it with `MacSystemPart::new`, then call [`MainLoop::run`] on the main thread.
pub struct MainLoop {
    pub(crate) shared: Arc<Shared>,
}

impl MainLoop {
    /// Register the notices and run the loop until the system part is dropped. It blocks. Call it on the main thread.
    pub fn run(self) {
        let shared = self.shared;
        // SAFETY: a call with no arguments.
        shared.run_loop.store(unsafe { ffi::CFRunLoopGetCurrent() } as usize, Ordering::SeqCst);
        let st = Rc::new(RefCell::new(UiState {
            shared: shared.clone(),
            idle: IdleWatch::new(),
            idle_now: false,
            idle_error_sent: false,
            last_wake_mono: None,
            last_clock_change_mono: None,
        }));
        let workspace = NSWorkspace::sharedWorkspace();
        let ws_center = workspace.notificationCenter();
        let default_center = NSNotificationCenter::defaultCenter();
        let dist_center = NSDistributedNotificationCenter::defaultCenter();
        // The names are the values of the constants of the system (the strings are the same as the names of the constants).
        let tokens: Vec<Token> = vec![
            observe(&ws_center, "NSWorkspaceDidActivateApplicationNotification", &st, on_activate),
            observe(&ws_center, "NSWorkspaceWillSleepNotification", &st, |s, _| s.session(SessionKind::GoingToSleep)),
            observe(&ws_center, "NSWorkspaceDidWakeNotification", &st, |s, _| s.wake()),
            observe(&ws_center, "NSWorkspaceWillPowerOffNotification", &st, |s, _| s.session(SessionKind::SigningOut)),
            // A fast user switch: this session leaves the console or comes back (the "console connect and disconnect" of 2.4).
            observe(&ws_center, "NSWorkspaceSessionDidResignActiveNotification", &st, |s, _| {
                s.session(SessionKind::RemoteDisconnected)
            }),
            observe(&ws_center, "NSWorkspaceSessionDidBecomeActiveNotification", &st, |s, _| {
                s.session(SessionKind::RemoteConnected)
            }),
            observe(&default_center, "NSSystemClockDidChangeNotification", &st, |s, _| s.clock_changed()),
            observe(&default_center, "NSSystemTimeZoneDidChangeNotification", &st, |s, _| s.zone_changed()),
            // Not documented by Apple (spec 2.4); the test machine run says if they arrive on the running version.
            observe(&dist_center, "com.apple.screenIsLocked", &st, |s, _| s.session(SessionKind::Locked)),
            observe(&dist_center, "com.apple.screenIsUnlocked", &st, |s, _| s.session(SessionKind::Unlocked)),
        ];
        // AppKit: the menu bar icon needs an application object and its events. Without a window session (a
        // login from `ssh`, a test with no screen) there is none, and the loop is the plain run loop as in.
        let app: Option<Retained<AnyObject>> = if windows::displays().is_empty() { None } else { start_app() };
        if let Some(app) = &app {
            shared.app.store(Retained::as_ptr(app) as usize, Ordering::SeqCst);
            shared.gui.store(true, Ordering::SeqCst);
        }
        // The alerts: the delegate that takes the clicks (none without an app bundle). It lives as long as the loop.
        let _alerts = notify::install(&shared);
        let mut tray_ui = tray::TrayUi::new(shared.clone());
        shared.set_ready(Ok(()));

        let run_loop = NSRunLoop::currentRunLoop();
        let mut next_idle: Option<Instant> = None;
        while !shared.stop.load(Ordering::SeqCst) {
            if let Some(seconds) = shared.take_thresholds() {
                let mut state = st.borrow_mut();
                state.idle.set_thresholds(&seconds);
                state.idle_now = true;
            }
            if let Some(state) = shared.take_tray() {
                tray_ui.apply(state);
            }
            let due = st.borrow().idle_now || next_idle.is_some_and(|d| d <= Instant::now());
            if due {
                next_idle = st.borrow_mut().idle_tick();
            }
            let wait = next_idle.map_or(MAX_WAIT, |d| d.saturating_duration_since(Instant::now()).min(MAX_WAIT));
            let until = NSDate::dateWithTimeIntervalSinceNow(wait.as_secs_f64());
            if let Some(app) = &app {
                // SAFETY: the documented event loop of an application, on the main thread. NSEventMaskAny is all ones;
                // NSDefaultRunLoopMode is a valid static mode name. The wait also runs the run loop sources (the notices).
                unsafe {
                    let event: Option<Retained<AnyObject>> = msg_send![
                        &**app,
                        nextEventMatchingMask: u64::MAX,
                        untilDate: &*until,
                        inMode: NSDefaultRunLoopMode,
                        dequeue: Bool::YES
                    ];
                    if let Some(event) = event {
                        let _: () = msg_send![&**app, sendEvent: &*event];
                    }
                }
                continue;
            }
            // SAFETY: NSDefaultRunLoopMode is a valid static mode name.
            let ran = unsafe { run_loop.runMode_beforeDate(NSDefaultRunLoopMode, &until) };
            if !ran {
                // No source is attached to the mode, so the call did not wait. Wait here, in short steps.
                std::thread::sleep(wait.min(Duration::from_millis(100)));
            }
        }
        tray_ui.remove();
        shared.app.store(0, Ordering::SeqCst);
        drop(tokens);
        shared.run_loop.store(0, Ordering::SeqCst);
    }
}

/// The application object of the helper: no Dock icon and no menu bar of its own (accessory), events ready.
fn start_app() -> Option<Retained<AnyObject>> {
    // SAFETY: plain sends on the main thread. NSApplicationActivationPolicyAccessory is 1.
    unsafe {
        let app: Option<Retained<AnyObject>> = msg_send![class!(NSApplication), sharedApplication];
        let app = app?;
        let _: Bool = msg_send![&*app, setActivationPolicy: 1_isize];
        let _: () = msg_send![&*app, finishLaunching];
        Some(app)
    }
}
