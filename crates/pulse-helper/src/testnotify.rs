//! The test switch for alerts (checklist rows 214 to 217): a development build of the helper shows
//! one real toast at once, instead of waiting for the real trigger, so that a system test can click it.
//!
//! It needs both the switch `--test-notify <alert>` and the environment variable `PULSE_TEST_MODE=1`, and only a development
//! build (`debug_assertions`) looks at them: in a release build [`requested`] always says no. The test script sets the
//! variable; Pulse and its installers never do. The toast goes through the same path and carries the same `launch` text as
//! a real one (`crates/pulse-sys-windows/src/alert.rs`). It never plays a sound.

use pulse_types::model::{AlertKind, ClickTarget};

pub const SWITCH: &str = "--test-notify";
pub const MODE_VARIABLE: &str = "PULSE_TEST_MODE";

/// The alert to show, from the arguments and the value of `PULSE_TEST_MODE`. `None` for no request: the mode is not exactly
/// `1`, the switch is missing, has no value, or names no alert. The switch may stand among other arguments, in any case.
pub fn parse(args: &[String], mode: Option<&str>) -> Option<AlertKind> {
    if mode != Some("1") {
        return None;
    }
    let at = args.iter().position(|a| a.eq_ignore_ascii_case(SWITCH))?;
    let name = args.get(at + 1)?.trim();
    AlertKind::ALL.iter().copied().find(|k| k.wire_name().eq_ignore_ascii_case(name))
}

/// `parse`, but only in a development build.
pub fn requested(args: &[String], mode: Option<&str>) -> Option<AlertKind> {
    if cfg!(debug_assertions) { parse(args, mode) } else { None }
}

/// The words of a test toast: the English texts of 2.x with sample values, and the click target of the door (E.5).
pub struct Sample {
    pub title_key: &'static str,
    pub body_key: &'static str,
    /// The values for the slots of the body, and for `Notify_WeeklyBody` the two sentences.
    pub args: &'static [&'static str],
    pub click: ClickTarget,
}

/// The sample of one kind. A kind that this build does not know has none.
pub fn sample(kind: AlertKind) -> Option<Sample> {
    let (title_key, body_key, args, click): (&str, &str, &[&str], ClickTarget) = match kind {
        AlertKind::Goal => ("Goal_ReachedTitle", "Goal_ReachedBody", &["6h 4m", "6h"], ClickTarget::Today),
        AlertKind::Limit => ("Notify_AppLimitTitle", "Notify_AppLimitWarn", &["Spotify"], ClickTarget::Limits),
        AlertKind::Break => ("Shell_TimeBreak", "Break_FollowRule", &[], ClickTarget::BreakOverlay),
        AlertKind::Winddown => ("WindDown_NotifyTitle", "WindDown_NotifyBody", &[""], ClickTarget::Settings),
        AlertKind::Focus => ("Notify_DistractingAppTitle", "Notify_DistractingAppBody", &["Spotify", "12:40"], ClickTarget::FocusOverlay),
        AlertKind::Hearing => ("Notify_HearingAlertTitle", "Notify_HearingAlertBody", &[], ClickTarget::Sound),
        AlertKind::Hint => ("Tray_StillRunningTitle", "Tray_StillRunningBody", &[], ClickTarget::ShowOnly),
        AlertKind::Update => ("Notify_UpdateReadyTitle", "Notify_UpdateReadyBody", &["3.0.1"], ClickTarget::Settings),
        AlertKind::Weekly => ("Notify_WeeklyTitle", "Notify_WeeklyBody", &["8h 50m"], ClickTarget::Week),
        AlertKind::LinkedChange => ("Link_ChangeTitle", "Link_ChangeBody", &["PC 2", "Discord, 60 minutes a day"], ClickTarget::ShowOnly),
        AlertKind::LinkedLate => ("Link_LateTitle", "Link_LateBody", &["PC 2"], ClickTarget::ShowOnly),
        AlertKind::Unknown => return None,
    };
    Some(Sample { title_key, body_key, args, click })
}

/// The English title and body of the test alert of one kind (the weekly summary builds its body from two sentences).
pub fn english_texts(kind: AlertKind, sample: &Sample) -> (String, String) {
    let lang = pulse_texts::resolve("en");
    if kind == AlertKind::Weekly {
        let compare = pulse_texts::format_in(lang, "Notify_WeeklyDown", &["12"]);
        let longest = pulse_texts::format_in(lang, "Notify_WeeklyLongest", &["Tuesday", "5h 50m"]);
        (
            pulse_texts::format_in(lang, sample.title_key, sample.args),
            pulse_texts::format_in(lang, "Notify_WeeklyBody", &[&compare, &longest]),
        )
    } else {
        (pulse_texts::get_in(lang, sample.title_key), pulse_texts::format_in(lang, sample.body_key, sample.args))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    // Port of `EveryAlert_IsAcceptedInTestMode` (row 214): the 8 alerts of 2.x, and the weekly summary of Pulse 3.
    #[test]
    fn every_alert_is_accepted_in_test_mode() {
        for name in ["goal", "limit", "break", "winddown", "focus", "hearing", "hint", "update", "weekly", "linked_change", "linked_late"] {
            let kind = parse(&args(&["--test-notify", name]), Some("1")).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(kind.wire_name(), name);
            assert!(sample(kind).is_some(), "{name} has a sample");
        }
        assert_eq!(AlertKind::ALL.len(), 11, "a new kind needs a sample and a name here");
    }

    // Port of `WithoutTestMode_TheSwitchDoesNothing` (row 215): None, "", "0" and "true".
    #[test]
    fn without_test_mode_the_switch_does_nothing() {
        for mode in [None, Some(""), Some("0"), Some("true")] {
            assert_eq!(parse(&args(&["--test-notify", "goal"]), mode), None, "{mode:?}");
        }
    }

    // Port of `UnknownAlert_MissingValue_OrNoSwitch_GivesNothing` (row 216).
    #[test]
    fn an_unknown_alert_a_missing_value_or_no_switch_gives_nothing() {
        assert_eq!(parse(&args(&["--test-notify", "nope"]), Some("1")), None);
        assert_eq!(parse(&args(&["--test-notify"]), Some("1")), None);
        assert_eq!(parse(&args(&["--startup"]), Some("1")), None);
    }

    // Port of `SwitchIsFoundAmongOtherArguments_IgnoringCase` (row 217).
    #[test]
    fn the_switch_is_found_among_other_arguments_ignoring_case() {
        assert_eq!(parse(&args(&["--startup", "--TEST-NOTIFY", "BREAK"]), Some("1")), Some(AlertKind::Break));
    }

    #[test]
    fn every_test_alert_has_words() {
        for kind in AlertKind::ALL.iter().copied().filter(|k| *k != AlertKind::Unknown) {
            let (title, body) = english_texts(kind, &sample(kind).unwrap());
            assert!(!title.is_empty() && !body.is_empty(), "{}", kind.wire_name());
            assert!(!title.contains("_") && !body.contains("_"), "{}: a key was not found: {title} / {body}", kind.wire_name());
        }
    }

    #[test]
    fn the_click_targets_are_those_of_the_door() {
        assert_eq!(sample(AlertKind::Break).unwrap().click, ClickTarget::BreakOverlay);
        assert_eq!(sample(AlertKind::Focus).unwrap().click, ClickTarget::FocusOverlay);
        assert_eq!(sample(AlertKind::Weekly).unwrap().click, ClickTarget::Week);
        assert_eq!(sample(AlertKind::Hint).unwrap().click, ClickTarget::ShowOnly);
    }
}
