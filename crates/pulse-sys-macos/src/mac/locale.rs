//! The language of the person, for the words of the menu bar menu and for `helper.hello`.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_foundation::NSString;

/// The first language that the person set in System Settings, as a tag such as `de-DE`. Falls back to the locale variables
/// (`pulse_texts::system_language`), and then to an empty text.
pub fn language_tag() -> String {
    // SAFETY: plain getters; the objects are used inside this call.
    let first = unsafe {
        let list: Option<Retained<AnyObject>> = msg_send![class!(NSLocale), preferredLanguages];
        let first: Option<Retained<NSString>> = list.and_then(|l| msg_send![&*l, firstObject]);
        first
    };
    first.map(|f| f.to_string()).filter(|t| !t.is_empty()).unwrap_or_else(pulse_texts::system_language)
}
