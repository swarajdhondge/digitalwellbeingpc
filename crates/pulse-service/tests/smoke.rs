mod common;
use common::*;
use serde_json::json;

#[test]
fn hello_and_status_over_the_socket() {
    let rig = Rig::start("smoke");
    let mut c = rig.sock();
    let r = c.hello(rig.svc(), "tray");
    println!("{r}");
    assert_eq!(result_of(&r)["service_version"], "3.0.0");
    let s = c.call(rig.svc(), "status.get", json!({}));
    println!("{s}");
    assert_eq!(result_of(&s)["state"], "running");
    rig.stop();
}

#[test]
fn a_timeline_counts_screen_time() {
    let rig = Rig::start("timeline");
    let script = format!(
        "at {m} wall {u} off 60 front code \"Visual Studio Code\"\nat {m2} wall {u2} off 60 front chrome \"Google Chrome\"\n",
        m = M0,
        u = T0_UTC,
        m2 = M0 + 600_000,
        u2 = T0_UTC + 600_000
    );
    let mut b = Bridge::connect(&rig, &script, "1", Bridge::stage1_caps());
    b.pump(rig.svc());
    rig.run_to(&mut b, T0_UTC + 1_800_000);
    let mut c = rig.local();
    c.hello(rig.svc(), "tray");
    let r = c.call(rig.svc(), "usage.today", json!({}));
    println!("{r}");
    let r = c.call(rig.svc(), "status.get", json!({}));
    println!("{r}");
    rig.stop();
}
