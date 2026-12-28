//! Own dashboards (`spec/door.md` E.3): a dashboard is one HTML file that the service keeps in the data folder
//! (`dashboards/u<user>/<id>.html` and `index.json`). The service never runs it and never sends its text to a log. The shell
//! reads the active one with `dashboards.get` and shows it in the locked box; the box has no network and only read calls.

use super::calls::{parse, to_value};
use super::*;
use crate::errors::{CallResult, DoorError};
use pulse_types::dashboards::*;
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The most bytes of the JSON form of a file: one door line is 1 MiB (door A).
const MAX_JSON_BYTES: usize = 900_000;
/// A dashboard bigger than this stays on its own PC: one locked message is 1 MiB at most (spec/linking.md 5.1), and a file in a
/// message is escaped and padded.
pub(crate) const SYNC_MAX_BYTES: usize = 300_000;
/// How often the service looks for dashboards that a linked PC does not have yet, in ms.
pub(crate) const SYNC_EVERY_MS: i64 = 5_000;

#[derive(Serialize, Deserialize, Default)]
struct Index {
    #[serde(default)]
    active: Option<String>,
    #[serde(default)]
    items: Vec<Item>,
    /// Dashboards that a person removed on this PC and that were their own (not sent by another PC): the other PCs are told once
    /// (spec/linking.md 7.1), and a late copy of them is never kept again.
    #[serde(default)]
    gone: Vec<String>,
    /// Dashboards that a person refused or removed and that another PC had sent: this PC forgets them and tells nobody.
    #[serde(default)]
    refused: Vec<String>,
    /// For each linked PC (member id as 32 hex digits): the ids of the dashboards already sent to it, and the ids of the removals.
    #[serde(default)]
    sent: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    gone_sent: BTreeMap<String, Vec<String>>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Item {
    id: String,
    name: String,
    utc_ms: i64,
    offset_min: i32,
    bytes: u64,
    source: DashboardSource,
    /// The host of the address (`link`) or the label of the PC (`sync`).
    #[serde(default)]
    from: Option<String>,
    /// Another PC sent it and a person has not allowed it here yet.
    #[serde(default)]
    waiting: bool,
}

impl Item {
    fn info(&self) -> DashboardInfo {
        DashboardInfo {
            id: self.id.clone(),
            name: self.name.clone(),
            added: Stamp { utc_ms: self.utc_ms, offset_min: self.offset_min },
            bytes: self.bytes,
            source: self.source,
            from: self.from.clone(),
            waiting: self.waiting.then_some(true),
        }
    }
}

/// Check a name. It is shown to the person and in the confirm text, so no control character is allowed.
pub(crate) fn check_name(name: &str) -> Result<String, DoorError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(DoorError::bad_params("name_empty"));
    }
    if name.chars().count() > MAX_DASHBOARD_NAME_CHARS {
        return Err(DoorError::bad_params("name_too_long"));
    }
    if name.chars().any(char::is_control) {
        return Err(DoorError::bad_params("bad_name"));
    }
    Ok(name.to_string())
}

/// Check the file text: size, and that it looks like an HTML page. This is not a safety check (the box is the safety:
/// no network, read calls only); it stops a wrong file, for example a picture, from becoming a dashboard.
pub(crate) fn check_html(html: &str) -> Result<(), DoorError> {
    if html.len() > MAX_DASHBOARD_BYTES || serde_json::to_string(html).map_or(true, |j| j.len() > MAX_JSON_BYTES) {
        return Err(DoorError::bad_params("too_big"));
    }
    let head: String = html.chars().take(2000).collect::<String>().to_ascii_lowercase();
    if html.contains('\0') || !(head.contains("<html") || head.contains("<!doctype")) {
        return Err(DoorError::bad_params("not_html"));
    }
    Ok(())
}

/// Check the parameters of `dashboards.propose` (nothing is kept here).
pub(crate) fn check_propose(p: &DashboardsProposeParams) -> Result<(), DoorError> {
    check_name(&p.name)?;
    check_html(&p.html)
}

impl Brain {
    fn dashboards_dir(&self) -> PathBuf {
        self.data_dir.join("dashboards").join(format!("u{}", self.user.store_id))
    }

    fn dashboards_fault(&self, what: &str, e: &std::io::Error) -> DoorError {
        self.log.error(&format!("dashboards: {what}"), Some(e));
        DoorError::internal()
    }

