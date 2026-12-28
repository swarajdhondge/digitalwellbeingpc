//! Alerts (`spec/system-part.md` 2.8): `UNUserNotificationCenter`.
//!
//! The helper must be an app bundle (M13 and M14: a bare program that the service starts as its child cannot
//! post an alert; the same code inside `Pulse Helper.app` can, and the alert carries the helper's own name and bundle
//! identifier). [`has_bundle`] is the check: without a bundle the alert items of the capability list are `limited`, and
//! nothing here calls the framework, because `currentNotificationCenter` ends the program with an exception then.
//!
//! The calls are plain message sends (`msg_send!`) on the classes of the framework: the typed crate gives no more here, and
//! the click handler is one class of ours (`PulseNotificationDelegate`).
//!
//! How a click works, as on Windows: each notification carries the alert id, the kind and the click target in its `userInfo`
//! (`pulse_sys_windows::alert::launch_text`). The delegate turns the click into `SysEventKind::AlertClicked`. When the helper
//! is not running, macOS starts the app for the click; [`wait_for_click`] takes that click (door E.5).

use super::ui::Shared;
use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObjectProtocol};
use objc2::{AnyThread, DefinedClass, class, define_class, msg_send};
use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSObject, NSRunLoop, NSString};
use pulse_sys::{Capability, SysEventKind, SysItem};
use pulse_sys_windows::alert::{launch_text, parse_launch};
use pulse_types::helper::CommandOutcome;
use pulse_types::model::{AlertKind, ClickTarget};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The key of the text in `userInfo`.
const USER_INFO_KEY: &str = "pulse";
/// `UNNotificationDefaultActionIdentifier`: the person clicked the alert itself.
const DEFAULT_ACTION: &str = "com.apple.UNNotificationDefaultActionIdentifier";
/// `UNAuthorizationOptionSound | UNAuthorizationOptionAlert`.
const AUTH_OPTIONS: usize = (1 << 1) | (1 << 2);
/// `UNNotificationPresentationOptionSound | List | Banner`: show the alert also while the helper is the front app.
const PRESENT_OPTIONS: usize = (1 << 1) | (1 << 3) | (1 << 4);

/// Whether this process runs inside an app bundle that has an identifier.
pub(crate) fn has_bundle() -> bool {
    let bundle: Option<Retained<AnyObject>> = unsafe { msg_send![class!(NSBundle), mainBundle] };
    let id: Option<Retained<NSString>> = bundle.and_then(|b| unsafe { msg_send![&*b, bundleIdentifier] });
    id.is_some_and(|i| !i.to_string().is_empty())
}

/// The notification center of the app. Call only when [`has_bundle`] is true.
fn center() -> Retained<AnyObject> {
    // SAFETY: a class method with no arguments; the framework is linked in `ffi.rs`.
    unsafe { msg_send![class!(UNUserNotificationCenter), currentNotificationCenter] }
}

pub(crate) struct DelegateIvars {
    shared: Arc<Shared>,
}

define_class!(
    // SAFETY: NSObject has no requirements on its subclasses; the class has no Drop.
    #[unsafe(super(NSObject))]
    #[name = "PulseNotificationDelegate"]
    #[ivars = DelegateIvars]
    pub(crate) struct NoteDelegate;

    unsafe impl NSObjectProtocol for NoteDelegate {}

    impl NoteDelegate {
        // The delegate methods of `UNUserNotificationCenterDelegate`. macOS calls them on a thread of its own.
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(&self, _center: &AnyObject, response: &AnyObject, done: &DynBlock<dyn Fn()>) {
            if let Some((alert_id, kind, click)) = click_of(response) {
                self.ivars().shared.push_now(SysEventKind::AlertClicked { alert_id, kind, click, button: None });
            }
            done.call(());
        }

        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(&self, _center: &AnyObject, _notification: &AnyObject, done: &DynBlock<dyn Fn(usize)>) {
            done.call((PRESENT_OPTIONS,));
        }
    }
);

