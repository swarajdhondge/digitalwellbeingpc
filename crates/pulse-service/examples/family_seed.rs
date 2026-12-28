//! Turns family mode on, with a PIN, in a LIGHT data folder (card "family PIN on the Remove-Pulse page", the test script).
//! The door refuses `family.set` on the light version (the child can remove it), so the state "family mode on and light" that the Remove page
//! asks the PIN for cannot be made through the door. The light service must be stopped and must have run once (the folder has its user).
//! It writes the same settings as `family.set` (`brain/family.rs`) with the production cost of the PIN hash.
//!
//!     family_seed --data <light data folder> --pin <6 digits>

use pulse_service::family::{hash_pin, Cost};
use pulse_store::{OpenParams, SettingValue, Store};
use std::time::{SystemTime, UNIX_EPOCH};

fn fail(why: &str) -> ! {
    eprintln!("family_seed: {why}");
    std::process::exit(1);
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let arg = |name: &str| a.iter().position(|x| x == name).and_then(|i| a.get(i + 1));
    let (Some(data), Some(pin)) = (arg("--data"), arg("--pin")) else {
        eprintln!("usage: family_seed --data <light data folder> --pin <6 digits>");
        std::process::exit(2);
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let mut store = Store::open(std::path::Path::new(data), &OpenParams::new(now, 1, "family-seed")).unwrap_or_else(|e| fail(&format!("the file cannot be opened: {e}")));
    let users = store.users().unwrap_or_else(|e| fail(&format!("the users cannot be read: {e}")));
    let Some((uid, _)) = users.first().cloned() else { fail("the file has no user: start the light service once first") };
    let record = hash_pin(pin, Cost::PRODUCTION).unwrap_or_else(|e| fail(&e));
    for (key, value) in [
        ("device.family.on", SettingValue::Int(1)),
        ("device.family.pin", SettingValue::Text(record)),
        ("device.family.wrong", SettingValue::Int(0)),
        ("device.family.wait_until_ms", SettingValue::Int(0)),
        ("device.family.last_wrong_ms", SettingValue::Int(0)),
    ] {
        store.set_setting(uid, key, Some(value), now).unwrap_or_else(|e| fail(&format!("{key}: {e}")));
    }
    println!("family_seed: family mode is on for user {uid} ({} users in the file)", users.len());
}
