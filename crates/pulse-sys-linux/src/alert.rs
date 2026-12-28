//! Alerts through `org.freedesktop.Notifications` (spec 2.8), with no system call.
//!
//! The server sends `ActionInvoked(id, key)` for a click. The id is the number that `Notify` returned, so the helper
//! keeps a table from that number to the alert id, the kind and the click target ([`AlertTable`]). The table lives in
//! the helper, so a click works after a restart of the service (the service holds no notification number). A click on
//! a notification of an older helper run has no entry: it is ignored and logged.

use pulse_types::model::{AlertKind, ClickTarget};
use std::collections::HashMap;

/// The action key that the notification servers of GNOME and KDE use for a click on the notification itself.
pub const DEFAULT_ACTION: &str = "default";
/// The name that the notification is shown under.
pub const APP_NAME: &str = "Pulse";
/// The desktop file name (without `.desktop`) that the packages install.
pub const DESKTOP_ENTRY: &str = "pulse";

/// The `actions` argument of `Notify`: pairs of key and label. The label is not shown by GNOME and KDE for the default
/// action. An empty list when the server does not support actions.
pub fn actions(server_supports_actions: bool) -> Vec<&'static str> {
    if server_supports_actions { vec![DEFAULT_ACTION, "Open"] } else { Vec::new() }
}

/// The `actions` argument with the buttons of the alert: the default action first, then the id and the label of
/// each button. A server that has no actions gets none: the click then opens the page, as for an alert with no buttons.
pub fn actions_with_buttons<'a>(server_supports_actions: bool, buttons: &'a [(String, String)]) -> Vec<&'a str> {
    let mut v: Vec<&'a str> = actions(server_supports_actions);
    if server_supports_actions {
        for (id, text) in buttons.iter().filter(|(id, _)| !id.is_empty() && id != DEFAULT_ACTION) {
            v.push(id.as_str());
            v.push(text.as_str());
        }
    }
    v
}

/// The id of the button for an `ActionInvoked` key: `None` for the default action (a click on the notification itself).
pub fn button_of_action(key: &str) -> Option<String> {
    (!key.is_empty() && key != DEFAULT_ACTION).then(|| key.to_string())
}

/// Whether a list of server capabilities (`GetCapabilities`) includes actions.
pub fn supports_actions(capabilities: &[String]) -> bool {
    capabilities.iter().any(|c| c == "actions")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertRef {
    pub alert_id: String,
    pub kind: AlertKind,
    pub click: ClickTarget,
}

#[derive(Debug, Default)]
pub struct AlertTable {
    by_notification: HashMap<u32, AlertRef>,
}

impl AlertTable {
    pub fn new() -> Self {
        Self::default()
    }

    /// Remember a shown alert. A second alert with the same alert id replaces the first (the same notification
    /// number is reused by `Notify`, see [`AlertTable::notification_of`]).
    pub fn insert(&mut self, notification: u32, alert: AlertRef) {
        self.by_notification.retain(|_, v| v.alert_id != alert.alert_id);
        self.by_notification.insert(notification, alert);
    }

    /// The notification number of an alert id: used to replace or close it.
    pub fn notification_of(&self, alert_id: &str) -> Option<u32> {
        self.by_notification.iter().find(|(_, v)| v.alert_id == alert_id).map(|(k, _)| *k)
    }

    pub fn get(&self, notification: u32) -> Option<&AlertRef> {
        self.by_notification.get(&notification)
    }

    /// The server closed the notification (clicked, expired or dismissed).
    pub fn remove(&mut self, notification: u32) -> Option<AlertRef> {
        self.by_notification.remove(&notification)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alert(id: &str) -> AlertRef {
        AlertRef { alert_id: id.to_string(), kind: AlertKind::Limit, click: ClickTarget::Limits }
    }

    #[test]
    fn a_click_finds_its_alert_and_a_closed_one_is_gone() {
        let mut t = AlertTable::new();
        t.insert(7, alert("a1"));
        assert_eq!(t.get(7), Some(&alert("a1")));
        assert_eq!(t.notification_of("a1"), Some(7));
        assert_eq!(t.get(8), None);
        assert_eq!(t.remove(7), Some(alert("a1")));
        assert_eq!(t.get(7), None);
    }

    #[test]
    fn the_same_alert_id_keeps_one_entry() {
        let mut t = AlertTable::new();
        t.insert(7, alert("a1"));
        t.insert(9, alert("a1"));
        assert_eq!(t.get(7), None);
        assert_eq!(t.notification_of("a1"), Some(9));
    }

    #[test]
    fn buttons_are_actions_after_the_default_one() {
        let b = vec![("more_time".to_string(), "5 more minutes".to_string())];
        assert_eq!(actions_with_buttons(true, &b), vec!["default", "Open", "more_time", "5 more minutes"]);
        assert_eq!(actions_with_buttons(true, &[]), actions(true));
        assert!(actions_with_buttons(false, &b).is_empty());
        assert_eq!(button_of_action("default"), None);
        assert_eq!(button_of_action("more_time"), Some("more_time".to_string()));
    }

    #[test]
    fn actions_only_where_the_server_has_them() {
        assert_eq!(actions(true), vec!["default", "Open"]);
        assert!(actions(false).is_empty());
        assert!(supports_actions(&["body".to_string(), "actions".to_string()]));
        assert!(!supports_actions(&["body".to_string()]));
    }
}
