//! Alerts as Windows notifications (toasts), through the API that is built into Windows (WinRT,
//! `Windows.UI.Notifications`), with no extra package ("fixed"). `windows-sys` has no WinRT, so the four
//! imports of `combase.dll` and the few interface tables are written by hand here (plan section 10: no `windows`
//! crate).
//!
//! How a click works, as in 2.x (the toolkit does the same): the app has an identity (an AppUserModelId) with a
//! COM activator. Windows hands every click on one of our toasts to that activator, also when the toast has left the
//! screen and sits in the Notification Center, and starts the helper first when it is not running
//! (`pulse-helper.exe -ToastActivated`). The toast carries the alert id, the kind and the click target in its
//! `launch` text, so a click works after a restart of the service (door E.5).
//!
//! The identity is written to the registry of the current user, as the toolkit does for an app that has no
//! package: `HKCU\Software\Classes\AppUserModelId\<id>` and `HKCU\Software\Classes\CLSID\<activator>`.
//! A Store package has its own identity: the manifest declares the notification identity and the activator
//! (`desktop:ToastNotificationActivation`), so in a package the helper writes nothing under `HKCU\Software\Classes`, sets no
//! identity of its own, and makes the notifier with no id (`CreateToastNotifier`).

use super::com::{ComGuard, Hresult, Iface, failed, guid, hr_text, slot};
use super::process::wide;
use super::ui::Shared;
use crate::alert::{parse_launch_button, toast_xml};
use pulse_sys::SysEventKind;
use pulse_types::model::{AlertKind, ClickTarget};
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::{null, null_mut};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use windows_sys::core::GUID;
use windows_sys::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoRegisterClassObject, CoRevokeClassObject};
use windows_sys::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegSetValueExW};
use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;

/// The identity of Pulse for notifications. Stage 2 (the installer and the Store package) may change it.
pub const APP_USER_MODEL_ID: &str = "Pulse.Pulse3";
const DISPLAY_NAME: &str = "Pulse";
/// The COM class that Windows calls for a click (`INotificationActivationCallback`).
const ACTIVATOR_CLSID: GUID = guid(0x7C5A0E3B, 0x2D41, 0x4F6A, [0x9B, 0x1E, 0x58, 0x3D, 0x0A, 0x6C, 0xF2, 0x94]);
const ACTIVATOR_CLSID_TEXT: &str = "{7C5A0E3B-2D41-4F6A-9B1E-583D0A6CF294}";
/// The argument that Windows gives the program when it starts it for a click on a toast that has left the screen.
pub const ACTIVATED_ARG: &str = "-ToastActivated";

