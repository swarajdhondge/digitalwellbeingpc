//! Sound, as 2.x measures it (the project notes section 6, `ActivityDetector.IsForegroundConsuming`):
//! the default render device (role Multimedia), the master volume (0 to 1), the master peak value, the friendly
//! name of the device, and the apps whose audio session on that device is active with a peak above 0.001.
//!
//! Core Audio is COM. The interfaces are declared by hand in `super::com` terms: the numbers of the methods
//! below are the slots of the tables in `mmdeviceapi.h`, `endpointvolume.h`, `audioclient.h` and `audiopolicy.h`.
//! All the calls run on one worker thread that has COM in MTA mode, so a slow driver never blocks the helper.

use super::com::{ComGuard, Hresult, Iface, failed, guid, hr_text, slot};
use super::process::{self, from_wide};
use super::ui::Shared;
use pulse_core::identity::normalize_key_pair;
use pulse_core::rules::sound::guess_device_kind;
use pulse_sys::{SoundSample, SysEventKind, SysItem};
use pulse_types::model::{AppKey, DeviceKindOverride};
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;
use windows_sys::core::GUID;
use windows_sys::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};

// `windows-sys` hides this one behind the feature of the PROPVARIANT type; the call itself is one line.
#[link(name = "ole32", kind = "raw-dylib")]
unsafe extern "system" {
    fn PropVariantClear(pvar: *mut c_void) -> Hresult;
}

const CLSID_MM_DEVICE_ENUMERATOR: GUID = guid(0xBCDE0395, 0xE52F, 0x467C, [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E]);
const IID_IMM_DEVICE_ENUMERATOR: GUID = guid(0xA95664D2, 0x9614, 0x4F35, [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6]);
const IID_IAUDIO_ENDPOINT_VOLUME: GUID = guid(0x5CDF2C82, 0x841E, 0x4546, [0x97, 0x22, 0x0C, 0xF7, 0x40, 0x78, 0x22, 0x9A]);
const IID_IAUDIO_METER_INFORMATION: GUID = guid(0xC02216F6, 0x8C67, 0x4B5B, [0x9D, 0x00, 0xD0, 0x08, 0xE7, 0x3E, 0x00, 0x64]);
const IID_IAUDIO_SESSION_MANAGER2: GUID = guid(0x77AA99A0, 0x1BD6, 0x484F, [0x8B, 0xC7, 0x2C, 0x65, 0x4C, 0x9A, 0x9B, 0x6F]);
const IID_IAUDIO_SESSION_CONTROL2: GUID = guid(0xBFB7FF88, 0x7239, 0x4FC9, [0x8F, 0xA2, 0x07, 0xC9, 0x50, 0xBE, 0x9C, 0x6D]);

#[repr(C)]
struct PropertyKey {
    fmtid: GUID,
    pid: u32,
}

/// `PKEY_Device_FriendlyName`
const PKEY_DEVICE_FRIENDLY_NAME: PropertyKey =
    PropertyKey { fmtid: guid(0xA45C254E, 0xDF1C, 0x4EFD, [0x80, 0x20, 0x67, 0xD1, 0x46, 0xA8, 0x50, 0xE0]), pid: 14 };

/// A PROPVARIANT (24 bytes on x86_64): the type, three reserved words and a 16 byte union.
#[repr(C)]
struct PropVariant {
    vt: u16,
    reserved: [u16; 3],
    data: [u64; 2],
}

const VT_LPWSTR: u16 = 31;
const E_NOTFOUND: i32 = 0x8007_0490_u32 as i32;
const ERENDER: i32 = 0;
const EMULTIMEDIA: i32 = 1;
const AUDIO_SESSION_STATE_ACTIVE: i32 = 1;

/// 2.x: a session counts as playing when its peak is above this (ActivityDetector.cs).
const SESSION_PEAK_MIN: f32 = 0.001;
/// 2.x: a sample counts as listening only when the master peak is above this (SoundExposureManager.cs:97).
const LISTENING_PEAK_MIN: f32 = 0.01;

type EnumGetDefault = unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> Hresult;
type DeviceActivate = unsafe extern "system" fn(*mut c_void, *const GUID, u32, *mut c_void, *mut *mut c_void) -> Hresult;
type DeviceOpenProps = unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> Hresult;
type PropsGetValue = unsafe extern "system" fn(*mut c_void, *const PropertyKey, *mut PropVariant) -> Hresult;
type EnumGetSession = unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> Hresult;