    fn read_index(&self) -> Result<Index, DoorError> {
        let path = self.dashboards_dir().join("index.json");
        match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Index>(&text) {
                Ok(mut i) => {
                    // An active id that no file holds is not active.
                    if i.active.as_ref().is_some_and(|a| !i.items.iter().any(|x| &x.id == a)) {
                        i.active = None;
                    }
                    Ok(i)
                }
                Err(e) => {
                    // A damaged list is not a reason to stop the service: our main screen shows, and the list is empty.
                    self.log.error(&format!("dashboards: the list is damaged ({e})"), None);
                    Ok(Index::default())
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Index::default()),
            Err(e) => Err(self.dashboards_fault("could not read the list", &e)),
        }
    }

    fn write_index(&self, index: &Index) -> Result<(), DoorError> {
        let dir = self.dashboards_dir();
        let text = serde_json::to_string_pretty(index).map_err(|_| DoorError::internal())?;
        write_file(&dir, "index.json", text.as_bytes()).map_err(|e| self.dashboards_fault("could not write the list", &e))
    }

    fn list_of(index: &Index) -> DashboardsResult {
        DashboardsResult { dashboards: index.items.iter().map(Item::info).collect(), active_id: index.active.clone() }
    }

    pub(crate) fn dashboards_list(&self) -> CallResult {
        to_value(&Self::list_of(&self.read_index()?))
    }

    pub(crate) fn dashboards_get(&self, params: Value) -> CallResult {
        let p: DashboardsGetParams = parse(params)?;
        let index = self.read_index()?;
        let item = index.items.iter().find(|i| i.id == p.id).ok_or_else(|| DoorError::bad_params("unknown_dashboard"))?;
        let html = match std::fs::read_to_string(self.dashboards_dir().join(file_name(&item.id))) {
            Ok(h) => h,
            Err(e) => return Err(self.dashboards_fault("could not read a file", &e)),
        };
        to_value(&DashboardsGetResult { id: item.id.clone(), name: item.name.clone(), html })
    }

    fn keep(&mut self, name: &str, html: &str, source: DashboardSource, from: Option<String>, m: Moment) -> CallResult {
        let id = crate::os::random_hex(8).map_err(|e| self.dashboards_fault("no random id", &e))?;
        self.keep_as(id, name, html, source, from, false, m)
    }

    #[allow(clippy::too_many_arguments)]
    fn keep_as(&mut self, id: String, name: &str, html: &str, source: DashboardSource, from: Option<String>, waiting: bool, m: Moment) -> CallResult {
        let name = check_name(name)?;
        check_html(html)?;
        let mut index = self.read_index()?;
        if index.items.len() >= MAX_DASHBOARDS {
            return Err(DoorError::bad_params("too_many"));
        }
        write_file(&self.dashboards_dir(), &file_name(&id), html.as_bytes()).map_err(|e| self.dashboards_fault("could not write a file", &e))?;
        let item = Item { id, name, utc_ms: m.utc_ms, offset_min: m.offset_min, bytes: html.len() as u64, source, from, waiting };
        let info = item.info();
        index.items.push(item);
        if let Err(e) = self.write_index(&index) {
            // The list does not hold the file, so the file is not kept either.
            let _ = std::fs::remove_file(self.dashboards_dir().join(file_name(&info.id)));
            return Err(e);
        }
        to_value(&info)
    }

    pub(crate) fn dashboards_add(&mut self, p: DashboardsAddParams, m: Moment) -> CallResult {
        let path = Path::new(&p.path);
        let html = match p.html {
            // The shell read the file with the rights of the person. The service opens nothing.
            Some(html) => {
                if html.len() > MAX_DASHBOARD_BYTES {
                    return Err(DoorError::bad_params("too_big"));
                }
                html
            }
            None => {
                // The service runs as SYSTEM or root here: a path that a person names would be read with those rights, and the
                // answers would tell which files exist. The shell sends `html` instead (compare `data.export`).
                if self.run_mode == RunMode::System {
                    return Err(DoorError::not_allowed("path_not_in_system_mode"));
                }
                // Read at most one byte more than the limit: a huge file is refused without reading all of it.
                let mut bytes = Vec::new();
                {
                    use std::io::Read;
                    let file = std::fs::File::open(path).map_err(|e| self.add_fault(&e))?;
                    file.take(MAX_DASHBOARD_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|e| self.add_fault(&e))?;
                }
                if bytes.len() > MAX_DASHBOARD_BYTES {
                    return Err(DoorError::bad_params("too_big"));
                }
                String::from_utf8(bytes).map_err(|_| DoorError::bad_params("not_html"))?
            }
        };
        let name = match p.name {
            Some(n) => n,
            None => path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
        };
        self.keep(&name, &html, DashboardSource::File, None, m)
    }

