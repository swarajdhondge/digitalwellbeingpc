//! The tray on KDE (spec 2.9): a StatusNotifierItem (`org.kde.StatusNotifierItem`) with its menu on the
//! `com.canonical.dbusmenu` interface, both on the session bus. Plasma shows the item in its system tray.
//!
//! The menu is the approved one of `crate::linux::tray_menu` (the same data and words as the Windows tray). A click on an
//! item, or on the icon, gives the event `TrayAction` or `TrayOpen`; the helper changes nothing itself.
//! The icon is the Pulse logo (`pulse`, installed in the icon theme by the packages); paused and attention use names from the
//! icon theme of the desktop. The same item serves GNOME when a tray host is there (Ubuntu's AppIndicator add-on).

use super::queue::Shared;
use super::tray_menu::{self, Choice, Entry};
use pulse_sys::SysEventKind;
use pulse_types::helper::{DoTrayState, TrayStatus};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use zbus::blocking::Connection;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{Array, Dict, OwnedObjectPath, OwnedValue, StructureBuilder, Value};

const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";

#[derive(Default)]
struct Model {
    status: Option<TrayStatus>,
    tooltip: String,
    entries: Vec<Entry>,
    revision: u32,
}

fn status_word(s: Option<TrayStatus>) -> &'static str {
    match s {
        Some(TrayStatus::Attention) => "NeedsAttention",
        _ => "Active",
    }
}

fn icon_name(s: Option<TrayStatus>) -> &'static str {
    match s {
        Some(TrayStatus::Paused) => "media-playback-pause",
        Some(TrayStatus::Attention) => "dialog-warning",
        // The Pulse logo: the packages install it as `pulse` in the icon theme (`installer/linux/stage.sh`).
        _ => "pulse",
    }
}

