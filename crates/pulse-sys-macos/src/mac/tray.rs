//! The menu bar icon (`spec/system-part.md` 2.9): an `NSStatusItem` with the menu of the approved design
//! (`pulse_sys_windows::tray_menu`, the one list of both systems).
//!
//! Everything here runs on the main thread, in the loop of `ui.rs` (AppKit wants that thread). The helper loop gives a state
//! to `Shared::set_tray`; the main thread takes it at its next turn (the loop is woken at once by an application event) and
//! shows it: the icon changes only then, never on a timer. A click on an item becomes a `TrayAction` or a `TrayOpen` event.
//! A click on the icon opens the menu (the Mac way; "Open Pulse" is its first item).

use super::ui::Shared;
use objc2::encode::{Encode, Encoding};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObjectProtocol};
use objc2::{AnyThread, DefinedClass, class, define_class, msg_send, sel};
use objc2_foundation::{NSObject, NSString};
use pulse_sys::{SysEventKind, SysItem};
use pulse_sys_windows::tray_menu::{self, Entry};
use pulse_types::helper::{CommandOutcome, DoTrayState, TrayStatus};
use std::sync::Arc;

pub(crate) struct TargetIvars {
    shared: Arc<Shared>,
}

define_class!(
    // SAFETY: NSObject has no requirements on its subclasses; the class has no Drop.
    #[unsafe(super(NSObject))]
    #[name = "PulseMenuTarget"]
    #[ivars = TargetIvars]
    pub(crate) struct MenuTarget;

    unsafe impl NSObjectProtocol for MenuTarget {}

    impl MenuTarget {
        /// The action of every item. The tag of the item is its number in the menu (`tray_menu::Entry::Item::id`).
        #[unsafe(method(menuPick:))]
        fn menu_pick(&self, sender: &AnyObject) {
            // SAFETY: `tag` of an NSMenuItem returns an NSInteger.
            let tag: isize = unsafe { msg_send![sender, tag] };
            if let Ok(id) = u16::try_from(tag) {
                self.ivars().shared.menu_picked(id);
            }
        }
    }
);

impl MenuTarget {
    fn new(shared: Arc<Shared>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(TargetIvars { shared });
        // SAFETY: `init` of NSObject.
        unsafe { msg_send![super(this), init] }
    }
}

/// The icon and its menu.
pub(crate) struct TrayUi {
    shared: Arc<Shared>,
    target: Retained<MenuTarget>,
    item: Option<Retained<AnyObject>>,
}

/// The name of the symbol of each status (a template image: macOS draws it in the colour of the menu bar).
fn symbol(status: TrayStatus) -> &'static str {
    match status {
        TrayStatus::Recording => "circle.fill",
        TrayStatus::Paused => "pause.circle",
        _ => "exclamationmark.circle",
    }
}