// ---- the two notification objects ------------------------------------------------------------------------------------------
// A reading must not ask Core Audio what has not changed: which device is the default one, and which sessions exist. Core Audio
// says so itself (`IMMNotificationClient`, `IAudioSessionNotification`). Each object only sets a flag; the next reading looks at it.
// If the registration fails, the flag is always taken as set (every reading asks, as the first version did), and a full look
// happens once a minute in any case (`FULL_LOOK_EVERY`), so a missed notice costs one minute at most.

const IID_IMM_NOTIFICATION_CLIENT: GUID = guid(0x7991EEC9, 0x7E89, 0x4D85, [0x83, 0x90, 0x6C, 0x70, 0x3C, 0xEC, 0x60, 0xC0]);
const IID_IAUDIO_SESSION_NOTIFICATION: GUID = guid(0x641DD20B, 0x4D41, 0x49CC, [0xAB, 0xA3, 0x17, 0x4B, 0x94, 0x77, 0xBB, 0x08]);
const IID_IUNKNOWN: GUID = guid(0x00000000, 0x0000, 0x0000, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
const E_NOINTERFACE: Hresult = 0x8000_4002_u32 as i32;
/// How many readings (10 s each) lie between two full looks.
const FULL_LOOK_EVERY: u32 = 6;

/// A COM object whose only work is to set a flag.
#[repr(C)]
struct Sink {
    vtbl: *const c_void,
    refs: AtomicU32,
    flag: Arc<AtomicBool>,
}

impl Sink {
    /// A new object with one reference, owned by the caller.
    fn new(vtbl: *const c_void, flag: Arc<AtomicBool>) -> *mut Sink {
        Box::into_raw(Box::new(Sink { vtbl, refs: AtomicU32::new(1), flag }))
    }
}

fn same_guid(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

unsafe fn sink_qi(this: *mut Sink, iid: *const GUID, out: *mut *mut c_void, own: &GUID) -> Hresult {
    // SAFETY: COM passes a live object, a valid id and a valid out pointer.
    unsafe {
        if same_guid(&*iid, &IID_IUNKNOWN) || same_guid(&*iid, own) {
            sink_add_ref(this);
            *out = this.cast();
            0
        } else {
            *out = std::ptr::null_mut();
            E_NOINTERFACE
        }
    }
}

unsafe extern "system" fn sink_add_ref(this: *mut Sink) -> u32 {
    // SAFETY: COM passes a live object.
    unsafe { (*this).refs.fetch_add(1, Ordering::AcqRel) + 1 }
}

unsafe extern "system" fn sink_release(this: *mut Sink) -> u32 {
    // SAFETY: COM passes a live object; the last release frees the box made in `Sink::new`.
    unsafe {
        let left = (*this).refs.fetch_sub(1, Ordering::AcqRel) - 1;
        if left == 0 {
            drop(Box::from_raw(this));
        }
        left
    }
}

unsafe fn sink_set(this: *mut Sink) -> Hresult {
    // SAFETY: COM passes a live object.
    unsafe { (*this).flag.store(true, Ordering::Release) };
    0
}

/// `IMMNotificationClient`: slots 3 to 7.
#[repr(C)]
#[allow(dead_code)] // the table is read by Core Audio
struct DeviceVtbl {
    query_interface: unsafe extern "system" fn(*mut Sink, *const GUID, *mut *mut c_void) -> Hresult,
    add_ref: unsafe extern "system" fn(*mut Sink) -> u32,
    release: unsafe extern "system" fn(*mut Sink) -> u32,
    state_changed: unsafe extern "system" fn(*mut Sink, *const u16, u32) -> Hresult,
    added: unsafe extern "system" fn(*mut Sink, *const u16) -> Hresult,
    removed: unsafe extern "system" fn(*mut Sink, *const u16) -> Hresult,
    default_changed: unsafe extern "system" fn(*mut Sink, i32, i32, *const u16) -> Hresult,
    property_changed: unsafe extern "system" fn(*mut Sink, *const u16, *const PropertyKey) -> Hresult,
}

unsafe extern "system" fn dev_qi(this: *mut Sink, iid: *const GUID, out: *mut *mut c_void) -> Hresult {
    // SAFETY: as `sink_qi`.
    unsafe { sink_qi(this, iid, out, &IID_IMM_NOTIFICATION_CLIENT) }
}
unsafe extern "system" fn dev_state(this: *mut Sink, _id: *const u16, _state: u32) -> Hresult {
    // SAFETY: COM passes a live object.
    unsafe { sink_set(this) }
}
unsafe extern "system" fn dev_id(this: *mut Sink, _id: *const u16) -> Hresult {
    // SAFETY: COM passes a live object.
    unsafe { sink_set(this) }
}
unsafe extern "system" fn dev_default(this: *mut Sink, _flow: i32, _role: i32, _id: *const u16) -> Hresult {
    // SAFETY: COM passes a live object.
    unsafe { sink_set(this) }
}
/// The properties of a device change often (and the name is kept until the device changes): not a reason for a new look.
unsafe extern "system" fn dev_property(_this: *mut Sink, _id: *const u16, _key: *const PropertyKey) -> Hresult {
    0
}

static DEVICE_VTBL: DeviceVtbl = DeviceVtbl {
    query_interface: dev_qi,
    add_ref: sink_add_ref,
    release: sink_release,
    state_changed: dev_state,
    added: dev_id,
    removed: dev_id,
    default_changed: dev_default,
    property_changed: dev_property,
};

/// `IAudioSessionNotification`: slot 3.
#[repr(C)]
#[allow(dead_code)] // the table is read by Core Audio
struct SessionVtbl {
    query_interface: unsafe extern "system" fn(*mut Sink, *const GUID, *mut *mut c_void) -> Hresult,
    add_ref: unsafe extern "system" fn(*mut Sink) -> u32,
    release: unsafe extern "system" fn(*mut Sink) -> u32,
    session_created: unsafe extern "system" fn(*mut Sink, *mut c_void) -> Hresult,
}

unsafe extern "system" fn sess_qi(this: *mut Sink, iid: *const GUID, out: *mut *mut c_void) -> Hresult {
    // SAFETY: as `sink_qi`.
    unsafe { sink_qi(this, iid, out, &IID_IAUDIO_SESSION_NOTIFICATION) }
}
unsafe extern "system" fn sess_created(this: *mut Sink, _control: *mut c_void) -> Hresult {
    // SAFETY: COM passes a live object.
    unsafe { sink_set(this) }
}

static SESSION_VTBL: SessionVtbl = SessionVtbl { query_interface: sess_qi, add_ref: sink_add_ref, release: sink_release, session_created: sess_created };

/// One audio session of the default device, as kept between readings.
struct Session {
    control: Iface,
    meter: Iface,
    pid: u32,
    /// The app of the process, found when the session is first heard playing (`Some(None)`: no app for it, as the system sounds).
    app: Option<Option<AppKey>>,
}

/// What the reader keeps for the default device while the device stays the same: its id, its name, the three interfaces of it
/// that every reading needs and its audio sessions. Making them anew each time was most of the CPU of a reading.
struct Cached {
    id: String,
    name: String,
    volume: Iface,
    meter: Iface,
    /// `None` when the device has no session manager: 2.x then finds no playing app, and so do we.
    manager: Option<Iface>,
    /// Set by `IAudioSessionNotification`: a session was made since the list was read.
    sessions_changed: Arc<AtomicBool>,
    /// The notification object (one reference of ours), null when the registration failed.
    session_sink: *mut Sink,
    sessions: Vec<Session>,
    /// Readings since the list of sessions was read.
    sessions_age: u32,
}

impl Cached {
    /// The list of the sessions, read anew.
    ///
    /// # Safety
    /// `self.manager` must be a live `IAudioSessionManager2`.
    unsafe fn read_sessions(&mut self) {
        self.sessions.clear();
        self.sessions_age = 0;
        let Some(manager) = self.manager.as_ref() else { return };
        // SAFETY: slot numbers: IAudioSessionManager2 GetSessionEnumerator 5; IAudioSessionEnumerator GetCount 3, GetSession 4;
        // IAudioSessionControl2 GetProcessId 14.
        unsafe {
            let mut en: *mut c_void = std::ptr::null_mut();
            if failed(slot::<unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> Hresult>(manager.0, 5)(manager.0, &mut en)) || en.is_null() {
                return;
            }
            let list = Iface(en);
            let Ok(count) = list.get::<i32>(3) else { return };
            for i in 0..count.clamp(0, 256) {
                let mut c: *mut c_void = std::ptr::null_mut();
                if failed(slot::<EnumGetSession>(list.0, 4)(list.0, i, &mut c)) || c.is_null() {
                    continue;
                }
                let control = Iface(c);
                let Ok(meter) = control.query(&IID_IAUDIO_METER_INFORMATION) else { continue };
                let Ok(control2) = control.query(&IID_IAUDIO_SESSION_CONTROL2) else { continue };
                let Ok(pid) = control2.get::<u32>(14) else { continue };
                self.sessions.push(Session { control, meter, pid, app: None });
            }
        }
    }

    /// The apps with an active session whose peak is above 0.001 (as 2.x, matched later by key).
    fn playing_apps(&mut self) -> Vec<AppKey> {
        let mut apps: Vec<AppKey> = Vec::new();
        for s in &mut self.sessions {
            // SAFETY: slot 3 of IAudioSessionControl is GetState, slot 3 of IAudioMeterInformation GetPeakValue.
            let (state, peak) = unsafe { (s.control.get::<i32>(3).ok(), s.meter.get::<f32>(3)) };
            if state != Some(AUDIO_SESSION_STATE_ACTIVE) || !matches!(peak, Ok(p) if p > SESSION_PEAK_MIN) {
                continue;
            }
            let app = s.app.get_or_insert_with(|| {
                // The system sounds session has process 0; 2.x finds no app for it either.
                let path = process::image_path(s.pid)?;
                let key = normalize_key_pair(Some(&path), Some(&process::process_name_of(&path)));
                AppKey::new(&key).ok()
            });
            if let Some(app) = app {
                if !apps.contains(app) {
                    apps.push(app.clone());
                }
            }
        }
        apps
    }
}

impl Drop for Cached {
    fn drop(&mut self) {
        if self.session_sink.is_null() {
            return;
        }
        if let Some(m) = self.manager.as_ref() {
            // SAFETY: slot 7 of IAudioSessionManager2 is UnregisterSessionNotification.
            unsafe { slot::<unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hresult>(m.0, 7)(m.0, self.session_sink.cast()) };
        }
        // SAFETY: our own reference from `Sink::new`.
        unsafe { sink_release(self.session_sink) };
    }
}

/// Core Audio for the life of the sound thread: the device enumerator is made once, and the interfaces of the
/// default device are kept until the default device is another one or a call on them fails.
pub(crate) struct Reader {
    enumerator: Option<Iface>,
    cached: Option<Cached>,
    /// Set by `IMMNotificationClient`: a device was added, removed, changed its state or became the default one.
    devices_changed: Arc<AtomicBool>,
    /// The notification object (one reference of ours), null when the registration failed (or not tried yet).
    device_sink: *mut Sink,
    /// Readings since the default device was asked for.
    device_age: u32,
}

impl Reader {
    pub(crate) fn new() -> Reader {
        Reader { enumerator: None, cached: None, devices_changed: Arc::new(AtomicBool::new(true)), device_sink: std::ptr::null_mut(), device_age: 0 }
    }

    /// What one reading of Core Audio gives.
    pub(crate) fn read(&mut self) -> Result<SoundSample, String> {
        // A call on a kept interface can fail when the device went away at the same moment: read once more with fresh ones.
        match self.read_once() {
            Err(_) if self.cached.is_some() => {
                self.cached = None;
                self.read_once()
            }
            other => other,
        }
    }

    fn enumerator(&mut self) -> Result<*mut c_void, String> {
        if self.enumerator.is_none() {
            let mut raw: *mut c_void = std::ptr::null_mut();
            // SAFETY: COM is initialised on this thread by the worker (or by the caller in a test); `raw` is a valid out pointer.
            let hr = unsafe { CoCreateInstance(&CLSID_MM_DEVICE_ENUMERATOR, std::ptr::null_mut(), CLSCTX_ALL, &IID_IMM_DEVICE_ENUMERATOR, &mut raw) };
            if failed(hr) || raw.is_null() {
                return Err(format!("the audio device list could not be opened ({})", hr_text(hr)));
            }
            let en = Iface(raw);
            // Slot 6 of IMMDeviceEnumerator is RegisterEndpointNotificationCallback. A failure is not an error: every reading asks.
            let sink = Sink::new((&DEVICE_VTBL as *const DeviceVtbl).cast(), self.devices_changed.clone());
            // SAFETY: `en` is live; the object is ours and stays alive until `Drop`.
            let hr = unsafe { slot::<unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hresult>(raw, 6)(raw, sink.cast()) };
            if failed(hr) {
                // SAFETY: our own reference.
                unsafe { sink_release(sink) };
            } else {
                self.device_sink = sink;
            }
            self.enumerator = Some(en);
        }
        Ok(self.enumerator.as_ref().expect("set above").0)
    }

    fn read_once(&mut self) -> Result<SoundSample, String> {
        let enumerator = self.enumerator()?;
        self.device_age += 1;
        // Ask for the default device when Core Audio said it changed, when nothing is kept, when the notices could not be
        // registered, and once a minute as a safety net.
        let ask = self.devices_changed.swap(false, Ordering::AcqRel) || self.cached.is_none() || self.device_sink.is_null() || self.device_age >= FULL_LOOK_EVERY;
        // SAFETY: all pointers below come from the calls that make them and are released by `Iface`; `enumerator` is
        // kept alive by `self.enumerator`.
        unsafe {
            if ask {
                self.device_age = 0;
                let mut dev: *mut c_void = std::ptr::null_mut();
                let hr = slot::<EnumGetDefault>(enumerator, 4)(enumerator, ERENDER, EMULTIMEDIA, &mut dev);
                if hr == E_NOTFOUND || (!failed(hr) && dev.is_null()) {
                    // No sound device: nothing plays. The name is empty, so the core ends a session of the old device.
                    self.cached = None;
                    return Ok(SoundSample { level: 0.0, playing: false, device_name: String::new(), device_kind: guess_device_kind("", DeviceKindOverride::Auto), playing_apps: Vec::new() });
                }
                if failed(hr) {
                    self.cached = None;
                    return Err(format!("the default sound device could not be read ({})", hr_text(hr)));
                }
                let device = Iface(dev);
                let id = device_id(&device);
                if !matches!((&self.cached, &id), (Some(c), Some(id)) if &c.id == id) {
                    self.cached = None;
                    let name = friendly_name(&device).unwrap_or_default();
                    let volume = activate(&device, &IID_IAUDIO_ENDPOINT_VOLUME).map_err(|e| format!("the volume could not be read ({e})"))?;
                    let meter = activate(&device, &IID_IAUDIO_METER_INFORMATION).map_err(|e| format!("the sound level could not be read ({e})"))?;
                    let manager = activate(&device, &IID_IAUDIO_SESSION_MANAGER2).ok();
                    let sessions_changed = Arc::new(AtomicBool::new(true));
                    let mut session_sink: *mut Sink = std::ptr::null_mut();
                    if let Some(m) = manager.as_ref() {
                        // Slot 6 of IAudioSessionManager2 is RegisterSessionNotification.
                        let sink = Sink::new((&SESSION_VTBL as *const SessionVtbl).cast(), sessions_changed.clone());
                        if failed(slot::<unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hresult>(m.0, 6)(m.0, sink.cast())) {
                            sink_release(sink);
                        } else {
                            session_sink = sink;
                        }
                    }
                    // Without an id the device cannot be told from another one: it is not kept past this reading.
                    let kept = id.is_some();
                    let mut c = Cached { id: id.unwrap_or_default(), name, volume, meter, manager, sessions_changed, session_sink, sessions: Vec::new(), sessions_age: 0 };
                    c.read_sessions();
                    let sample = c.sample();
                    if kept {
                        self.cached = Some(c);
                    }
                    return sample;
                }
            }
            let c = self.cached.as_mut().expect("kept above");
            // The sessions are read again when one was made, when the registration failed, and once a minute.
            c.sessions_age += 1;
            if c.sessions_changed.swap(false, Ordering::AcqRel) || c.session_sink.is_null() || c.sessions_age >= FULL_LOOK_EVERY {
                c.read_sessions();
            }
            c.sample()
        }
    }
}

impl Cached {
    fn sample(&mut self) -> Result<SoundSample, String> {
        // SAFETY: slot 9 of IAudioEndpointVolume is GetMasterVolumeLevelScalar, slot 3 of IAudioMeterInformation GetPeakValue.
        let volume = unsafe { self.volume.get::<f32>(9) }.map_err(|hr| format!("the volume could not be read ({})", hr_text(hr)))?;
        let peak = unsafe { self.meter.get::<f32>(3) }.map_err(|hr| format!("the sound level could not be read ({})", hr_text(hr)))?;
        let playing_apps = self.playing_apps();
        Ok(SoundSample {
            level: f64::from(volume.clamp(0.0, 1.0)),
            playing: peak > LISTENING_PEAK_MIN,
            device_kind: guess_device_kind(&self.name, DeviceKindOverride::Auto),
            device_name: self.name.clone(),
            playing_apps,
        })
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // The kept device first (it unregisters its own notice), then the notice of the devices.
        self.cached = None;
        if let (Some(en), false) = (self.enumerator.as_ref(), self.device_sink.is_null()) {
            // SAFETY: slot 7 of IMMDeviceEnumerator is UnregisterEndpointNotificationCallback; then our own reference is released.
            unsafe {
                slot::<unsafe extern "system" fn(*mut c_void, *mut c_void) -> Hresult>(en.0, 7)(en.0, self.device_sink.cast());
                sink_release(self.device_sink);
            }
        }
    }
}

/// `IMMDevice::GetId` (slot 5): the endpoint id, the same string while the device is the same.
///
/// # Safety
/// `device` must be a live `IMMDevice`.
unsafe fn device_id(device: &Iface) -> Option<String> {
    let mut p: *mut u16 = std::ptr::null_mut();
    // SAFETY: slot 5 of IMMDevice is GetId(LPWSTR*); the string belongs to the caller and is freed with CoTaskMemFree.
    let hr = unsafe { slot::<unsafe extern "system" fn(*mut c_void, *mut *mut u16) -> Hresult>(device.0, 5)(device.0, &mut p) };
    if failed(hr) || p.is_null() {
        return None;
    }
    let mut n = 0;
    // SAFETY: NUL-terminated UTF-16 from GetId.
    while unsafe { *p.add(n) } != 0 && n < 512 {
        n += 1;
    }
    let text = from_wide(unsafe { std::slice::from_raw_parts(p, n) });
    // SAFETY: allocated by GetId with the COM task allocator.
    unsafe { CoTaskMemFree(p.cast()) };
    Some(text)
}

/// # Safety
/// `device` must be a live `IMMDevice`.
unsafe fn activate(device: &Iface, iid: &GUID) -> Result<Iface, String> {
    let mut out: *mut c_void = std::ptr::null_mut();
    // SAFETY: slot 3 of IMMDevice is Activate.
    let hr = unsafe { slot::<DeviceActivate>(device.0, 3)(device.0, iid, CLSCTX_ALL, std::ptr::null_mut(), &mut out) };
    if failed(hr) || out.is_null() { Err(hr_text(hr)) } else { Ok(Iface(out)) }
}

/// # Safety
/// `device` must be a live `IMMDevice`.
unsafe fn friendly_name(device: &Iface) -> Option<String> {
    let mut store: *mut c_void = std::ptr::null_mut();
    // SAFETY: slot 4 of IMMDevice is OpenPropertyStore; 0 is STGM_READ.
    let hr = unsafe { slot::<DeviceOpenProps>(device.0, 4)(device.0, 0, &mut store) };
    if failed(hr) || store.is_null() {
        return None;
    }
    let store = Iface(store);
    let mut pv = PropVariant { vt: 0, reserved: [0; 3], data: [0; 2] };
    // SAFETY: slot 5 of IPropertyStore is GetValue.
    let hr = unsafe { slot::<PropsGetValue>(store.0, 5)(store.0, &PKEY_DEVICE_FRIENDLY_NAME, &mut pv) };
    if failed(hr) {
        return None;
    }
    let text = if pv.vt == VT_LPWSTR && pv.data[0] != 0 {
        // SAFETY: for VT_LPWSTR the first word of the union is a NUL-terminated UTF-16 string.
        let p = pv.data[0] as *const u16;
        let mut n = 0;
        while unsafe { *p.add(n) } != 0 && n < 512 {
            n += 1;
        }
        Some(from_wide(unsafe { std::slice::from_raw_parts(p, n) }))
    } else {
        None
    };
    // SAFETY: `pv` was filled by GetValue; PropVariantClear frees what it owns.
    unsafe { PropVariantClear((&mut pv as *mut PropVariant).cast()) };
    text
}

/// The thread that reads sound. `request` asks for one reading; the answer is a `Sound` event.
pub(crate) struct Worker {
    tx: Option<Sender<()>>,
    join: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start(shared: Arc<Shared>) -> Result<Worker, String> {
        let (tx, rx) = mpsc::channel::<()>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let join = std::thread::Builder::new()
            .name("pulse-sound".into())
            .spawn(move || {
                let _com = match ComGuard::init() {
                    Ok(g) => {
                        let _ = ready_tx.send(Ok(()));
                        g
                    }
                    Err(hr) => {
                        let _ = ready_tx.send(Err(format!("COM did not start ({})", hr_text(hr))));
                        return;
                    }
                };
                let mut reader = Reader::new();
                while rx.recv().is_ok() {
                    // Requests that piled up while a reading ran are one request.
                    while rx.try_recv().is_ok() {}
                    match reader.read() {
                        Ok(sample) => shared.push_now(SysEventKind::Sound(sample)),
                        Err(text) => shared.push_now(SysEventKind::Error { item: SysItem::SoundLevel, text }),
                    }
                }
            })
            .map_err(|e| format!("the sound thread did not start: {e}"))?;
        ready_rx.recv().map_err(|_| "the sound thread ended at once".to_string())??;
        Ok(Worker { tx: Some(tx), join: Some(join) })
    }

    pub fn request(&self) -> bool {
        self.tx.as_ref().is_some_and(|t| t.send(()).is_ok())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};

    fn cpu_ms() -> f64 {
        let (mut c, mut e, mut k, mut u) = (FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }, FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }, FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 }, FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 });
        // SAFETY: valid out pointers.
        unsafe { GetThreadTimes(GetCurrentThread(), &mut c, &mut e, &mut k, &mut u) };
        let t = |f: &FILETIME| ((u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime)) as f64 / 10_000.0;
        t(&k) + t(&u)
    }

    ///: the CPU of one reading. Run on a Windows machine with `cargo test -p pulse-sys-windows --lib audio -- --ignored --nocapture`.
    #[test]
    #[ignore = "measures CPU on a real Windows; run by hand"]
    fn cpu_of_a_reading() {
        let _com = ComGuard::init().expect("COM");
        let n = 600;
        let t0 = cpu_ms();
        for _ in 0..n {
            let _ = Reader::new().read();
        }
        let fresh = (cpu_ms() - t0) / n as f64;
        let mut r = Reader::new();
        let first = r.read();
        let t1 = cpu_ms();
        for _ in 0..6000 {
            let _ = r.read();
        }
        let kept = (cpu_ms() - t1) / 6000.0;
        println!("BENCH sound reading: made anew each time {fresh:.3} ms, kept interfaces {kept:.3} ms, first reading ok={}", first.is_ok());
        // Where the kept reading goes: the default device call, the volume, the peak, the sessions.
        let en = r.enumerator.as_ref().expect("enumerator").0;
        let c = r.cached.as_mut().expect("a device");
        let time = |f: &mut dyn FnMut()| {
            let t = cpu_ms();
            for _ in 0..3000 {
                f();
            }
            (cpu_ms() - t) / 3000.0
        };
        // SAFETY: the interfaces are live (kept by `r`).
        let (dflt, vol, peak) = unsafe {
            (
                time(&mut || {
                    let mut dev: *mut c_void = std::ptr::null_mut();
                    slot::<EnumGetDefault>(en, 4)(en, ERENDER, EMULTIMEDIA, &mut dev);
                    drop(Iface(dev));
                }),
                time(&mut || {
                    let _ = c.volume.get::<f32>(9);
                }),
                time(&mut || {
                    let _ = c.meter.get::<f32>(3);
                }),
            )
        };
        let sess = time(&mut || {
            let _ = c.playing_apps();
        });
        let full = time(&mut || {
            // SAFETY: the manager is live.
            unsafe { c.read_sessions() };
        });
        println!("BENCH parts of a kept reading (ms): default device {dflt:.3}, volume {vol:.3}, peak {peak:.3}, kept sessions {sess:.3}, session list read anew {full:.3}, sessions {}", c.sessions.len());
    }
}