const IID_IUNKNOWN: GUID = guid(0, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
const IID_ICLASS_FACTORY: GUID = guid(1, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
const IID_INOTIFICATION_ACTIVATION_CALLBACK: GUID = guid(0x53E31837, 0x6600, 0x4A81, [0x93, 0x95, 0x75, 0xCF, 0xFE, 0x74, 0x6F, 0x94]);
const IID_ITOAST_NOTIFICATION_MANAGER_STATICS: GUID = guid(0x50AC103F, 0xD235, 0x4598, [0xBB, 0xEF, 0x98, 0xFE, 0x4D, 0x1A, 0x3A, 0xD4]);
const IID_ITOAST_NOTIFICATION_FACTORY: GUID = guid(0x04124B20, 0x82C6, 0x4229, [0xB1, 0x09, 0xFD, 0x9E, 0xD4, 0x66, 0x2B, 0x53]);
const IID_IXML_DOCUMENT_IO: GUID = guid(0x6CD0E74E, 0xEE65, 0x4489, [0x9E, 0xBF, 0xCA, 0x43, 0xE8, 0x7B, 0xA6, 0x37]);
const IID_IXML_DOCUMENT: GUID = guid(0xF7F3A506, 0x1E87, 0x42D6, [0xBC, 0xFB, 0xB8, 0xC8, 0x09, 0xFA, 0x54, 0x94]);

const CLASS_TOAST_MANAGER: &str = "Windows.UI.Notifications.ToastNotificationManager";
const CLASS_TOAST: &str = "Windows.UI.Notifications.ToastNotification";
const CLASS_XML_DOCUMENT: &str = "Windows.Data.Xml.Dom.XmlDocument";

const E_NOINTERFACE: i32 = 0x8000_4002_u32 as i32;
const CLASS_E_NOAGGREGATION: i32 = 0x8004_0110_u32 as i32;
const REGCLS_MULTIPLEUSE: u32 = 1;

#[link(name = "combase", kind = "raw-dylib")]
unsafe extern "system" {
    fn RoGetActivationFactory(class_id: *mut c_void, iid: *const GUID, factory: *mut *mut c_void) -> Hresult;
    fn RoActivateInstance(class_id: *mut c_void, instance: *mut *mut c_void) -> Hresult;
    fn WindowsCreateString(source: *const u16, length: u32, string: *mut *mut c_void) -> Hresult;
    fn WindowsDeleteString(string: *mut c_void) -> Hresult;
}

/// A WinRT string, freed when dropped.
struct HString(*mut c_void);

impl HString {
    fn new(text: &str) -> Result<HString, Hresult> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut h: *mut c_void = null_mut();
        // SAFETY: `units` holds `len` units; `h` is a valid out pointer.
        let hr = unsafe { WindowsCreateString(units.as_ptr(), units.len() as u32, &mut h) };
        if failed(hr) { Err(hr) } else { Ok(HString(h)) }
    }
}

impl Drop for HString {
    fn drop(&mut self) {
        // SAFETY: the string was made by WindowsCreateString and is freed once.
        unsafe { WindowsDeleteString(self.0) };
    }
}

fn activation_factory(class: &str, iid: &GUID) -> Result<Iface, String> {
    let name = HString::new(class).map_err(|hr| format!("{class}: {}", hr_text(hr)))?;
    let mut f: *mut c_void = null_mut();
    // SAFETY: valid HSTRING, IID and out pointer.
    let hr = unsafe { RoGetActivationFactory(name.0, iid, &mut f) };
    if failed(hr) || f.is_null() { Err(format!("{class}: {}", hr_text(hr))) } else { Ok(Iface(f)) }
}

// ---------------------------------------------------------------------------------------------------------------
// The COM activator: Windows calls `Activate` when a person clicks a toast.

static ACTIVATION_SINK: OnceLock<Arc<Shared>> = OnceLock::new();

#[repr(C)]
struct ObjectWithTable<T: 'static> {
    table: &'static T,
}

#[repr(C)]
struct FactoryTable {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> Hresult,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    create_instance: unsafe extern "system" fn(*mut c_void, *mut c_void, *const GUID, *mut *mut c_void) -> Hresult,
    lock_server: unsafe extern "system" fn(*mut c_void, i32) -> Hresult,
}

#[repr(C)]
struct ActivatorTable {
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> Hresult,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    activate: unsafe extern "system" fn(*mut c_void, *const u16, *const u16, *const c_void, u32) -> Hresult,
}

static FACTORY_TABLE: FactoryTable = FactoryTable {
    query_interface: factory_query_interface,
    add_ref: static_add_ref,
    release: static_release,
    create_instance: factory_create_instance,
    lock_server: factory_lock_server,
};
static ACTIVATOR_TABLE: ActivatorTable = ActivatorTable {
    query_interface: activator_query_interface,
    add_ref: static_add_ref,
    release: static_release,
    activate: activator_activate,
};
static FACTORY: ObjectWithTable<FactoryTable> = ObjectWithTable { table: &FACTORY_TABLE };
static ACTIVATOR: ObjectWithTable<ActivatorTable> = ObjectWithTable { table: &ACTIVATOR_TABLE };

