//! Alerts through `org.freedesktop.Notifications` on the session bus (spec 2.8). The notification carries a default
//! action; a click on it gives `ActionInvoked`, and the table of [`AlertTable`] finds the alert, its kind and its
//! click target. The helper then opens the screen shell with the target.

use super::queue::Shared;
use crate::alert::{self, AlertRef, AlertTable};
use pulse_sys::SysEventKind;
use pulse_types::helper::{CommandOutcome, DoClearAlert, DoShowAlert};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::message::Type as MsgType;
use zbus::zvariant::Value;
use zbus::MatchRule;

const NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

pub struct Notifier {
    conn: Connection,
    table: Arc<Mutex<AlertTable>>,
    shared: Arc<Shared>,
    supports_actions: bool,
}

impl Notifier {
    /// Connect to the session bus, ask the server what it can do, and listen for clicks. `Err` when there is no
    /// notification server.
    pub fn start(shared: Arc<Shared>) -> Result<Notifier, String> {
        let conn = Connection::session().map_err(|e| format!("the session bus is not there: {e}"))?;
        let proxy = Proxy::new(&conn, NAME, PATH, NAME).map_err(|e| format!("notification proxy: {e}"))?;
        let caps: Vec<String> =
            proxy.call("GetCapabilities", &()).map_err(|e| format!("no notification server answers: {e}"))?;
        let supports_actions = alert::supports_actions(&caps);
        let table = Arc::new(Mutex::new(AlertTable::new()));

        let rule = MatchRule::builder()
            .msg_type(MsgType::Signal)
            .interface(NAME.to_owned())
            .and_then(|b| b.path(PATH.to_owned()))
            .map(|b| b.build())
            .map_err(|e| format!("notification rule: {e}"))?;
        let iter = MessageIterator::for_match_rule(rule, &conn, None).map_err(|e| format!("listen for clicks: {e}"))?;
        let (t, s) = (table.clone(), shared.clone());
        std::thread::Builder::new()
            .name("pulse-notify".into())
            .spawn(move || {
                for msg in iter {
                    if s.stopping() {
                        return;
                    }
                    let Ok(m) = msg else {
                        eprintln!("pulse-sys-linux: the notification stream failed");
                        return;
                    };
                    let member = m.header().member().map(|n| n.to_string()).unwrap_or_default();
                    match member.as_str() {
                        "ActionInvoked" => {
                            let Ok((id, key)) = m.body().deserialize::<(u32, String)>() else {
                                eprintln!("pulse-sys-linux: an ActionInvoked signal with a body that is not (uint32, string) was ignored");
                                continue;
                            };
                            let found = t.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned();
                            match found {
                                Some(a) => s.push_now(SysEventKind::AlertClicked {
                                    alert_id: a.alert_id,
                                    kind: a.kind,
                                    click: a.click,
                                    button: alert::button_of_action(&key),
                                }),
                                None => eprintln!("pulse-sys-linux: a click on notification {id}, which this helper did not show"),
                            }
                        }
                        "NotificationClosed" => {
                            if let Ok((id, _reason)) = m.body().deserialize::<(u32, u32)>() {
                                t.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
                            }
                        }
                        _ => {}
                    }
                }
            })
            .map_err(|e| format!("the notification thread did not start: {e}"))?;
        Ok(Notifier { conn, table, shared, supports_actions })
    }

    /// Whether a click can reach Pulse on this server.
    pub fn supports_actions(&self) -> bool {
        self.supports_actions
    }

    fn proxy(&self) -> Result<Proxy<'_>, zbus::Error> {
        Proxy::new(&self.conn, NAME, PATH, NAME)
    }

    fn result(&self, command_id: u64, outcome: CommandOutcome, detail: String) {
        self.shared.push_now(SysEventKind::CommandResult { command_id, outcome, detail });
    }

    pub fn show(&self, c: DoShowAlert) -> Result<(), String> {
        let proxy = self.proxy().map_err(|e| e.to_string())?;
        let replaces = self.table.lock().unwrap_or_else(|e| e.into_inner()).notification_of(&c.alert_id).unwrap_or(0);
        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        hints.insert("desktop-entry", Value::from(alert::DESKTOP_ENTRY));
        hints.insert("suppress-sound", Value::from(!c.sound));
        let buttons: Vec<(String, String)> = c.buttons.iter().map(|b| (b.id.clone(), b.text.clone())).collect();
        let actions = alert::actions_with_buttons(self.supports_actions, &buttons);
        let sent: Result<u32, zbus::Error> = proxy.call(
            "Notify",
            &(alert::APP_NAME, replaces, "", c.title.as_str(), c.body.as_str(), actions, hints, -1i32),
        );
        match sent {
            Ok(id) => {
                self.table
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(id, AlertRef { alert_id: c.alert_id, kind: c.kind, click: c.click });
                self.result(c.command_id, CommandOutcome::Done, String::new());
                Ok(())
            }
            Err(e) => {
                let text = format!("the notification server refused the alert: {e}");
                self.result(c.command_id, CommandOutcome::Failed, text.clone());
                Err(text)
            }
        }
    }

    pub fn clear(&self, c: DoClearAlert) -> Result<(), String> {
        let id = self.table.lock().unwrap_or_else(|e| e.into_inner()).notification_of(&c.alert_id);
        let Some(id) = id else {
            // Nothing to remove: the alert is gone already. That is the wanted state.
            self.result(c.command_id, CommandOutcome::Done, String::new());
            return Ok(());
        };
        let proxy = self.proxy().map_err(|e| e.to_string())?;
        match proxy.call::<_, _, ()>("CloseNotification", &(id,)) {
            Ok(()) => {
                self.table.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
                self.result(c.command_id, CommandOutcome::Done, String::new());
                Ok(())
            }
            Err(e) => {
                let text = format!("the notification server would not close the alert: {e}");
                self.result(c.command_id, CommandOutcome::Failed, text.clone());
                Err(text)
            }
        }
    }
}