    fn add_fault(&self, e: &std::io::Error) -> DoorError {
        self.log.info(&format!("dashboards: could not read the picked file ({:?})", e.kind()));
        DoorError::bad_params("file_unreadable")
    }

    pub(crate) fn dashboards_propose(&mut self, p: DashboardsProposeParams, m: Moment) -> CallResult {
        self.keep(&p.name, &p.html, DashboardSource::Ai, None, m)
    }

    ///: the shell downloaded the file once, and a person saw the source and the size and said yes. The service never
    /// downloads anything.
    pub(crate) fn dashboards_add_link(&mut self, p: DashboardsAddLinkParams, m: Moment) -> CallResult {
        let from = p.from.trim().to_string();
        if from.is_empty() || from.chars().count() > 255 || from.chars().any(char::is_control) {
            return Err(DoorError::bad_field("bad_from", "from"));
        }
        self.keep(&p.name, &p.html, DashboardSource::Link, Some(from), m)
    }

    /// A person allows a dashboard that another PC sent: from now on it can be shown here.
    pub(crate) fn dashboards_approve(&mut self, p: DashboardsApproveParams) -> CallResult {
        let mut index = self.read_index()?;
        let item = index.items.iter_mut().find(|i| i.id == p.id).ok_or_else(|| DoorError::bad_params("unknown_dashboard"))?;
        item.waiting = false;
        self.write_index(&index)?;
        to_value(&Self::list_of(&index))
    }

    pub(crate) fn dashboards_activate(&mut self, p: DashboardsActivateParams) -> CallResult {
        let mut index = self.read_index()?;
        if let Some(id) = &p.id {
            match index.items.iter().find(|i| &i.id == id) {
                None => return Err(DoorError::bad_params("unknown_dashboard")),
                // A dashboard of another PC runs here only after a person said yes on this PC.
                Some(i) if i.waiting => return Err(DoorError::bad_params("not_approved")),
                Some(_) => {}
            }
        }
        index.active = p.id;
        self.write_index(&index)?;
        to_value(&Self::list_of(&index))
    }

    pub(crate) fn dashboards_remove(&mut self, p: DashboardsRemoveParams) -> CallResult {
        let mut index = self.read_index()?;
        let before = index.items.len();
        let was = index.items.iter().find(|i| i.id == p.id).map(|i| i.source);
        index.items.retain(|i| i.id != p.id);
        let removed = index.items.len() != before;
        if removed {
            // A dashboard of this PC's own is removed on the linked PCs too; one that another PC sent is only forgotten here.
            if was == Some(DashboardSource::Sync) {
                index.refused.push(p.id.clone());
            } else {
                index.gone.push(p.id.clone());
            }
            if index.active.as_deref() == Some(p.id.as_str()) {
                index.active = None;
            }
            // The list first: a file without an entry is harmless, an entry without a file is not.
            self.write_index(&index)?;
            if let Err(e) = std::fs::remove_file(self.dashboards_dir().join(file_name(&p.id))) {
                self.log.error("dashboards: could not delete a file", Some(&e));
            }
        }
        to_value(&DashboardsRemoveResult { removed })
    }
}

fn file_name(id: &str) -> String {
    format!("{id}.html")
}

/// Write a file by a new file and a rename, so a stop in the middle leaves the old file.
fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{name}.new"));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, dir.join(name))
}