fn same_guid(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

// The two objects live for the whole process, so counting references is not needed.
unsafe extern "system" fn static_add_ref(_this: *mut c_void) -> u32 {
    2
}
unsafe extern "system" fn static_release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn factory_query_interface(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> Hresult {
    // SAFETY: COM gives valid pointers.
    unsafe {
        if same_guid(&*iid, &IID_IUNKNOWN) || same_guid(&*iid, &IID_ICLASS_FACTORY) {
            *out = this;
            0
        } else {
            *out = null_mut();
            E_NOINTERFACE
        }
    }
}

unsafe extern "system" fn factory_create_instance(_this: *mut c_void, outer: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> Hresult {
    // SAFETY: COM gives valid pointers.
    unsafe {
        *out = null_mut();
        if !outer.is_null() {
            return CLASS_E_NOAGGREGATION;
        }
        activator_query_interface(&ACTIVATOR as *const _ as *mut c_void, iid, out)
    }
}

unsafe extern "system" fn factory_lock_server(_this: *mut c_void, _lock: i32) -> Hresult {
    0
}

unsafe extern "system" fn activator_query_interface(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> Hresult {
    // SAFETY: COM gives valid pointers.
    unsafe {
        if same_guid(&*iid, &IID_IUNKNOWN) || same_guid(&*iid, &IID_INOTIFICATION_ACTIVATION_CALLBACK) {
            *out = this;
            0
        } else {
            *out = null_mut();
            E_NOINTERFACE
        }
    }
}

/// Read a NUL-terminated UTF-16 string from Windows, or an empty text for a null pointer.
///
/// # Safety
/// `p` is null or points to a NUL-terminated UTF-16 string.
unsafe fn text_at(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0;
    // SAFETY: by the contract above; the length is capped.
    unsafe {
        while *p.add(n) != 0 && n < 4096 {
            n += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
    }
}

/// `INotificationActivationCallback::Activate`: a click. Runs on a COM thread, never on a thread of ours.
unsafe extern "system" fn activator_activate(_this: *mut c_void, _app_id: *const u16, args: *const u16, _data: *const c_void, _count: u32) -> Hresult {
    // SAFETY: Windows gives a NUL-terminated string.
    let text = unsafe { text_at(args) };
    match (parse_launch_button(&text), ACTIVATION_SINK.get()) {
        (Some((alert_id, kind, click, button)), Some(shared)) => {
            shared.push_now(SysEventKind::AlertClicked { alert_id, kind, click, button });
        }
        (None, _) => eprintln!("pulse-helper: a click came with an argument that Pulse did not write"),
        (_, None) => eprintln!("pulse-helper: a click came before the helper was ready"),
    }
    0
}

// ---------------------------------------------------------------------------------------------------------------
// The identity in the registry

fn set_reg_text(key: HKEY, name: Option<&str>, value: &str) -> Result<(), String> {
    let name_w = name.map(wide);
    let value_w = wide(value);
    // SAFETY: `value_w` holds `len` bytes of UTF-16 with the NUL; the name is NUL-terminated or null (the default value).
    let rc = unsafe {
        RegSetValueExW(
            key,
            name_w.as_ref().map_or(null(), |n| n.as_ptr()),
            0,
            REG_SZ,
            value_w.as_ptr().cast(),
            (value_w.len() * 2) as u32,
        )
    };
    if rc == 0 { Ok(()) } else { Err(format!("registry value could not be written (error {rc})")) }
}

fn create_key(path: &str) -> Result<HKEY, String> {
    let mut key: HKEY = null_mut();
    let path_w = wide(path);
    // SAFETY: valid NUL-terminated path and out pointer.
    let rc = unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, path_w.as_ptr(), 0, null(), 0, KEY_WRITE, null(), &mut key, null_mut()) };
    if rc == 0 { Ok(key) } else { Err(format!("registry key {path} could not be made (error {rc})")) }
}

/// Write the identity of Pulse for notifications. It is the same every time, so it is written at every start.
pub fn register_identity() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("the helper path is not known: {e}"))?;
    let command = format!("\"{}\" {ACTIVATED_ARG}", exe.display());
    let aumid = create_key(&format!("Software\\Classes\\AppUserModelId\\{APP_USER_MODEL_ID}"))?;
    let r = set_reg_text(aumid, Some("DisplayName"), DISPLAY_NAME).and_then(|_| set_reg_text(aumid, Some("CustomActivator"), ACTIVATOR_CLSID_TEXT));
    // SAFETY: the key was made above.
    unsafe { RegCloseKey(aumid) };
    r?;
    let server = create_key(&format!("Software\\Classes\\CLSID\\{ACTIVATOR_CLSID_TEXT}\\LocalServer32"))?;
    let r = set_reg_text(server, None, &command);
    // SAFETY: the key was made above.
    unsafe { RegCloseKey(server) };
    r
}

// ---------------------------------------------------------------------------------------------------------------
// The toaster: one thread with COM in MTA mode. It shows and hides toasts, and holds the registration of the activator.

enum Job {
    Show { command_id: u64, alert_id: String, kind: AlertKind, click: ClickTarget, title: String, body: String, sound: bool, buttons: Vec<(String, String)> },
    Hide { command_id: u64, alert_id: String },
}

pub(crate) struct Toaster {
    tx: Option<Sender<Job>>,
    join: Option<JoinHandle<()>>,
}

struct Toasts {
    notifier: Iface,
    factory: Iface,
    manager_is_ok: bool,
    shown: HashMap<String, Iface>,
}

impl Toaster {
    pub fn start(shared: Arc<Shared>) -> Result<Toaster, String> {
        let _ = ACTIVATION_SINK.set(shared.clone());
        let packaged = super::package::is_packaged();
        if !packaged {
            register_identity()?;
            let id = wide(APP_USER_MODEL_ID);
            // SAFETY: NUL-terminated string.
            let hr = unsafe { SetCurrentProcessExplicitAppUserModelID(id.as_ptr()) };
            if failed(hr) {
                return Err(format!("the notification identity could not be set ({})", hr_text(hr)));
            }
        }
        let (tx, rx) = mpsc::channel::<Job>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let join = std::thread::Builder::new()
            .name("pulse-toast".into())
            .spawn(move || {
                let _com = match ComGuard::init() {
                    Ok(g) => g,
                    Err(hr) => {
                        let _ = ready_tx.send(Err(format!("COM did not start ({})", hr_text(hr))));
                        return;
                    }
                };
                // The activator: Windows calls it for a click. Registered for the whole life of the thread.
                let mut cookie = 0u32;
                // SAFETY: FACTORY is a static COM object of the layout COM needs; the cookie is revoked below.
                let hr = unsafe {
                    CoRegisterClassObject(&ACTIVATOR_CLSID, (&FACTORY as *const ObjectWithTable<FactoryTable>).cast_mut().cast(), CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE, &mut cookie)
                };
                if failed(hr) {
                    let _ = ready_tx.send(Err(format!("the click handler could not be registered ({})", hr_text(hr))));
                    return;
                }
                let mut toasts = match Toasts::new(packaged) {
                    Ok(t) => t,
                    Err(text) => {
                        // SAFETY: registered above.
                        unsafe { CoRevokeClassObject(cookie) };
                        let _ = ready_tx.send(Err(text));
                        return;
                    }
                };
                let _ = ready_tx.send(Ok(()));
                while let Ok(job) = rx.recv() {
                    toasts.run(job, &shared);
                }
                // SAFETY: registered above.
                unsafe { CoRevokeClassObject(cookie) };
            })
            .map_err(|e| format!("the notification thread did not start: {e}"))?;
        ready_rx.recv().map_err(|_| "the notification thread ended at once".to_string())??;
        Ok(Toaster { tx: Some(tx), join: Some(join) })
    }

    pub fn show(&self, command_id: u64, alert_id: String, kind: AlertKind, click: ClickTarget, title: String, body: String, sound: bool, buttons: Vec<(String, String)>) -> bool {
        self.tx.as_ref().is_some_and(|t| t.send(Job::Show { command_id, alert_id, kind, click, title, body, sound, buttons }).is_ok())
    }

    pub fn hide(&self, command_id: u64, alert_id: String) -> bool {
        self.tx.as_ref().is_some_and(|t| t.send(Job::Hide { command_id, alert_id }).is_ok())
    }
}

impl Drop for Toaster {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl Toasts {
    fn new(packaged: bool) -> Result<Toasts, String> {
        let manager = activation_factory(CLASS_TOAST_MANAGER, &IID_ITOAST_NOTIFICATION_MANAGER_STATICS)?;
        let factory = activation_factory(CLASS_TOAST, &IID_ITOAST_NOTIFICATION_FACTORY)?;
        type CreateWithId = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> Hresult;
        type CreateNoId = unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Hresult;
        let mut notifier: *mut c_void = null_mut();
        let hr = if packaged {
            // SAFETY: slot 6 of IToastNotificationManagerStatics is CreateToastNotifier(out IToastNotifier*); the package identity is used.
            unsafe { slot::<CreateNoId>(manager.0, 6)(manager.0, &mut notifier) }
        } else {
            let id = HString::new(APP_USER_MODEL_ID).map_err(|hr| hr_text(hr))?;
            // SAFETY: slot 7 of IToastNotificationManagerStatics is CreateToastNotifierWithId(HSTRING, out IToastNotifier*).
            unsafe { slot::<CreateWithId>(manager.0, 7)(manager.0, id.0, &mut notifier) }
        };
        if failed(hr) || notifier.is_null() {
            return Err(format!("the notifier could not be made ({})", hr_text(hr)));
        }
        Ok(Toasts { notifier: Iface(notifier), factory, manager_is_ok: true, shown: HashMap::new() })
    }

    fn run(&mut self, job: Job, shared: &Arc<Shared>) {
        let (command_id, result) = match job {
            Job::Show { command_id, alert_id, kind, click, title, body, sound, buttons } => {
                (command_id, self.show(&alert_id, kind, click, &title, &body, sound, &buttons))
            }
            Job::Hide { command_id, alert_id } => (command_id, self.hide(&alert_id)),
        };
        let (outcome, detail) = match result {
            Ok(()) => (pulse_types::helper::CommandOutcome::Done, String::new()),
            Err(text) => (pulse_types::helper::CommandOutcome::Failed, text),
        };
        shared.push_now(SysEventKind::CommandResult { command_id, outcome, detail });
    }

    fn show(&mut self, alert_id: &str, kind: AlertKind, click: ClickTarget, title: &str, body: &str, sound: bool, buttons: &[(String, String)]) -> Result<(), String> {
        debug_assert!(self.manager_is_ok);
        let xml = toast_xml(alert_id, kind, click, title, body, sound, buttons);
        // The XML document: activate the class, load the text.
        let class = HString::new(CLASS_XML_DOCUMENT).map_err(|hr| hr_text(hr))?;
        let mut doc: *mut c_void = null_mut();
        // SAFETY: valid HSTRING and out pointer.
        let hr = unsafe { RoActivateInstance(class.0, &mut doc) };
        if failed(hr) || doc.is_null() {
            return Err(format!("the notification text could not be made ({})", hr_text(hr)));
        }
        let doc = Iface(doc);
        let io = doc.query(&IID_IXML_DOCUMENT_IO).map_err(|hr| format!("the notification text could not be loaded ({})", hr_text(hr)))?;
        let text = HString::new(&xml).map_err(|hr| hr_text(hr))?;
        type LoadXml = unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hresult;
        // SAFETY: slot 6 of IXmlDocumentIO is LoadXml(HSTRING).
        let hr = unsafe { slot::<LoadXml>(io.0, 6)(io.0, text.0) };
        if failed(hr) {
            return Err(format!("the notification text was refused ({})", hr_text(hr)));
        }
        let xml_doc = doc.query(&IID_IXML_DOCUMENT).map_err(|hr| hr_text(hr))?;
        // The toast: factory.CreateToastNotification(IXmlDocument*, out IToastNotification*)
        type Create = unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> Hresult;
        let mut toast: *mut c_void = null_mut();
        // SAFETY: slot 6 of IToastNotificationFactory is CreateToastNotification.
        let hr = unsafe { slot::<Create>(self.factory.0, 6)(self.factory.0, xml_doc.0, &mut toast) };
        if failed(hr) || toast.is_null() {
            return Err(format!("the notification could not be made ({})", hr_text(hr)));
        }
        let toast = Iface(toast);
        // SAFETY: slot 6 of IToastNotifier is Show(IToastNotification*).
        let hr = unsafe { slot::<unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hresult>(self.notifier.0, 6)(self.notifier.0, toast.0) };
        if failed(hr) {
            return Err(format!("Windows would not show the notification ({})", hr_text(hr)));
        }
        // Does Windows show it? (0 is Enabled.) A person can switch notifications off for an app, or for all.
        // SAFETY: slot 8 of IToastNotifier is get_Setting(out NotificationSetting).
        let setting = unsafe { self.notifier.get::<i32>(8) };
        self.shown.insert(alert_id.to_string(), toast);
        match setting {
            Ok(0) | Err(_) => Ok(()),
            Ok(n) => Err(format!("Windows has notifications switched off for Pulse (setting {n})")),
        }
    }

    fn hide(&mut self, alert_id: &str) -> Result<(), String> {
        // An alert that this helper did not show (the helper restarted) has nothing to hide: the toast of an old
        // helper stays until it expires or a person clears it.
        let Some(toast) = self.shown.remove(alert_id) else { return Ok(()) };
        // SAFETY: slot 7 of IToastNotifier is Hide(IToastNotification*).
        let hr = unsafe { slot::<unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hresult>(self.notifier.0, 7)(self.notifier.0, toast.0) };
        if failed(hr) { Err(format!("the notification could not be hidden ({})", hr_text(hr))) } else { Ok(()) }
    }
}

/// The mode that Windows starts the helper in for a click on a toast that has left the screen
/// (`pulse-helper.exe -ToastActivated`): register the click handler and wait for the one click. Returns the alert
/// id, the kind and the click target of the toast, or `None` when no click came in `timeout`.
pub fn wait_for_click(timeout: std::time::Duration) -> Result<Option<(String, AlertKind, ClickTarget)>, String> {
    let shared = Shared::new(None);
    let _ = ACTIVATION_SINK.set(shared.clone());
    let _com = ComGuard::init().map_err(|hr| format!("COM did not start ({})", hr_text(hr)))?;
    let mut cookie = 0u32;
    // SAFETY: FACTORY is a static COM object of the layout COM needs; the cookie is revoked below.
    let hr = unsafe {
        CoRegisterClassObject(&ACTIVATOR_CLSID, (&FACTORY as *const ObjectWithTable<FactoryTable>).cast_mut().cast(), CLSCTX_LOCAL_SERVER, REGCLS_MULTIPLEUSE, &mut cookie)
    };
    if failed(hr) {
        return Err(format!("the click handler could not be registered ({})", hr_text(hr)));
    }
    let start = std::time::Instant::now();
    let mut found = None;
    while found.is_none() && start.elapsed() < timeout {
        while let Some(event) = shared.pop() {
            if let SysEventKind::AlertClicked { alert_id, kind, click, .. } = event.kind {
                found = Some((alert_id, kind, click));
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // SAFETY: registered above.
    unsafe { CoRevokeClassObject(cookie) };
    Ok(found)
}
