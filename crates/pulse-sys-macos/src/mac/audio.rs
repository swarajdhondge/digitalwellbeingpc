//! Sound through CoreAudio. The C calls are declared by hand in `ffi.rs`. All reads run on one worker thread,
//! so a slow driver never blocks the helper. Nothing here plays a sound: it only reads properties of the default output device.

use super::ffi::{self, AudioObjectPropertyAddress as Addr};
use super::ui::Shared;
use crate::sound::{DeviceFacts, fcc, sample_from_facts};
use pulse_sys::{SoundSample, SysEventKind, SysItem};
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;

const SYSTEM_OBJECT: u32 = 1;
const SCOPE_GLOBAL: u32 = fcc(b"glob");
const SCOPE_OUTPUT: u32 = fcc(b"outp");
const ELEMENT_MAIN: u32 = 0;
const UTF8: u32 = 0x0800_0100;

fn addr(selector: &[u8; 4], scope: u32, element: u32) -> Addr {
    Addr { selector: fcc(selector), scope, element }
}

/// Read one fixed size value. `None` when the object has no such property or the call fails.
fn get<T: Default + Copy>(object: u32, a: &Addr) -> Option<T> {
    let mut out = T::default();
    let mut size = std::mem::size_of::<T>() as u32;
    // SAFETY: `a` and `out` live for the call; `size` is the size of `out`; the call writes at most `size` bytes.
    let status = unsafe {
        if ffi::AudioObjectHasProperty(object, a) == 0 {
            return None;
        }
        ffi::AudioObjectGetPropertyData(object, a, 0, std::ptr::null(), &mut size, (&mut out as *mut T).cast::<c_void>())
    };
    if status == 0 { Some(out) } else { None }
}

fn device_name(device: u32) -> String {
    let a = addr(b"lnam", SCOPE_GLOBAL, ELEMENT_MAIN);
    let Some(cf) = get::<usize>(device, &a).filter(|p| *p != 0) else { return String::new() };
    let mut buf = [0u8; 512];
    // SAFETY: `cf` is a CFStringRef that CoreAudio gave us with a +1 count (the property is a Copy); `buf` is 512 bytes.
    let text = unsafe {
        let ok = ffi::CFStringGetCString(cf as *const c_void, buf.as_mut_ptr().cast(), buf.len() as isize, UTF8) != 0;
        ffi::CFRelease(cf as *const c_void);
        ok
    };
    if !text {
        return String::new();
    }
    let n = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

/// The volume 0 to 1: the virtual main volume (what the volume keys change), else the main scalar, else the mean of the
/// first two channels.
fn volume(device: u32) -> Option<f32> {
    if let Some(v) = get::<f32>(device, &addr(b"vmvc", SCOPE_OUTPUT, ELEMENT_MAIN)) {
        return Some(v);
    }
    if let Some(v) = get::<f32>(device, &addr(b"volm", SCOPE_OUTPUT, ELEMENT_MAIN)) {
        return Some(v);
    }
    let channels: Vec<f32> = (1..=2).filter_map(|c| get::<f32>(device, &addr(b"volm", SCOPE_OUTPUT, c))).collect();
    if channels.is_empty() { None } else { Some(channels.iter().sum::<f32>() / channels.len() as f32) }
}

/// The facts of the default output device, or `None` when the Mac has none.
fn read_facts() -> Option<DeviceFacts> {
    let device = get::<u32>(SYSTEM_OBJECT, &addr(b"dOut", SCOPE_GLOBAL, ELEMENT_MAIN)).filter(|d| *d != 0)?;
    Some(DeviceFacts {
        name: device_name(device),
        data_source: get::<u32>(device, &addr(b"ssnd", SCOPE_OUTPUT, ELEMENT_MAIN)),
        volume: volume(device),
        running: get::<u32>(device, &addr(b"gone", SCOPE_GLOBAL, ELEMENT_MAIN)).unwrap_or(0) != 0,
    })
}

/// One reading of CoreAudio.
pub(crate) fn read_sound() -> Result<SoundSample, String> {
    sample_from_facts(read_facts())
}

/// What the Mac gives at start: `None` when there is no output device; else whether the volume can be read.
pub(crate) fn probe() -> Option<bool> {
    read_facts().map(|f| f.volume.is_some())
}

/// The thread that reads sound. `request` asks for one reading; the answer is a `Sound` event.
pub(crate) struct Worker {
    tx: Option<Sender<()>>,
    join: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn start(shared: Arc<Shared>) -> Result<Worker, String> {
        let (tx, rx) = mpsc::channel::<()>();
        let join = std::thread::Builder::new()
            .name("pulse-sound".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    // Requests that piled up while a reading ran are one request.
                    while rx.try_recv().is_ok() {}
                    match read_sound() {
                        Ok(sample) => shared.push_now(SysEventKind::Sound(sample)),
                        Err(text) => shared.push_now(SysEventKind::Error { item: SysItem::SoundLevel, text }),
                    }
                }
            })
            .map_err(|e| format!("the sound thread did not start: {e}"))?;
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
