//! The UI thread: the one thread that owns everything that needs a message loop.
//!
//! - the foreground hook (`SetWinEventHook`, `EVENT_SYSTEM_FOREGROUND`, out of context). It is installed here and
//!   removed here, on this one thread, as Windows requires. 2.x installs and removes it from whichever thread calls
//!   `Start` and `Stop` (a weak spot, the project notes section 10);
//! - a hidden top level window that gets the session, power and time messages (message-only windows do not get the
//!   broadcast ones);
//! - the timers: the idle timer (one timer, set to the moment the next threshold passes; one check per second while
//!   the user is idle) and a short hold for a "nothing in front" report.
//!
//! Other threads talk to it by `PostMessageW` to the hidden window, and it talks back through [`Shared`].

use super::{clock, process, tray};
use crate::idle::{IdleNote, IdleWatch};
use crate::names::front_app_from_window;
use pulse_sys::{EventTimes, FrontApp, SessionKind, SysEvent, SysEventKind};
use pulse_types::helper::DoTrayState;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::RemoteDesktop::{WTSRegisterSessionNotification, WTSUnRegisterSessionNotification};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EVENT_SYSTEM_FOREGROUND, GetMessageW, KillTimer,
    MSG, PostMessageW, PostQuitMessage, RegisterClassW, SetTimer, TranslateMessage, UnregisterClassW, WINEVENT_OUTOFCONTEXT,
    WM_DESTROY, WNDCLASSW,
};

// Messages (values from the Windows headers, written here so the code does not depend on one feature list).
const WM_QUERYENDSESSION: u32 = 0x0011;
const WM_ENDSESSION: u32 = 0x0016;
const WM_SETTINGCHANGE: u32 = 0x001A;
const WM_TIMECHANGE: u32 = 0x001E;
const WM_POWERBROADCAST: u32 = 0x0218;
const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const WM_TIMER: u32 = 0x0113;
pub(crate) const WM_APP: u32 = 0x8000;
/// The thresholds changed (`register_idle_thresholds`).
pub(crate) const WM_APP_IDLE: u32 = WM_APP + 1;
/// Stop the thread.
pub(crate) const WM_APP_STOP: u32 = WM_APP + 2;
/// Read the front app now and report it (used by `request_front_report`).
pub(crate) const WM_APP_FRONT: u32 = WM_APP + 3;

const WTS_CONSOLE_CONNECT: usize = 1;
const WTS_CONSOLE_DISCONNECT: usize = 2;
const WTS_REMOTE_CONNECT: usize = 3;
const WTS_REMOTE_DISCONNECT: usize = 4;
const WTS_SESSION_LOGON: usize = 5;
const WTS_SESSION_LOGOFF: usize = 6;
const WTS_SESSION_LOCK: usize = 7;
const WTS_SESSION_UNLOCK: usize = 8;
const PBT_APMSUSPEND: usize = 0x0004;
const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;
const NOTIFY_FOR_THIS_SESSION: u32 = 0;

const IDLE_TIMER: usize = 1;
const FRONT_HOLD_TIMER: usize = 2;
/// A "nothing in front" report waits this long for an app to follow. Windows sends a null window for a moment
/// while one window gives up the front and the next one is not there yet (the KDE probe held it back the same way).
const FRONT_HOLD_MS: u32 = 150;
/// A second resume message (`PBT_APMRESUMESUSPEND` after `PBT_APMRESUMEAUTOMATIC`) within this time is the same wake.
const WAKE_DEDUPE_MS: u64 = 10_000;
/// Two time change messages this close are one change.
const CLOCK_CHANGE_DEDUPE_MS: u64 = 500;

/// A function that wakes the helper loop when an event is waiting.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// What the UI thread and the other threads of the part share.
pub(crate) struct Shared {
    events: Mutex<VecDeque<SysEvent>>,
    waker: Mutex<Option<Waker>>,
    hwnd: AtomicIsize,
    thresholds: Mutex<Option<Vec<u32>>>,
    /// The newest `do.tray_state` that the UI thread has not shown yet.
    tray: Mutex<Option<DoTrayState>>,
    /// Ends the grey screen at sign-out.
    screen_release: Mutex<Option<super::screen::ReleaseHandle>>,
}