struct Item {
    model: Arc<Mutex<Model>>,
    shared: Arc<Shared>,
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn category(&self) -> String {
        "ApplicationStatus".to_string()
    }
    #[zbus(property)]
    fn id(&self) -> String {
        "pulse".to_string()
    }
    #[zbus(property)]
    fn title(&self) -> String {
        "Pulse".to_string()
    }
    #[zbus(property)]
    fn status(&self) -> String {
        status_word(self.model.lock().unwrap_or_else(|e| e.into_inner()).status).to_string()
    }
    #[zbus(property)]
    // The interface says `i` (int32), not `u`: the GNOME add-on logs an error for a `u`.
    fn window_id(&self) -> i32 {
        0
    }
    #[zbus(property)]
    fn icon_name(&self) -> String {
        icon_name(self.model.lock().unwrap_or_else(|e| e.into_inner()).status).to_string()
    }
    #[zbus(property)]
    fn attention_icon_name(&self) -> String {
        "dialog-warning".to_string()
    }
    #[zbus(property)]
    fn tool_tip(&self) -> (String, Vec<(i32, i32, Vec<u8>)>, String, String) {
        let tip = self.model.lock().unwrap_or_else(|e| e.into_inner()).tooltip.clone();
        (String::new(), Vec::new(), "Pulse".to_string(), tip)
    }
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from(MENU_PATH).expect("a valid object path")
    }

    /// A click on the icon: open Pulse.
    fn activate(&self, _x: i32, _y: i32) {
        self.shared.push_now(SysEventKind::TrayOpen);
    }
    fn secondary_activate(&self, _x: i32, _y: i32) {
        self.shared.push_now(SysEventKind::TrayOpen);
    }
    fn context_menu(&self, _x: i32, _y: i32) {}
    fn scroll(&self, _delta: i32, _orientation: String) {}

    #[zbus(signal)]
    async fn new_status(emitter: &SignalEmitter<'_>, status: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

struct Menu {
    model: Arc<Mutex<Model>>,
    shared: Arc<Shared>,
}

fn ov<'a, T: Into<Value<'a>>>(v: T) -> OwnedValue {
    OwnedValue::try_from(v.into()).expect("a value without a file descriptor")
}

/// The dbusmenu properties of one entry.
fn props(e: &Entry) -> HashMap<String, OwnedValue> {
    let mut p = HashMap::new();
    match e {
        Entry::Separator => {
            p.insert("type".to_string(), ov("separator"));
        }
        Entry::Header(t) => {
            p.insert("label".to_string(), ov(t.as_str()));
            p.insert("enabled".to_string(), ov(false));
        }
        Entry::Item { text, .. } => {
            p.insert("label".to_string(), ov(text.as_str()));
        }
    }
    p
}

/// The dbusmenu id of an entry: its position plus one (0 is the root).
fn entry_id(index: usize) -> i32 {
    i32::try_from(index + 1).unwrap_or(i32::MAX)
}

fn child(id: i32, e: &Entry) -> zbus::Result<OwnedValue> {
    let p: HashMap<String, Value<'_>> = props(e).into_iter().map(|(k, v)| (k, Value::from(v))).collect();
    let s = StructureBuilder::new()
        .append_field(Value::from(id))
        .append_field(Value::Dict(Dict::from(p)))
        .append_field(Value::Array(Array::from(Vec::<Value>::new())))
        .build()?;
    Ok(OwnedValue::try_from(Value::Structure(s))?)
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }
    #[zbus(property)]
    fn text_direction(&self) -> String {
        "ltr".to_string()
    }
    #[zbus(property)]
    fn status(&self) -> String {
        "normal".to_string()
    }
    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    fn get_layout(&self, _parent_id: i32, _depth: i32, _names: Vec<String>) -> zbus::fdo::Result<(u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>))> {
        let m = self.model.lock().unwrap_or_else(|e| e.into_inner());
        let mut children = Vec::new();
        for (i, e) in m.entries.iter().enumerate() {
            children.push(child(entry_id(i), e).map_err(|e| zbus::fdo::Error::Failed(format!("the menu layout: {e}")))?);
        }
        let mut root = HashMap::new();
        root.insert("children-display".to_string(), ov("submenu"));
        Ok((m.revision, (0, root, children)))
    }

    fn get_group_properties(&self, ids: Vec<i32>, _names: Vec<String>) -> Vec<(i32, HashMap<String, OwnedValue>)> {
        let m = self.model.lock().unwrap_or_else(|e| e.into_inner());
        ids.into_iter()
            .filter_map(|id| usize::try_from(id - 1).ok().and_then(|i| m.entries.get(i)).map(|e| (id, props(e))))
            .collect()
    }

    fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<OwnedValue> {
        let m = self.model.lock().unwrap_or_else(|e| e.into_inner());
        usize::try_from(id - 1)
            .ok()
            .and_then(|i| m.entries.get(i))
            .and_then(|e| props(e).remove(&name))
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs(format!("no property {name} on item {id}")))
    }

    fn event(&self, id: i32, event_id: String, _data: Value<'_>, _timestamp: u32) {
        if event_id != "clicked" {
            return;
        }
        let choice = {
            let m = self.model.lock().unwrap_or_else(|e| e.into_inner());
            usize::try_from(id - 1).ok().and_then(|i| m.entries.get(i)).and_then(|e| match e {
                Entry::Item { choice, .. } => Some(choice.clone()),
                _ => None,
            })
        };
        match choice {
            Some(Choice::Open) => self.shared.push_now(SysEventKind::TrayOpen),
            Some(Choice::OpenAt(page)) => self.shared.push_now(SysEventKind::TrayOpenAt(page)),
            Some(Choice::Action(action, confirm_id)) => self.shared.push_now(SysEventKind::TrayAction { action, confirm_id }),
            None => {}
        }
    }

    fn event_group(&self, events: Vec<(i32, String, Value<'_>, u32)>) -> Vec<i32> {
        for (id, event_id, data, ts) in events {
            self.event(id, event_id, data, ts);
        }
        Vec::new()
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }

    #[zbus(signal)]
    async fn layout_updated(emitter: &SignalEmitter<'_>, revision: u32, parent: i32) -> zbus::Result<()>;
}

/// True when the desktop has a tray host: a StatusNotifierWatcher on the session bus that says a host is registered (KDE; Ubuntu GNOME with its
/// AppIndicator add-on, which is on by default). Plain GNOME has none.
pub fn host_present() -> bool {
    let Ok(conn) = Connection::session() else { return false };
    watcher(&conn).and_then(|p| p.get_property::<bool>("IsStatusNotifierHostRegistered")).unwrap_or(false)
}

pub struct Tray {
    conn: Connection,
    model: Arc<Mutex<Model>>,
    /// The bus name of the item, given to the desktop's watcher with the first menu (see `set`).
    name: String,
    registered: Mutex<bool>,
}

impl Tray {
    /// Make the item. `Err` when there is no session bus or no StatusNotifierWatcher (a desktop without a tray). The item is given to the
    /// watcher at the first `do.tray_state` (see `set`), not here.
    pub fn start(shared: Arc<Shared>) -> Result<Tray, String> {
        let model = Arc::new(Mutex::new(Model::default()));
        let name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
        let conn = zbus::blocking::connection::Builder::session()
            .and_then(|b| b.name(name.clone()))
            .and_then(|b| b.serve_at(ITEM_PATH, Item { model: model.clone(), shared: shared.clone() }))
            .and_then(|b| b.serve_at(MENU_PATH, Menu { model: model.clone(), shared }))
            .and_then(|b| b.build())
            .map_err(|e| format!("the session bus, tray item {name}: {e}"))?;
        watcher(&conn)
            .and_then(|p| p.get_property::<bool>("IsStatusNotifierHostRegistered"))
            .map_err(|e| format!("the desktop has no tray watcher: {e}"))?;
        Ok(Tray { conn, model, name, registered: Mutex::new(false) })
    }

    /// `do.tray_state`: the new icon, tooltip and menu. The signals tell the tray to read them again.
    pub fn set(&self, c: &DoTrayState) -> Result<(), String> {
        let revision = {
            let mut m = self.model.lock().unwrap_or_else(|e| e.into_inner());
            m.status = Some(c.status);
            m.tooltip = c.tooltip.clone();
            m.entries = tray_menu::build(c, pulse_texts::resolve(&if c.language.is_empty() { pulse_texts::system_language() } else { c.language.clone() }));
            m.revision = m.revision.wrapping_add(1);
            m.revision
        };
        // The item is given to the watcher only now, with its menu filled: the GNOME add-on (AppIndicator) reads the menu once at the start and
        // never opens an empty one, so an item that was registered with an empty menu had a menu that could not be opened.
        {
            let mut registered = self.registered.lock().unwrap_or_else(|e| e.into_inner());
            if !*registered {
                watcher(&self.conn)
                    .and_then(|p| p.call::<_, _, ()>("RegisterStatusNotifierItem", &(self.name.as_str(),)))
                    .map_err(|e| format!("the tray item was not registered: {e}"))?;
                *registered = true;
            }
        }
        let os = self.conn.object_server();
        let item = os.interface::<_, Item>(ITEM_PATH).map_err(|e| format!("the tray item object: {e}"))?;
        let menu = os.interface::<_, Menu>(MENU_PATH).map_err(|e| format!("the tray menu object: {e}"))?;
        let status = status_word(Some(c.status));
        zbus::block_on(async {
            Item::new_status(item.signal_emitter(), status).await?;
            Item::new_icon(item.signal_emitter()).await?;
            Item::new_tool_tip(item.signal_emitter()).await?;
            Menu::layout_updated(menu.signal_emitter(), revision, 0).await
        })
        .map_err(|e| format!("the tray signals: {e}"))
    }
}

fn watcher(conn: &Connection) -> zbus::Result<zbus::blocking::Proxy<'_>> {
    zbus::blocking::Proxy::new(conn, "org.kde.StatusNotifierWatcher", "/StatusNotifierWatcher", "org.kde.StatusNotifierWatcher")
}
