//! The windows of the screen, for the full-screen rule (`crate::fullscreen`). Only the owner, the layer and the bounds
//! are read: no title, no picture (rule 5). Those three need no permission from the person.

use super::ffi;
use crate::fullscreen::{Rect, WinInfo};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};

/// `kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements`
const OPTIONS: u32 = 1 | 16;

fn number(d: &NSDictionary<NSString, AnyObject>, key: &str) -> Option<f64> {
    let key = NSString::from_str(key);
    let value = d.objectForKey(&key)?;
    let n = value.downcast::<NSNumber>().ok()?;
    Some(n.doubleValue())
}

/// The windows that are on the screen now. `None` when the system gives no list.
pub fn on_screen() -> Option<Vec<WinInfo>> {
    // SAFETY: plain numbers; the result is a CFArray that we own (a Create function).
    let raw = unsafe { ffi::CGWindowListCopyWindowInfo(OPTIONS, 0) };
    // SAFETY: a CFArray is an NSArray (toll-free bridging) and the Create function gave us one reference to it.
    let list: Retained<NSArray<NSDictionary<NSString, AnyObject>>> = unsafe { Retained::from_raw(raw.cast())? };
    let mut out = Vec::new();
    for i in 0..list.count() {
        let d = list.objectAtIndex(i);
        let (Some(pid), Some(layer)) = (number(&d, "kCGWindowOwnerPID"), number(&d, "kCGWindowLayer")) else { continue };
        let bounds_key = NSString::from_str("kCGWindowBounds");
        let Some(b) = d.objectForKey(&bounds_key).and_then(|b| b.downcast::<NSDictionary>().ok()) else {
            continue;
        };
        // SAFETY: the keys of the bounds dictionary are strings and its values are numbers.
        let b: Retained<NSDictionary<NSString, AnyObject>> = unsafe { Retained::cast_unchecked(b) };
        let (Some(x), Some(y), Some(w), Some(h)) = (number(&b, "X"), number(&b, "Y"), number(&b, "Width"), number(&b, "Height")) else {
            continue;
        };
        out.push(WinInfo { pid: pid as i32, layer: layer as i64, bounds: Rect { x, y, w, h } });
    }
    Some(out)
}

/// The bounds of every active display, in points.
pub fn displays() -> Vec<Rect> {
    let mut ids = [0u32; 16];
    let mut count = 0u32;
    // SAFETY: `ids` holds 16 entries and the count is written to `count`.
    let rc = unsafe { ffi::CGGetActiveDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if rc != 0 {
        return Vec::new();
    }
    ids.iter()
        .take(count as usize)
        .map(|id| {
            // SAFETY: a display id that the system just gave.
            let r = unsafe { ffi::CGDisplayBounds(*id) };
            Rect { x: r.origin.x, y: r.origin.y, w: r.size.width, h: r.size.height }
        })
        .collect()
}

/// True when the app with this process id has a normal window that covers a whole display. `None` when the window list
/// or the displays are not readable.
pub fn is_fullscreen(pid: i32) -> Option<bool> {
    let windows = on_screen()?;
    let displays = displays();
    if displays.is_empty() {
        return None;
    }
    Some(crate::fullscreen::is_fullscreen(&windows, pid, &displays))
}