impl Shared {
    pub fn new(waker: Option<Waker>) -> Arc<Self> {
        Arc::new(Shared {
            events: Mutex::new(VecDeque::new()),
            waker: Mutex::new(waker),
            hwnd: AtomicIsize::new(0),
            thresholds: Mutex::new(None),
            tray: Mutex::new(None),
            screen_release: Mutex::new(None),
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

    pub fn post(&self, msg: u32) -> bool {
        let hwnd = self.hwnd.load(Ordering::SeqCst) as HWND;
        // SAFETY: PostMessageW is safe from any thread; a window that is gone makes it return 0.
        !hwnd.is_null() && unsafe { PostMessageW(hwnd, msg, 0, 0) } != 0
    }

    /// Give the UI thread a new tray state. `false` when the UI thread is not running.
    pub fn set_tray(&self, state: DoTrayState) -> bool {
        if let Ok(mut t) = self.tray.lock() {
            *t = Some(state);
        }
        self.post(tray::WM_APP_TRAY)
    }

    pub fn set_screen_release(&self, h: super::screen::ReleaseHandle) {
        if let Ok(mut r) = self.screen_release.lock() {
            *r = Some(h);
        }
    }

    /// End the grey screen now (sign-out). Nothing happens when no screen thread runs.
    pub fn release_grey(&self) {
        let h = self.screen_release.lock().ok().and_then(|r| r.clone());
        if let Some(h) = h {
            h.release();
        }
    }

    pub fn take_tray(&self) -> Option<DoTrayState> {
        self.tray.lock().ok().and_then(|mut t| t.take())
    }

    /// Wait until the helper loop has taken every event, at most `max_ms`. A sign-out ends the process soon after the
    /// window procedure returns, so the event must have left first.
    pub fn wait_drained(&self, max_ms: u64) {
        let start = std::time::Instant::now();
        while start.elapsed().as_millis() < u128::from(max_ms) {
            if self.events.lock().map(|q| q.is_empty()).unwrap_or(true) {
                // The loop took the last event just now; one short wait lets it write the line.
                std::thread::sleep(std::time::Duration::from_millis(150));
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    pub fn set_thresholds(&self, seconds: Vec<u32>) {
        if let Ok(mut t) = self.thresholds.lock() {
            *t = Some(seconds);
        }
    }
}

struct UiState {
    shared: Arc<Shared>,
    hwnd: HWND,
    idle: IdleWatch,
    /// What was last reported to the core (None: nothing reported yet).
    last_front: Option<FrontApp>,
    /// A "nothing in front" that waits for an app to follow.
    pending_nothing: Option<EventTimes>,
    zone: Option<(String, i32)>,
    last_wake_mono: Option<u64>,
    last_clock_change_mono: Option<u64>,
}

thread_local! {
    // Only the UI thread touches this: the window procedure and the hook callback both run on it.
    static UI: RefCell<Option<UiState>> = const { RefCell::new(None) };
}

fn with_ui(f: impl FnOnce(&mut UiState)) {
    UI.with(|cell| match cell.try_borrow_mut() {
        Ok(mut guard) => {
            if let Some(st) = guard.as_mut() {
                f(st);
            }
        }
        Err(_) => eprintln!("pulse-helper: a window message came while the UI state was busy; it was dropped"),
    });
}

/// The front app of a window, for the hook and for the queries.
pub(crate) fn resolve_window(hwnd: HWND) -> FrontApp {
    match process::window_facts(hwnd) {
        None => FrontApp::Nothing,
        Some(facts) => front_app_from_window(&facts, process::is_fullscreen(hwnd), &process::read_file_text),
    }
}

impl UiState {
    /// `force`: report also a "nothing in front" that is the same as the last report (after a resume).
    fn report_front(&mut self, at: EventTimes, front: FrontApp, force: bool) {
        if front == FrontApp::Nothing {
            if self.last_front == Some(FrontApp::Nothing) && !force {
                return;
            }
            if self.pending_nothing.is_none() {
                self.pending_nothing = Some(at);
            }
            // SAFETY: valid window of this thread.
            unsafe { SetTimer(self.hwnd, FRONT_HOLD_TIMER, FRONT_HOLD_MS, None) };
            return;
        }
        if self.pending_nothing.take().is_some() {
            // SAFETY: valid window of this thread.
            unsafe { KillTimer(self.hwnd, FRONT_HOLD_TIMER) };
        }
        // Every foreground event is sent, also one for the app that is already in front: in 2.x each one ends the
        // app row and starts a new one (`AppUsageTracker.OnAppChanged`), and the core does the same.
        self.last_front = Some(front.clone());
        self.shared.push(at, SysEventKind::FrontAppChanged(front));
    }

    fn release_pending_nothing(&mut self) {
        // SAFETY: valid window of this thread.
        unsafe { KillTimer(self.hwnd, FRONT_HOLD_TIMER) };
        if let Some(at) = self.pending_nothing.take() {
            self.last_front = Some(FrontApp::Nothing);
            self.shared.push(at, SysEventKind::FrontAppChanged(FrontApp::Nothing));
        }
    }

    /// Read the front window now and report it (also when it is the same as the last report).
    fn report_front_now(&mut self) {
        let at = clock::times_now();
        let front = resolve_window(process::foreground_window());
        self.report_front(at, front, true);
    }

    fn session(&mut self, kind: SessionKind) {
        let resume = matches!(kind, SessionKind::Unlocked | SessionKind::WokeUp | SessionKind::RemoteConnected);
        self.shared.push_now(SysEventKind::Session(kind));
        if resume {
            // 2.x starts the app tracker again on every resume and reads the front app then
            // (`SynthesizeInitialFocus`, corrections.md section 2): so does the core, with this report.
            self.report_front_now();
        }
    }

    fn idle_tick(&mut self) {
        let Some(idle_ms) = process::idle_ms() else {
            self.shared.push_now(SysEventKind::Error {
                item: pulse_sys::SysItem::IdleNotices,
                text: "Windows would not tell the time of the last input.".to_string(),
            });
            return;
        };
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
        match self.idle.next_check_in_ms(now, idle_ms) {
            // SAFETY: valid window of this thread.
            Some(ms) => {
                // SAFETY: valid window of this thread. The result 0 means that Windows made no timer: no idle notice
                // would come again, so the service is told (the idle time of its safety check still repairs it).
                let timer = unsafe { SetTimer(self.hwnd, IDLE_TIMER, ms.min(0x7FFF_FFFF) as u32, None) };
                if timer == 0 {
                    self.shared.push_now(SysEventKind::Error {
                        item: pulse_sys::SysItem::IdleNotices,
                        text: "Windows would not make the timer for the idle notices.".to_string(),
                    });
                }
            }
            // SAFETY: valid window of this thread.
            None => unsafe {
                KillTimer(self.hwnd, IDLE_TIMER);
            },
        }
    }

    fn thresholds_changed(&mut self) {
        let taken = self.shared.thresholds.lock().ok().and_then(|mut t| t.take());
        if let Some(seconds) = taken {
            self.idle.set_thresholds(&seconds);
            self.idle_tick();
        }
    }

    fn time_changed(&mut self, wm_timechange: bool) {
        let zone = clock::zone_identity();
        let zone_moved = self.zone.is_some() && zone.is_some() && self.zone != zone;
        self.zone = zone;
        if zone_moved {
            self.session(SessionKind::TimeZoneChanged);
        } else if wm_timechange {
            // Windows sends WM_TIMECHANGE twice for one change (6 ms apart in the test machine run). One is enough.
            let now = clock::mono_ms();
            if self.last_clock_change_mono.is_none_or(|t| now.saturating_sub(t) >= CLOCK_CHANGE_DEDUPE_MS) {
                self.session(SessionKind::ClockChanged { delta_ms: None });
            }
            self.last_clock_change_mono = Some(now);
        }
        // The idle moments are on the monotonic clock: a clock change does not move them. Nothing else to do.
    }

    /// `PBT_APMRESUMEAUTOMATIC` always comes after a sleep; `PBT_APMRESUMESUSPEND` comes too when a person
    /// woke the PC. They are one wake: the second one within a few seconds is dropped.
    fn wake(&mut self, automatic: bool) {
        let now = clock::mono_ms();
        let recent = self.last_wake_mono.is_some_and(|t| now.saturating_sub(t) < WAKE_DEDUPE_MS);
        if automatic || !recent {
            self.last_wake_mono = Some(now);
            self.session(SessionKind::WokeUp);
        }
    }
}

unsafe extern "system" fn on_foreground(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time_ms: u32,
) {
    // The times are read first: they are the moment the system told us.
    let at = clock::times_now();
    with_ui(|st| {
        let front = if hwnd.is_null() { FrontApp::Nothing } else { resolve_window(hwnd) };
        st.report_front(at, front, false);
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_WTSSESSION_CHANGE => {
            let kind = match wparam {
                WTS_SESSION_LOCK => Some(SessionKind::Locked),
                // The 2.x pairs: unlock, logon, console connect and remote connect resume; lock, logoff, console
                // disconnect and remote disconnect pause (App.xaml.cs:305-345).
                WTS_SESSION_UNLOCK | WTS_SESSION_LOGON => Some(SessionKind::Unlocked),
                WTS_SESSION_LOGOFF => Some(SessionKind::SigningOut),
                WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT => Some(SessionKind::RemoteConnected),
                WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => Some(SessionKind::RemoteDisconnected),
                _ => None,
            };
            if let Some(kind) = kind {
                if kind == SessionKind::SigningOut {
                    with_ui(|st| st.shared.release_grey());
                }
                with_ui(|st| st.session(kind));
            }
            0
        }
        WM_POWERBROADCAST => {
            match wparam {
                PBT_APMSUSPEND => with_ui(|st| st.session(SessionKind::GoingToSleep)),
                PBT_APMRESUMEAUTOMATIC => with_ui(|st| st.wake(true)),
                PBT_APMRESUMESUSPEND => with_ui(|st| st.wake(false)),
                _ => {}
            }
            1
        }
        WM_TIMECHANGE => {
            with_ui(|st| st.time_changed(true));
            0
        }
        WM_SETTINGCHANGE => {
            with_ui(|st| st.time_changed(false));
            // SAFETY: the default procedure for a message that this one does not handle further.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_QUERYENDSESSION => 1,
        WM_ENDSESSION => {
            if wparam != 0 {
                let mut shared = None;
                with_ui(|st| {
                    st.shared.release_grey();
                    st.session(SessionKind::SigningOut);
                    shared = Some(st.shared.clone());
                });
                // Windows may end the process as soon as this returns: the sign-out event goes out first (at most 2 s).
                if let Some(s) = shared {
                    s.wait_drained(2_000);
                }
            }
            0
        }
        tray::WM_APP_TRAY => {
            tray::apply(hwnd);
            0
        }
        tray::WM_TRAY_ICON => {
            tray::on_icon_message(hwnd, lparam);
            0
        }
        WM_TIMER => {
            match wparam {
                IDLE_TIMER => with_ui(UiState::idle_tick),
                FRONT_HOLD_TIMER => with_ui(UiState::release_pending_nothing),
                _ => {}
            }
            0
        }
        WM_APP_IDLE => {
            with_ui(UiState::thresholds_changed);
            0
        }
        WM_APP_FRONT => {
            with_ui(UiState::report_front_now);
            0
        }
        WM_APP_STOP => {
            tray::remove(hwnd);
            // SAFETY: `hwnd` is this thread's own window; the registration is undone before the window goes.
            unsafe {
                WTSUnRegisterSessionNotification(hwnd);
                DestroyWindow(hwnd);
            }
            0
        }
        WM_DESTROY => {
            // SAFETY: ends the message loop of this thread.
            unsafe { PostQuitMessage(0) };
            0
        }
        _ if tray::is_taskbar_created(msg) => {
            tray::taskbar_created(hwnd);
            0
        }
        // SAFETY: the default procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn class_name() -> Vec<u16> {
    process::wide("PulseHelperUiWindow")
}

/// The body of the UI thread. `ready` gets `Ok` when the window and the hook are in place, or the reason.
pub(crate) fn run(shared: Arc<Shared>, ready: Sender<Result<(), String>>) {
    // SAFETY: a null name gives the module of this program.
    let hinst = unsafe { GetModuleHandleW(null()) };
    let class = class_name();
    // SAFETY: all-zero is a valid WNDCLASSW; the fields that matter are set below.
    let mut wc: WNDCLASSW = unsafe { std::mem::zeroed() };
    wc.lpfnWndProc = Some(wndproc);
    wc.hInstance = hinst;
    wc.lpszClassName = class.as_ptr();
    // SAFETY: `wc` is filled in and `class` lives to the end of this function.
    if unsafe { RegisterClassW(&wc) } == 0 {
        let _ = ready.send(Err(format!("RegisterClassW failed: error {}", std::io::Error::last_os_error())));
        return;
    }
    let title = process::wide("Pulse helper");
    // SAFETY: a top level window that is never shown. It has no parent and no menu.
    let hwnd = unsafe { CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0, 0, 0, 0, 0, null_mut(), null_mut(), hinst, null()) };
    if hwnd.is_null() {
        let _ = ready.send(Err(format!("CreateWindowExW failed: error {}", std::io::Error::last_os_error())));
        // SAFETY: the class was registered above.
        unsafe { UnregisterClassW(class.as_ptr(), hinst) };
        return;
    }
    shared.hwnd.store(hwnd as isize, Ordering::SeqCst);

    // SAFETY: `hwnd` is valid. Session notices for this session only.
    let wts_ok = unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) } != 0;
    if !wts_ok {
        eprintln!("pulse-helper: WTSRegisterSessionNotification failed: error {}", std::io::Error::last_os_error());
    }

    tray::init(shared.clone());
    UI.with(|cell| {
        *cell.borrow_mut() = Some(UiState {
            shared: shared.clone(),
            hwnd,
            idle: IdleWatch::new(),
            last_front: None,
            pending_nothing: None,
            zone: clock::zone_identity(),
            last_wake_mono: None,
            last_clock_change_mono: None,
        });
    });

    // Hook first, then read the front app, so no change is missed between the two.
    // SAFETY: the callback has the WINEVENTPROC signature. Out of context: no DLL is injected; Windows calls it on
    // this thread while it pumps messages below.
    let hook = unsafe {
        SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, null_mut(), Some(on_foreground), 0, 0, WINEVENT_OUTOFCONTEXT)
    };
    if hook.is_null() {
        let _ = ready.send(Err("SetWinEventHook failed".to_string()));
        cleanup(Some(hwnd), hinst, &class, wts_ok, null_mut());
        return;
    }
    with_ui(UiState::report_front_now);
    let _ = ready.send(Ok(()));

    // SAFETY: all-zero is a valid MSG for GetMessageW to fill.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: `msg` is valid; a null window means every window of this thread. Blocks until a message comes.
        let r = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
        if r <= 0 {
            break;
        }
        // SAFETY: `msg` was filled by GetMessageW.
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    // The window was destroyed by the stop message, which also ended the loop.
    cleanup(None, hinst, &class, false, hook);
}

/// Undo what `run` did, on this thread. `live_window` is the window when the loop never ran (a failed start).
fn cleanup(live_window: Option<HWND>, hinst: windows_sys::Win32::Foundation::HINSTANCE, class: &[u16], wts_ok: bool, hook: HWINEVENTHOOK) {
    if !hook.is_null() {
        // SAFETY: `hook` came from SetWinEventHook on this very thread and is removed once.
        unsafe { UnhookWinEvent(hook) };
    }
    if let Some(hwnd) = live_window {
        if wts_ok {
            // SAFETY: registered for this window, which still exists.
            unsafe { WTSUnRegisterSessionNotification(hwnd) };
        }
        // SAFETY: the window of this thread.
        unsafe { DestroyWindow(hwnd) };
    }
    UI.with(|cell| *cell.borrow_mut() = None);
    // SAFETY: the class was registered in `run`; no window of it is left.
    unsafe {
        UnregisterClassW(class.as_ptr(), hinst);
    }
}