impl TrayUi {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        let target = MenuTarget::new(shared.clone());
        TrayUi { shared, target, item: None }
    }

    /// Show a state: the icon, the tooltip and the menu. The result of the command goes out as an event.
    pub(crate) fn apply(&mut self, state: DoTrayState) {
        let command_id = state.command_id;
        match self.show(&state) {
            Ok(()) => self.shared.push_now(SysEventKind::CommandResult { command_id, outcome: CommandOutcome::Done, detail: String::new() }),
            Err(text) => {
                self.shared.push_now(SysEventKind::Error { item: SysItem::Tray, text: text.clone() });
                self.shared.push_now(SysEventKind::CommandResult { command_id, outcome: CommandOutcome::Failed, detail: text });
            }
        }
    }

    fn show(&mut self, state: &DoTrayState) -> Result<(), String> {
        // SAFETY: plain sends on the classes of AppKit, on the main thread, with objects that live through each call.
        unsafe {
            if self.item.is_none() {
                let bar: Retained<AnyObject> = msg_send![class!(NSStatusBar), systemStatusBar];
                // NSVariableStatusItemLength
                let item: Option<Retained<AnyObject>> = msg_send![&*bar, statusItemWithLength: -1.0_f64];
                self.item = Some(item.ok_or("macOS would not make the menu bar icon.")?);
            }
            let item = self.item.as_ref().ok_or("macOS would not make the menu bar icon.")?;
            let button: Option<Retained<AnyObject>> = msg_send![&**item, button];
            let button = button.ok_or("macOS gave the menu bar icon no button.")?;
            let image: Option<Retained<AnyObject>> = msg_send![
                class!(NSImage),
                imageWithSystemSymbolName: &*NSString::from_str(symbol(state.status)),
                accessibilityDescription: &*NSString::from_str("Pulse")
            ];
            match image {
                Some(image) => {
                    let _: () = msg_send![&*image, setTemplate: Bool::YES];
                    let _: () = msg_send![&*button, setImage: &*image];
                    let _: () = msg_send![&*button, setTitle: &*NSString::from_str("")];
                }
                // A macOS without the symbol (older than 11) shows a word.
                None => {
                    let _: () = msg_send![&*button, setImage: None::<&AnyObject>];
                    let _: () = msg_send![&*button, setTitle: &*NSString::from_str("Pulse")];
                }
            }
            let _: () = msg_send![&*button, setToolTip: &*NSString::from_str(&state.tooltip)];

            let language = pulse_texts::resolve(&if state.language.is_empty() { super::locale::language_tag() } else { state.language.clone() });
            let entries = tray_menu::build(state, language);
            let menu: Retained<AnyObject> = msg_send![class!(NSMenu), new];
            for entry in &entries {
                match entry {
                    Entry::Separator => {
                        let sep: Retained<AnyObject> = msg_send![class!(NSMenuItem), separatorItem];
                        let _: () = msg_send![&*menu, addItem: &*sep];
                    }
                    // A line with no action: macOS greys it, and it cannot be chosen.
                    Entry::Header(text) => {
                        let line: Retained<AnyObject> = msg_send![class!(NSMenuItem), new];
                        let _: () = msg_send![&*line, setTitle: &*NSString::from_str(text)];
                        let _: () = msg_send![&*menu, addItem: &*line];
                    }
                    Entry::Item { id, text, .. } => {
                        let line: Retained<AnyObject> = msg_send![class!(NSMenuItem), new];
                        let _: () = msg_send![&*line, setTitle: &*NSString::from_str(text)];
                        let _: () = msg_send![&*line, setAction: sel!(menuPick:)];
                        let _: () = msg_send![&*line, setTarget: &*self.target];
                        let _: () = msg_send![&*line, setTag: i32::from(*id) as isize];
                        let _: () = msg_send![&*menu, addItem: &*line];
                    }
                }
            }
            let _: () = msg_send![&**item, setMenu: &*menu];
            self.shared.set_menu_entries(entries);
        }
        Ok(())
    }

    /// Take the icon away (the loop is ending).
    pub(crate) fn remove(&mut self) {
        if let Some(item) = self.item.take() {
            // SAFETY: plain sends on the main thread.
            unsafe {
                let bar: Retained<AnyObject> = msg_send![class!(NSStatusBar), systemStatusBar];
                let _: () = msg_send![&*bar, removeStatusItem: &*item];
            }
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
struct Point {
    x: f64,
    y: f64,
}

// SAFETY: the layout of `CGPoint`.
unsafe impl Encode for Point {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[Encoding::Double, Encoding::Double]);
}

/// Wake the event wait of the main thread (`app` is the `NSApplication`, from any thread): post an application event that
/// no one handles. `postEvent:atStart:` is documented as safe from any thread.
pub(crate) fn wake_app(app: usize) {
    if app == 0 {
        return;
    }
    // SAFETY: `app` is the pointer of the shared NSApplication, which lives as long as the process.
    unsafe {
        let app = &*(app as *const AnyObject);
        // NSEventTypeApplicationDefined is 15.
        let event: Option<Retained<AnyObject>> = msg_send![
            class!(NSEvent),
            otherEventWithType: 15_usize,
            location: Point { x: 0.0, y: 0.0 },
            modifierFlags: 0_usize,
            timestamp: 0.0_f64,
            windowNumber: 0_isize,
            context: None::<&AnyObject>,
            subtype: 0_i16,
            data1: 0_isize,
            data2: 0_isize
        ];
        if let Some(event) = event {
            let _: () = msg_send![app, postEvent: &*event, atStart: Bool::NO];
        }
    }
}
