//! Group 6: helper-only calls (`helper.hello`, `sys.*`) and the commands back (`do.*`).

use crate::model::*;

pub use crate::envelope::Empty;

// Every `sys.*` call carries `mono_ms`: the monotonic time of the system, in milliseconds, on a clock that never
// jumps and that counts the time asleep (Windows QueryInterruptTime, macOS mach_continuous_time, Linux
// CLOCK_BOOTTIME). It is not part of `Stamp`, which faces read, and the data file never stores it (door E.6).

wire_enum! {
    /// How the helper proves itself in `helper.hello` (door section C and E.6).
    pub enum HelperProof {
        /// The one-time start token that the service passed in the helper's environment.
        StartToken => "start_token",
        /// The service checks the program on the other end of the socket (macOS and Linux, system mode).
        Peer => "peer",
    }
}

// helper.hello
req_struct! { pub struct HelperHelloParams { proof: HelperProof, session_id: String, helper_version: String ; start_token: String, language: String } }
params_struct! {
    pub struct HelperHelloResult {
        pub user: UserId,
        /// The service's clock, so the helper can check its own.
        pub now: Stamp,
    }
}

// sys.capabilities (sent at start, and again whenever an item changes)
req_struct! { pub struct SysCapabilitiesParams { items: Vec<CapabilityEntry>, mono_ms: u64 ; } }

params_struct! {
    /// The front app as the helper saw it. Used by `sys.front_app` and `sys.safety_check`.
    pub struct FrontAppReport {
        pub app: AppKey,
        pub name: String,
        pub path: Option<String>,
        pub fullscreen: bool,
    }
}

// sys.front_app. `front_app` left out: nothing trackable is in front (the desktop, the lock screen).
req_struct! { pub struct SysFrontAppParams { at: Stamp, mono_ms: u64 ; front_app: FrontAppReport } }

wire_enum! {
    pub enum IdleState {
        /// The user has been idle for `threshold_s` seconds.
        Idle => "idle",
        /// Input came back.
        Active => "active",
    }
}

// sys.idle_notice. For `active`, `threshold_s` is 0.
req_struct! { pub struct SysIdleNoticeParams { threshold_s: u32, state: IdleState, at: Stamp, mono_ms: u64 ; } }

wire_enum! {
    pub enum SessionEvent {
        Lock => "lock",
        Unlock => "unlock",
        Sleep => "sleep",
        Wake => "wake",
        SignOut => "sign_out",
        ClockChange => "clock_change",
        ZoneChange => "zone_change",
        RemoteConnect => "remote_connect",
        RemoteDisconnect => "remote_disconnect",
    }
}

// sys.session
req_struct! { pub struct SysSessionParams { event: SessionEvent, at: Stamp, mono_ms: u64 ; clock_delta_ms: i64 } }

// sys.os_focus: the system's own focus mode (Windows Focus) switched on or off (system part 2.13).
req_struct! { pub struct SysOsFocusParams { active: bool, at: Stamp, mono_ms: u64 ; } }

// sys.site: the host of the site in the front tab of a browser, read from its address bar (website time, Windows only).
// `host` is a host name only, cut by the 2.x rules: never a path, a query or a title. No `host` says "no site now".
req_struct! { pub struct SysSiteParams { browser: String, at: Stamp, mono_ms: u64 ; host: String } }

// sys.sound
req_struct! {
    pub struct SysSoundParams {
        level: f64, playing: bool, device_name: String, device_kind: DeviceKind, playing_apps: Vec<AppKey>,
        at: Stamp, mono_ms: u64 ;
    }
}

// sys.alert_clicked. `kind` and `click` come from the argument of the toast, so a click after a restart of the
// service still works. `button` (an addition) is the id of the button that was pressed; left out for a click on the alert.
req_struct! { pub struct SysAlertClickedParams { alert_id: String, kind: AlertKind, click: ClickTarget, at: Stamp, mono_ms: u64 ; button: String } }

// sys.safety_check: the answer to `do.poll` with `safety_check`. `idle_seconds` is left out where the system
// has no idle counter (KDE). `front_app` is left out when nothing trackable is in front.
req_struct! { pub struct SysSafetyCheckParams { at: Stamp, mono_ms: u64 ; idle_seconds: u32, front_app: FrontAppReport } }

wire_enum! {
    pub enum CommandOutcome {
        Done => "done",
        Failed => "failed",
        NotSupported => "not_supported",
    }
}

// sys.command_result
req_struct! { pub struct SysCommandResultParams { command_id: u64, outcome: CommandOutcome, mono_ms: u64 ; detail: String } }

// sys.error: something that the capability list said `yes` failed (system part contract, rule 7).
req_struct! { pub struct SysErrorParams { item: CapabilityItem, text: String, at: Stamp, mono_ms: u64 ; } }

// ---- commands from the service to the helper (notifications) ----