fn is_dashboard_id(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Dashboards between the PCs of one person (spec/linking.md 7.1). A dashboard goes to every active PC of kind `self`
/// as a locked note, once for each PC. It arrives there as `waiting`: it cannot be shown until a person says yes on that PC.
impl Brain {
    /// Send the dashboards and the removals that a linked PC of the same person does not have yet. True when something was queued.
    pub(crate) fn dashboards_sync_step(&mut self, uuid: &[u8; 16], now_ms: i64) -> bool {
        let members = match pulse_link::member_infos(&self.store) {
            Ok(v) => v,
            Err(e) => {
                self.log.error("dashboards: could not read the linked PCs", Some(&e));
                return false;
            }
        };
        let peers: Vec<_> = members.iter().filter(|m| m.state == pulse_link::MemberState::Active && m.kind == pulse_link::Kind::SelfLink).collect();
        if peers.is_empty() {
            return false;
        }
        let Ok(mut index) = self.read_index() else { return false };
        let own_label = pulse_link::this_pc_label(&self.store).unwrap_or_default();
        let (mut changed, mut did) = (false, false);
        for p in peers {
            let key = pulse_link::member_hex(&p.member_id);
            let sent = index.sent.get(&key).cloned().unwrap_or_default();
            let todo: Vec<Item> = index.items.iter().filter(|i| i.source != DashboardSource::Sync && i.bytes as usize <= SYNC_MAX_BYTES && !sent.contains(&i.id)).cloned().collect();
            for it in todo {
                let html = match std::fs::read_to_string(self.dashboards_dir().join(file_name(&it.id))) {
                    Ok(h) => h,
                    Err(e) => {
                        self.log.error("dashboards: could not read a file to send", Some(&e));
                        continue;
                    }
                };
                let note = json!({ "t": "dashboard", "v": 1, "id": it.id, "name": it.name, "html": html, "pc": own_label });
                match pulse_link::seal_note(&self.store, uuid, &p.member_id, &note, now_ms) {
                    Ok(env) => {
                        if self.link_send_env(uuid, &env) {
                            index.sent.entry(key.clone()).or_default().push(it.id.clone());
                            (changed, did) = (true, true);
                        }
                    }
                    Err(e) => self.log.error("dashboards: could not lock a dashboard for a linked PC", Some(&e)),
                }
            }
            let gone_sent = index.gone_sent.get(&key).cloned().unwrap_or_default();
            for id in index.gone.clone().into_iter().filter(|g| !gone_sent.contains(g)) {
                let note = json!({ "t": "dashboard_gone", "v": 1, "id": id });
                match pulse_link::seal_note(&self.store, uuid, &p.member_id, &note, now_ms) {
                    Ok(env) => {
                        if self.link_send_env(uuid, &env) {
                            index.gone_sent.entry(key.clone()).or_default().push(id);
                            (changed, did) = (true, true);
                        }
                    }
                    Err(e) => self.log.error("dashboards: could not lock a removal for a linked PC", Some(&e)),
                }
            }
        }
        if changed {
            if let Err(e) = self.write_index(&index) {
                self.log.warning(&format!("dashboards: could not keep what was sent ({:?})", e.code));
            }
        }
        did
    }

    /// A note from a linked PC. Only a PC of the same person (`self`) may send one; anything else is refused.
    pub(crate) fn dashboards_from_note(&mut self, from: &[u8; 16], kind: pulse_link::Kind, body: &Value, m: Moment) -> Result<(), DoorError> {
        if kind != pulse_link::Kind::SelfLink {
            return Err(DoorError::not_allowed("not_self"));
        }
        let text = |k: &str| body.get(k).and_then(Value::as_str);
        let id = text("id").filter(|i| is_dashboard_id(i)).ok_or_else(|| DoorError::bad_params("note"))?.to_string();
        let mut index = self.read_index()?;
        match text("t") {
            Some("dashboard") => {
                let (name, html) = (text("name").ok_or_else(|| DoorError::bad_params("note"))?, text("html").ok_or_else(|| DoorError::bad_params("note"))?);
                if html.len() > SYNC_MAX_BYTES {
                    return Err(DoorError::bad_params("too_big"));
                }
                // Known, removed there, or refused here: nothing to keep. A copy never changes (a new file is a new id).
                if index.items.iter().any(|i| i.id == id) || index.gone.contains(&id) || index.refused.contains(&id) {
                    return Ok(());
                }
                let label = pulse_link::member_infos(&self.store)
                    .ok()
                    .and_then(|v| v.into_iter().find(|x| &x.member_id == from).map(|x| x.label))
                    .filter(|l| !l.is_empty())
                    .unwrap_or_else(|| "another PC".to_string());
                self.keep_as(id, name, html, DashboardSource::Sync, Some(label), true, m).map(|_| ())
            }
            Some("dashboard_gone") => {
                let before = index.items.len();
                index.items.retain(|i| i.id != id);
                if index.items.len() != before {
                    if index.active.as_deref() == Some(id.as_str()) {
                        index.active = None;
                    }
                    if let Err(e) = std::fs::remove_file(self.dashboards_dir().join(file_name(&id))) {
                        self.log.error("dashboards: could not delete a file", Some(&e));
                    }
                }
                if !index.refused.contains(&id) {
                    index.refused.push(id);
                }
                self.write_index(&index)
            }
            _ => Err(DoorError::bad_params("note")),
        }
    }
}