impl NoteDelegate {
    fn new(shared: Arc<Shared>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(DelegateIvars { shared });
        // SAFETY: `init` of NSObject.
        unsafe { msg_send![super(this), init] }
    }
}

/// The alert of a click, from the `UNNotificationResponse`. `None`: not a click on the alert, or not an alert of Pulse.
fn click_of(response: &AnyObject) -> Option<(String, AlertKind, ClickTarget)> {
    // SAFETY: plain getters of the classes of the framework; every object is used only inside this call.
    unsafe {
        let action: Retained<NSString> = msg_send![response, actionIdentifier];
        if action.to_string() != DEFAULT_ACTION {
            return None;
        }
        let notification: Retained<AnyObject> = msg_send![response, notification];
        let request: Retained<AnyObject> = msg_send![&*notification, request];
        let content: Retained<AnyObject> = msg_send![&*request, content];
        let info: Option<Retained<AnyObject>> = msg_send![&*content, userInfo];
        let key = NSString::from_str(USER_INFO_KEY);
        let value: Option<Retained<AnyObject>> = msg_send![&*info?, objectForKey: &*key];
        let text = value?.downcast::<NSString>().ok()?;
        parse_launch(&text.to_string())
    }
}

/// The part that runs on the main thread at the start: make the delegate and ask for the permission. `None` without a bundle.
pub(crate) fn install(shared: &Arc<Shared>) -> Option<Retained<NoteDelegate>> {
    if !has_bundle() {
        return None;
    }
    let delegate = NoteDelegate::new(shared.clone());
    let center = center();
    let options = AUTH_OPTIONS;
    let s = shared.clone();
    let answer = RcBlock::new(move |granted: Bool, error: *mut AnyObject| {
        if !error.is_null() {
            // SAFETY: a non-null NSError that macOS gives for the call.
            let text: Retained<NSString> = unsafe { msg_send![&*error, localizedDescription] };
            eprintln!("pulse-helper: macOS refused the notification permission: {text}");
        }
        s.alerts_answered(granted.as_bool())
    });
    // SAFETY: the center keeps the delegate weakly: the caller keeps the returned object for the life of the loop. The
    // selector and the argument types are those of `UNUserNotificationCenter`.
    unsafe {
        let _: () = msg_send![&*center, setDelegate: &*delegate];
        let _: () = msg_send![&*center, requestAuthorizationWithOptions: options, completionHandler: &*answer];
    }
    Some(delegate)
}

/// Show one alert. The result of the command goes out as an event when macOS has taken it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn show(
    shared: &Arc<Shared>,
    command_id: u64,
    alert_id: &str,
    kind: AlertKind,
    click: ClickTarget,
    title: &str,
    body: &str,
    sound: bool,
) -> Result<(), String> {
    if !has_bundle() {
        return Err("the helper does not run inside an app bundle".to_string());
    }
    if shared.alerts_state() == Some(false) {
        let text = "macOS notifications for Pulse are off in System Settings.".to_string();
        shared.push_now(SysEventKind::CommandResult { command_id, outcome: CommandOutcome::Failed, detail: text });
        return Ok(());
    }
    let center = center();
    let s = shared.clone();
    let done = RcBlock::new(move |error: *mut AnyObject| {
        let (outcome, detail) = if error.is_null() {
            (CommandOutcome::Done, String::new())
        } else {
            // SAFETY: a non-null NSError that macOS gives for the call.
            let text: Retained<NSString> = unsafe { msg_send![&*error, localizedDescription] };
            (CommandOutcome::Failed, text.to_string())
        };
        s.push_now(SysEventKind::CommandResult { command_id, outcome, detail });
    });
    // SAFETY: plain sends on the classes of the framework, with objects that live through the call; the center copies the
    // block and the request.
    unsafe {
        let content: Retained<AnyObject> = msg_send![class!(UNMutableNotificationContent), new];
        let _: () = msg_send![&*content, setTitle: &*NSString::from_str(title)];
        let _: () = msg_send![&*content, setBody: &*NSString::from_str(body)];
        if sound {
            let default: Retained<AnyObject> = msg_send![class!(UNNotificationSound), defaultSound];
            let _: () = msg_send![&*content, setSound: &*default];
        }
        let launch = NSString::from_str(&launch_text(alert_id, kind, click));
        let info: Retained<AnyObject> =
            msg_send![class!(NSDictionary), dictionaryWithObject: &*launch, forKey: &*NSString::from_str(USER_INFO_KEY)];
        let _: () = msg_send![&*content, setUserInfo: &*info];
        let request: Retained<AnyObject> = msg_send![
            class!(UNNotificationRequest),
            requestWithIdentifier: &*NSString::from_str(alert_id),
            content: &*content,
            trigger: None::<&AnyObject>
        ];
        let _: () = msg_send![&*center, addNotificationRequest: &*request, withCompletionHandler: &*done];
    }
    Ok(())
}

