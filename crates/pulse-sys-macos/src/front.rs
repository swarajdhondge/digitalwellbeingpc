//! What is in front on macOS, with no system call (`spec/system-part.md` 2.1 and 2.2).
//!
//! The app id is the bundle id, in lower case (spec 2.1). It is not run through the 2.x key rule of Windows
//! (`normalize_key`): that rule cuts the text after the last dot, which would turn `com.apple.Safari` into `com.apple`.
//! The display name is the localized name that the system gives (2.x reads a file description on Windows; a Mac app
//! has its own name). A window title never goes to the door (rule 5).

use pulse_core::reports::names::display_name;
use pulse_sys::FrontApp;
use pulse_types::model::AppKey;

/// What `NSRunningApplication` says about an app.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AppFacts {
    pub bundle_id: Option<String>,
    pub localized_name: Option<String>,
    /// The path of the app bundle (`/Applications/Safari.app`).
    pub path: Option<String>,
}

/// Programs that are in front while nothing trackable is: the lock screen and the screen saver.
const NOT_TRACKABLE: &[&str] = &["com.apple.loginwindow", "com.apple.screensaver.engine"];

fn clean(text: &Option<String>) -> Option<&str> {
    text.as_deref().map(str::trim).filter(|t| !t.is_empty())
}

/// The front app for an app that came to the front, or `Nothing` when nothing trackable is in front.
pub fn front_app_from_facts(facts: &AppFacts, fullscreen: bool) -> FrontApp {
    let bundle = clean(&facts.bundle_id);
    let name = clean(&facts.localized_name);
    let key_text = match (bundle, name) {
        (Some(b), _) => b.to_lowercase(),
        (None, Some(n)) => n.to_lowercase(),
        (None, None) => return FrontApp::Nothing,
    };
    if NOT_TRACKABLE.contains(&key_text.as_str()) {
        return FrontApp::Nothing;
    }
    let Ok(app) = AppKey::new(&key_text) else { return FrontApp::Nothing };
    let shown = match (name, bundle) {
        (Some(n), _) => n.to_string(),
        (None, Some(b)) => display_name(b.rsplit('.').next().unwrap_or(b)),
        (None, None) => String::new(),
    };
    FrontApp::App { app, name: shown, fullscreen, path: clean(&facts.path).map(str::to_string) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(bundle: Option<&str>, name: Option<&str>, path: Option<&str>) -> AppFacts {
        AppFacts { bundle_id: bundle.map(Into::into), localized_name: name.map(Into::into), path: path.map(Into::into) }
    }

    #[test]
    fn the_key_is_the_lower_case_bundle_id_and_the_name_is_the_localized_name() {
        let f = front_app_from_facts(&facts(Some("com.apple.Safari"), Some("Safari"), Some("/Applications/Safari.app")), false);
        assert_eq!(
            f,
            FrontApp::App {
                app: AppKey::new("com.apple.safari").unwrap(),
                name: "Safari".into(),
                fullscreen: false,
                path: Some("/Applications/Safari.app".into())
            }
        );
    }

    #[test]
    fn a_bundle_id_is_not_cut_at_its_last_dot() {
        let FrontApp::App { app, .. } = front_app_from_facts(&facts(Some("org.mozilla.firefox"), Some("Firefox"), None), true) else {
            panic!("an app")
        };
        assert_eq!(app.as_str(), "org.mozilla.firefox");
    }

    #[test]
    fn the_lock_screen_and_the_screen_saver_are_nothing() {
        assert_eq!(front_app_from_facts(&facts(Some("com.apple.loginwindow"), Some("loginwindow"), None), false), FrontApp::Nothing);
        assert_eq!(front_app_from_facts(&facts(Some("com.apple.ScreenSaver.Engine"), Some("ScreenSaverEngine"), None), false), FrontApp::Nothing);
    }

    #[test]
    fn an_app_with_no_bundle_id_uses_its_name_and_one_with_nothing_is_nothing() {
        let FrontApp::App { app, name, .. } = front_app_from_facts(&facts(None, Some("My Tool"), None), false) else { panic!("an app") };
        assert_eq!((app.as_str(), name.as_str()), ("my tool", "My Tool"));
        assert_eq!(front_app_from_facts(&facts(None, None, None), false), FrontApp::Nothing);
        assert_eq!(front_app_from_facts(&facts(Some("  "), Some(" "), None), false), FrontApp::Nothing);
    }

    #[test]
    fn an_app_with_no_name_gets_a_name_from_the_last_part_of_its_bundle_id() {
        let FrontApp::App { name, .. } = front_app_from_facts(&facts(Some("com.acme.NotePad"), None, None), false) else { panic!("an app") };
        assert_eq!(name, display_name("NotePad"));
    }
}
