//! App icons through the door: the helper sends `sys.app_icon`, a face reads `apps.icon`. An app with no icon is `found: false`
//! (not an error), a bad picture is refused.

mod common;

use common::*;
use serde_json::{json, Value};

const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGOQn9v/HwAEdQJL48WM8wAAAABJRU5ErkJggg==";

fn start(name: &str) -> (Rig, Bridge) {
    let rig = Rig::start(name);
    let mut b = Bridge::connect(&rig, "", "1", Bridge::stage1_caps());
    b.pump(rig.svc());
    (rig, b)
}

fn send(rig: &Rig, b: &mut Bridge, app: &str, mime: &str, data: &str) -> Value {
    let r = b.conn.call(rig.svc(), "sys.app_icon", json!({ "app": app, "type": mime, "data": data, "mono_ms": rig.mono() }));
    b.pump(rig.svc());
    r
}

#[test]
fn an_icon_sent_by_the_helper_is_read_back_and_an_unknown_app_is_not_found() {
    let (rig, mut b) = start("icons_basic");
    let mut tray = rig.local();
    tray.hello(rig.svc(), "tray");
    let r = send(&rig, &mut b, "code", "image/png", PNG_B64);
    assert_eq!(r["result"], json!({}), "{r}");
    let r = tray.call(rig.svc(), "apps.icon", json!({ "app": "code" }));
    assert_eq!(r["result"], json!({ "app": "code", "found": true, "type": "image/png", "data": PNG_B64, "size": 70 }), "{r}");
    let r = tray.call(rig.svc(), "apps.icon", json!({ "app": "nothing" }));
    assert_eq!(r["result"], json!({ "app": "nothing", "found": false, "type": null, "data": null, "size": null }), "{r}");
    rig.stop();
}

#[test]
fn a_picture_that_is_not_a_png_or_svg_is_refused() {
    let (rig, mut b) = start("icons_bad");
    // "hello" in base64, a PNG type: not a PNG. A bad type. Text that is not base64.
    for (mime, data) in [("image/png", "aGVsbG8="), ("image/gif", PNG_B64), ("image/png", "not base64!")] {
        let r = send(&rig, &mut b, "code", mime, data);
        assert_eq!(error_name(&r), "bad_params", "{mime} {data}: {r}");
    }
    let mut tray = rig.local();
    tray.hello(rig.svc(), "tray");
    let r = tray.call(rig.svc(), "apps.icon", json!({ "app": "code" }));
    assert_eq!(r["result"]["found"], json!(false), "{r}");
    rig.stop();
}

#[test]
fn deleting_all_data_deletes_the_icons_too() {
    let (rig, mut b) = start("icons_delete_all");
    let mut tray = rig.local();
    tray.hello(rig.svc(), "tray");
    send(&rig, &mut b, "code", "image/png", PNG_B64);
    let r = tray.call(rig.svc(), "apps.icon", json!({ "app": "code" }));
    assert_eq!(r["result"]["found"], json!(true), "{r}");
    let r = tray.call(rig.svc(), "data.delete_all", json!({ "confirmed": true }));
    assert!(r.get("result").is_some(), "{r}");
    // Neither the memory cache nor the file of `icons/u<user>` may bring the icon back.
    let r = tray.call(rig.svc(), "apps.icon", json!({ "app": "code" }));
    assert_eq!(r["result"]["found"], json!(false), "{r}");
    rig.stop();
}