/// Take one alert away (from the screen, and from the list of the notification center).
pub(crate) fn hide(shared: &Arc<Shared>, command_id: u64, alert_id: &str) -> Result<(), String> {
    if !has_bundle() {
        return Err("the helper does not run inside an app bundle".to_string());
    }
    let center = center();
    // SAFETY: plain sends; the array holds one string.
    unsafe {
        let ids: Retained<AnyObject> = msg_send![class!(NSArray), arrayWithObject: &*NSString::from_str(alert_id)];
        let _: () = msg_send![&*center, removeDeliveredNotificationsWithIdentifiers: &*ids];
        let _: () = msg_send![&*center, removePendingNotificationRequestsWithIdentifiers: &*ids];
    }
    shared.push_now(SysEventKind::CommandResult { command_id, outcome: CommandOutcome::Done, detail: String::new() });
    Ok(())
}

/// What the capability list says for the alert items when no permission is given.
pub(crate) fn off_in_settings() -> Capability {
    Capability::Limited {
        reason: "macOS notifications for Pulse are off, so alerts show only inside Pulse.".to_string(),
        missing: "the notification permission".to_string(),
    }
}

/// What the capability list says when the helper is not in an app bundle.
pub(crate) fn no_bundle() -> Capability {
    Capability::Limited {
        reason: "Pulse runs without its app bundle, so macOS would not show alerts.".to_string(),
        missing: "the Pulse app bundle".to_string(),
    }
}

/// The two items that alerts need.
pub(crate) const ITEMS: [SysItem; 2] = [SysItem::Alerts, SysItem::AlertClick];

/// macOS started the helper for a click on an alert (the helper did not run; there is no start token). Wait for the click
/// that macOS hands to the delegate, for up to `limit`. `Ok(None)`: no click came.
pub fn wait_for_click(limit: Duration) -> Result<Option<(String, AlertKind, ClickTarget)>, String> {
    if !has_bundle() {
        return Err("the helper does not run inside an app bundle".to_string());
    }
    let shared = Shared::new(None);
    let delegate = NoteDelegate::new(shared.clone());
    // SAFETY: as in `install`.
    unsafe {
        let _: () = msg_send![&*center(), setDelegate: &*delegate];
    }
    let run_loop = NSRunLoop::currentRunLoop();
    let start = Instant::now();
    while start.elapsed() < limit {
        while let Some(event) = shared.pop() {
            if let SysEventKind::AlertClicked { alert_id, kind, click, .. } = event.kind {
                return Ok(Some((alert_id, kind, click)));
            }
        }
        let until = NSDate::dateWithTimeIntervalSinceNow(0.1);
        // SAFETY: NSDefaultRunLoopMode is a valid static mode name. The call returns false at once when nothing is attached.
        if !unsafe { run_loop.runMode_beforeDate(NSDefaultRunLoopMode, &until) } {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(None)
}