params_struct! {
    pub struct DoShowAlert {
        pub command_id: u64,
        pub alert_id: String,
        pub kind: AlertKind,
        pub title: String,
        pub body: String,
        pub click: ClickTarget,
        pub sound: bool,
        /// The buttons of the alert (an addition): an id and the words, in the language of the person. A helper that does
        /// not know the field shows the alert with no buttons. Empty for an alert with none.
        #[serde(default)]
        pub buttons: Vec<DoAlertButton>,
    }
}

params_struct! {
    /// One button of `do.show_alert`.
    pub struct DoAlertButton {
        pub id: String,
        pub text: String,
    }
}

wire_enum! {
    /// The short sounds that the service may ask the helper to play (door E.6, `do.play_sound`).
    pub enum PlayCue {
        /// A focus session ran to its end: the system sound "Asterisk" of 2.x (`SystemSounds.Asterisk`).
        FocusCompleted => "focus_completed",
    }
}

params_struct! {
    pub struct DoPlaySound {
        pub command_id: u64,
        pub cue: PlayCue,
    }
}

params_struct! {
    pub struct DoClearAlert {
        pub command_id: u64,
        pub alert_id: String,
    }
}

params_struct! {
    pub struct DoMinimizeApp {
        pub command_id: u64,
        pub app: AppKey,
    }
}

params_struct! {
    pub struct DoCloseApp {
        pub command_id: u64,
        pub app: AppKey,
        pub force: bool,
    }
}

wire_enum! {
    pub enum TrayStatus {
        Recording => "recording",
        Paused => "paused",
        Attention => "attention",
    }
}

params_struct! {
    /// A confirm request that waits for the user, as the tray menu shows it.
    pub struct TrayConfirm {
        pub confirm_id: String,
        pub summary: String,
    }
}

fn is_false(v: &bool) -> bool {
    !*v
}

params_struct! {
    /// `do.tray_state`. The three last fields are optional (door E.6): left out means false, or an empty list. They tell
    /// the tray which menu items apply, because the helper never subscribes to events.
    pub struct DoTrayState {
        pub command_id: u64,
        pub status: TrayStatus,
        pub tooltip: String,
        /// The language of the menu texts (the `ui.language` setting of the user, or the session language). Left out
        /// means the language of the system.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        pub language: String,
        /// A focus session runs.
        #[serde(default, skip_serializing_if = "is_false")]
        pub focus_running: bool,
        /// A break reminder waits.
        #[serde(default, skip_serializing_if = "is_false")]
        pub break_pending: bool,
        /// The confirm requests that wait for the user.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pub confirms: Vec<TrayConfirm>,
    }
}

wire_enum! {
    /// One item of the tray menu (door E.6, `sys.tray_action`). "Open Pulse" is not on the list: the helper starts the
    /// shell itself.
    pub enum TrayAction {
        FocusStart => "focus_start",
        FocusStop => "focus_stop",
        BreakSnooze => "break_snooze",
        BreakDismiss => "break_dismiss",
        ConfirmYes => "confirm_yes",
        ConfirmNo => "confirm_no",
        /// The menu item "Check for Updates": the service runs `update.check`.
        CheckUpdates => "check_updates",
        Exit => "exit",
    }
}

// sys.tray_action: one click on the tray menu. `confirm_id` is for `confirm_yes` and `confirm_no`.
req_struct! { pub struct SysTrayActionParams { action: TrayAction, mono_ms: u64 ; confirm_id: String } }

wire_enum! {
    pub enum ScreenAction {
        Lock => "lock",
        GreyOn => "grey_on",
        GreyOff => "grey_off",
    }
}

params_struct! {
    pub struct DoScreenAction {
        pub command_id: u64,
        pub action: ScreenAction,
    }
}

params_struct! {
    /// Replace the list of idle thresholds. The helper sends one `sys.idle_notice` when each is passed.
    pub struct DoWatchIdle {
        pub command_id: u64,
        pub thresholds_s: Vec<u32>,
    }
}

params_struct! {
    /// Turn the watch of the system's own focus mode (Windows Focus) on or off. The service sends it when a helper is ready
    /// and each time the setting `device.os.windows_focus_link` changes: Windows has no event for the mode, so the helper
    /// reads it on a timer, and only while `on` is true.
    pub struct DoOsFocusWatch {
        pub command_id: u64,
        pub on: bool,
    }
}

params_struct! {
    /// Turn the read of the address bar of the front browser on or off (website time). The service sends it when a helper is
    /// ready and each time the setting `track.websites` changes or the session locks or wakes.
    pub struct DoSiteWatch {
        pub command_id: u64,
        pub on: bool,
    }
}

wire_enum! {
    /// What `do.poll` asks for. Idle is not polled: it comes as notices (`do.watch_idle`).
    pub enum PollKind {
        SafetyCheck => "safety_check",
        Sound => "sound",
    }
}

params_struct! {
    pub struct DoPoll {
        pub command_id: u64,
        pub what: Vec<PollKind>,
    }
}
