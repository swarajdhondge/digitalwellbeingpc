//!: family mode, the PIN and the lock at the door (`spec/door.md` C, E.3 `pin.open`, `pin.close`, `family.set`).
//!
//! The full install is a service in system mode; the child is a user that is no administrator. The connections have no socket and
//! carry the identity of a user, as the socket or the pipe would tell it (the same brain code as `system_mode.rs`). The cost of the
//! PIN hash is the cheap one of the tests (`Cost::TEST`); `src/family.rs` has the unit tests of the hash.

mod common;

use common::*;
use pulse_service::os::Identity;
use pulse_service::Running;
use pulse_types::model::{CallerKind, RunMode};
use pulse_types::registry::CALLS;
use pulse_types::session::CallClass;
use serde_json::{json, Value};

/// A 6-digit PIN that no other number of a test file looks like (a scan of the data folder for it must find nothing).
const PIN: &str = "482159";
const WRONG: &str = "111111";

fn who(uid: u32, name: &str, admin: bool) -> Identity {
    Identity { sys_kind: pulse_service::os::os_code(), sys_id: format!("{uid}:{name}"), admin, account_admin: admin, pid: None, audit_token: None, impersonation: None }
}

fn kid() -> Identity {
    who(701, "annakid", false)
}

fn system(name: &str) -> Rig {
    Rig::start_with(name, |c| c.run_mode = RunMode::System)
}

/// A connection of one user, with `hello` done as this client kind.
fn face(rig: &Rig, who: &Identity, kind: &str) -> Loc {
    let mut c = Loc::new(rig.svc().attach_local(who.clone()));
    let r = c.hello(rig.svc(), kind);
    assert!(r.get("result").is_some(), "hello: {r}");
    c
}

fn reason(r: &Value) -> &str {
    r["error"]["data"]["reason"].as_str().unwrap_or("")
}

fn family(c: &mut Loc, svc: &Running) -> Value {
    result_of(&c.call(svc, "status.get", json!({})))["family"].clone()
}

/// An administrator turns family mode on for the child `annakid`. The child connection must be open: Pulse knows a user
/// from the first connection.
fn switch_on(_c: &mut Loc, svc: &Running) {
    switch_on_with(svc, PIN);
}

fn switch_on_with(svc: &Running, pin: &str) {
    let mut admin = Loc::new(svc.attach_local(who(0, "root", true)));
    assert!(admin.hello(svc, "cli").get("result").is_some());
    let r = admin.call(svc, "family.set", json!({ "on": true, "pin": pin, "user": "annakid" }));
    assert_eq!(result_of(&r)["on"], json!(true), "{r}");
    admin.close();
}

///: on a PC-wide install a standard user cannot turn family mode on, not even for their own account; an administrator can.
#[test]
fn only_an_administrator_turns_family_mode_on() {
    let rig = system("family-admin-only");
    let svc = rig.svc();
    let mut k = face(&rig, &kid(), "screen");
    let r = k.call(svc, "family.set", json!({ "on": true, "pin": PIN }));
    assert_eq!((error_name(&r), reason(&r)), ("not_allowed", "admin_needed"), "{r}");
    let r = k.call(svc, "family.set", json!({ "on": true, "pin": PIN, "user": "annakid" }));
    assert_eq!((error_name(&r), reason(&r)), ("not_allowed", "admin_needed"), "{r}");
    assert_eq!(family(&mut k, svc)["on"], json!(false), "nothing was switched on");
    let mut admin = face(&rig, &who(0, "root", true), "cli");
    let r = admin.call(svc, "family.set", json!({ "on": true, "pin": PIN, "user": "nobody" }));
    assert_eq!((error_name(&r), reason(&r)), ("bad_params", "unknown_user"), "{r}");
    let r = admin.call(svc, "family.set", json!({ "on": true, "pin": PIN, "user": "annakid" }));
    assert_eq!(result_of(&r)["on"], json!(true), "{r}");
    assert_eq!(family(&mut k, svc)["on"], json!(true), "the child is locked now");
    assert_eq!(family(&mut admin, svc)["on"], json!(false), "the administrator's own account is untouched");
    open(&mut k, svc);
    rig.stop();
}

/// Review 2026-12-20, door item 8: a child whose account is an administrator is refused by `family.set` with `user` also when that
/// child has no connection at the moment: the answer of their last connection counts.
#[test]
fn an_administrator_child_without_a_connection_is_refused() {
    let rig = system("family-admin-child");
    let svc = rig.svc();
    let boss = who(702, "bosskid", true);
    let b = face(&rig, &boss, "screen");
    b.close();
    let mut admin = face(&rig, &who(0, "root", true), "cli");
    let r = admin.call(svc, "family.set", json!({ "on": true, "pin": PIN, "user": "bosskid" }));
    assert_eq!((error_name(&r), reason(&r)), ("not_allowed", "child_is_admin"), "{r}");
    rig.stop();
}

/// The `user` and `on` of each listed account.
fn users_of(r: &Value) -> Value {
    json!(result_of(r)["users"].as_array().expect("a list").iter().map(|u| json!({ "user": u["user"], "on": u["on"] })).collect::<Vec<_>>())
}

///: the screen of an administrator lists the other accounts with `family.users`; a standard user and the light version are refused.
#[test]
fn family_users_lists_the_other_accounts_for_an_administrator_only() {
    let rig = system("family-users");
    let svc = rig.svc();
    let mut k = face(&rig, &kid(), "screen");
    let r = k.call(svc, "family.users", json!({}));
    assert_eq!((error_name(&r), reason(&r)), ("not_allowed", "admin_needed"), "{r}");
    let mut admin = face(&rig, &who(0, "root", true), "screen");
    let r = admin.call(svc, "family.users", json!({}));
    assert_eq!(users_of(&r), json!([{ "user": "701:annakid", "on": false }]), "{r}");
    // Unix ids carry the name; on Windows the made-up id has no account, so the raw id stands in.
    if cfg!(unix) {
        assert_eq!(result_of(&r)["users"][0]["name"], json!("annakid"), "a parent reads a name, never an id");
    }
    switch_on(&mut k, svc);
    let r = admin.call(svc, "family.users", json!({}));
    assert_eq!(users_of(&r), json!([{ "user": "701:annakid", "on": true }]), "{r}");
    let mut tool = face(&rig, &who(0, "root", true), "mcp");
    assert_eq!(error_name(&tool.call(svc, "family.users", json!({}))), "not_allowed", "an AI may not list the accounts");
    rig.stop();
    let rig = Rig::start("family-users-light");
    let mut c = rig.local();
    c.hello(rig.svc(), "screen");
    let r = c.call(rig.svc(), "family.users", json!({}));
    assert_eq!((error_name(&r), reason(&r)), ("not_allowed", "light_install"), "{r}");
    rig.stop();
}

fn open(c: &mut Loc, svc: &Running) {
    let r = c.call(svc, "pin.open", json!({ "pin": PIN }));
    assert_eq!(result_of(&r)["expires_after_seconds"], json!(600), "{r}");
}

/// Security: every `pin.open` is a full hash on the one brain thread, so a user gets a few tries at once and then one a
/// second, right or wrong. The test clock does not move, so the tries do not come back by themselves.
#[test]
fn pin_open_is_limited_for_each_user_so_it_cannot_hold_the_brain() {
    let rig = system("family-pin-rate");
    let svc = rig.svc();
    let mut k = face(&rig, &kid(), "screen");
    switch_on(&mut k, svc);
    for i in 0..10 {
        let mut c = face(&rig, &kid(), "screen");
        let r = c.call(svc, "pin.open", json!({ "pin": PIN }));
        assert!(r.get("result").is_some(), "try {i}: {r}");
    }
    let mut c = face(&rig, &kid(), "screen");
    let r = c.call(svc, "pin.open", json!({ "pin": PIN }));
    assert_eq!(error_name(&r), "busy", "{r}");
    assert_eq!(r["error"]["data"]["retry_after_ms"], json!(1000), "{r}");
    rig.stop();
}

fn min(n: i64) -> i64 {
    T0_UTC + n * 60_000
}

fn is_locked(r: &Value) -> bool {
    r["error"]["name"] == json!("pin_required")
}

/// The reason in the plan: "family.set is refused there, and the screen says why". The light version runs as the child.
#[test]
fn family_mode_is_refused_in_the_light_version_and_says_why() {
    let rig = Rig::start("family-light");
    let svc = rig.svc();
    let mut c = rig.local();
    c.hello(svc, "screen");
    let f = family(&mut c, svc);
    assert_eq!((f["light"].clone(), f["on"].clone()), (json!(true), json!(false)), "{f}");
    let r = c.call(svc, "family.set", json!({ "on": true, "pin": PIN }));
    assert_eq!(error_name(&r), "not_allowed", "{r}");
    assert_eq!(reason(&r), "light_install", "{r}");
    assert_eq!(family(&mut c, svc)["on"], json!(false), "nothing was switched on");
    // Nothing is locked: the person owns this Pulse.
    assert!(c.call(svc, "goal.set", json!({ "minutes": 60 })).get("result").is_some());
    rig.stop();
}

/// The child's account is checked: an administrator can remove Pulse, so family mode cannot hold on that account.
#[test]
fn an_administrator_account_cannot_hold_family_mode() {
    let rig = system("family-admin");
    let svc = rig.svc();
    let mut c = face(&rig, &who(0, "root", true), "screen");
    let f = family(&mut c, svc);
    assert_eq!((f["child_is_admin"].clone(), f["light"].clone()), (json!(true), json!(false)), "{f}");
    let r = c.call(svc, "family.set", json!({ "on": true, "pin": PIN }));
    assert_eq!(error_name(&r), "not_allowed", "{r}");
    assert_eq!(reason(&r), "child_is_admin", "{r}");
    // A standard account can.
    let mut k = face(&rig, &kid(), "screen");
    assert_eq!(family(&mut k, svc)["child_is_admin"], json!(false));
    switch_on(&mut k, svc);
    rig.stop();
}

#[test]
fn a_pin_has_exactly_six_digits_not_an_easy_one_and_family_mode_needs_one() {
    let rig = system("family-pin-form");
    let svc = rig.svc();
    let mut c = face(&rig, &kid(), "screen");
    // 4 and 5 digits, too long, not digits: refused for the length. Easy 6-digit ones: refused for being easy.
    for (bad, why) in [
        ("", "bad_pin_length"),
        ("123", "bad_pin_length"),
        ("4829", "bad_pin_length"),
        ("48215", "bad_pin_length"),
        ("4821590", "bad_pin_length"),
        ("12a456", "bad_pin_length"),
        ("12 456", "bad_pin_length"),
        ("000000", "pin_too_easy"),
        ("777777", "pin_too_easy"),
        ("123456", "pin_too_easy"),
        ("654321", "pin_too_easy"),
        ("121212", "pin_too_easy"),
        ("112233", "pin_too_easy"),
    ] {
        let r = c.call(svc, "family.set", json!({ "on": true, "pin": bad }));
        assert_eq!(error_name(&r), "bad_params", "{bad}: {r}");
        assert_eq!(reason(&r), why, "{bad}: {r}");
        assert!(!r.to_string().contains(&format!("\"{bad}\"")) || bad.is_empty(), "the error repeats the PIN: {r}");
    }
    let mut admin = face(&rig, &who(0, "root", true), "cli");
    let r = admin.call(svc, "family.set", json!({ "on": true, "user": "annakid" }));
    assert_eq!(reason(&r), "field_missing", "{r}");
    // The same rule holds for the administrator's call for the child, and a refused PIN turns nothing on.
    for (bad, why) in [("4829", "bad_pin_length"), ("48215", "bad_pin_length"), ("999999", "pin_too_easy")] {
        let r = admin.call(svc, "family.set", json!({ "on": true, "pin": bad, "user": "annakid" }));
        assert_eq!(reason(&r), why, "{bad}: {r}");
    }
    assert_eq!(family(&mut c, svc)["on"], json!(false));
    // A good 6-digit PIN is accepted.
    switch_on(&mut c, svc);
    assert_eq!(family(&mut c, svc)["on"], json!(true));
    rig.stop();
}

/// The wrong way of the card: a lock in the screen only. This test uses the door directly, as the child, with every call of the
/// registry, and checks each answer against the "Family lock" line of the call.
#[test]
fn every_call_of_the_door_is_held_to_its_family_lock_line_as_the_child() {
    let rig = system("family-walk");
    let svc = rig.svc();
    let mut c = face(&rig, &kid(), "cli");
    switch_on(&mut c, svc);
    let mut locked = 0;
    let mut open_calls = 0;
    for call in CALLS {
        if matches!(call.class, CallClass::Helper) || !call.callers.contains(&CallerKind::OsUser) || call.name == "hello" {
            continue;
        }
        let r = c.call(svc, call.name, json!({}));
        assert_eq!(is_locked(&r), call.family_lock, "`{}`: its lock line says {}, the door answered {r}", call.name, call.family_lock);
        if call.family_lock {
            locked += 1;
        } else {
            open_calls += 1;
        }
    }
    assert!(locked >= 30 && open_calls >= 20, "the walk saw {locked} locked and {open_calls} open calls");
    // The child can always read every rule and their own data.
    for read in ["rules.get", "controls.get", "settings.get", "categories.get", "usage.today"] {
        let r = c.call(svc, read, json!({}));
        assert!(r.get("result").is_some(), "{read}: {r}");
    }
    rig.stop();
}

/// The PIN session: bound to one connection and one user, opens only with the right PIN, closes with `pin.close`.
#[test]
fn a_pin_session_is_bound_to_one_connection_and_one_user() {
    let rig = system("family-session");
    let svc = rig.svc();
    let anna = kid();
    let ben = who(702, "benkid", false);
    let mut parent = face(&rig, &anna, "screen");
    let mut other = face(&rig, &anna, "screen");
    let mut b = face(&rig, &ben, "screen");
    switch_on(&mut parent, svc);

    // Not in a session: locked. A wrong PIN opens nothing, and the error never holds the PIN.
    assert!(is_locked(&parent.call(svc, "goal.set", json!({ "minutes": 90 }))));
    let r = parent.call(svc, "pin.open", json!({ "pin": WRONG }));
    assert_eq!((error_name(&r), reason(&r)), ("bad_params", "pin_wrong"), "{r}");
    assert!(!r.to_string().contains(WRONG), "{r}");
    assert_eq!(family(&mut parent, svc)["pin_session"], json!(false));
    open(&mut parent, svc);

    // The session is this connection only.
    assert_eq!(family(&mut parent, svc)["pin_session"], json!(true));
    assert_eq!(family(&mut other, svc)["pin_session"], json!(false), "another connection of the same user");
    assert!(parent.call(svc, "goal.set", json!({ "minutes": 90 })).get("result").is_some());
    assert!(is_locked(&other.call(svc, "goal.set", json!({ "minutes": 30 }))));
    // The child sees the rule the parent set.
    assert_eq!(result_of(&other.call(svc, "rules.get", json!({})))["goal"]["minutes"], json!(90));

    // Every call that has the lock passes in the session (the stop is left out; a test does not stop its own service).
    for call in CALLS {
        if !call.family_lock || call.name == "service.stop" || !call.callers.contains(&CallerKind::PinSession) {
            continue;
        }
        let r = parent.call(svc, call.name, json!({}));
        assert!(!is_locked(&r), "`{}` in a PIN session: {r}", call.name);
    }

    // Another user is not touched: no family mode, so no lock and no PIN to type.
    assert_eq!(family(&mut b, svc)["on"], json!(false));
    assert!(b.call(svc, "goal.set", json!({ "minutes": 20 })).get("result").is_some());
    let r = b.call(svc, "pin.open", json!({ "pin": PIN }));
    assert_eq!(reason(&r), "family_off", "{r}");
    assert_eq!(result_of(&parent.call(svc, "rules.get", json!({})))["goal"]["minutes"], json!(90), "ben did not change anna");

    // `pin.close` ends the session; a second close is not allowed (the connection is not a PIN session any more).
    assert!(parent.call(svc, "pin.close", json!({})).get("result").is_some());
    assert!(is_locked(&parent.call(svc, "goal.set", json!({ "minutes": 10 }))));
    assert_eq!(error_name(&parent.call(svc, "pin.close", json!({}))), "not_allowed");
    // A connection that is not in a session cannot open `pin.open` twice over a session either.
    open(&mut parent, svc);
    assert_eq!(error_name(&parent.call(svc, "pin.open", json!({ "pin": PIN }))), "not_allowed");
    rig.stop();
}

/// A session ends 10 minutes after the PIN, whatever the calls (door item 2).
#[test]
fn a_pin_session_ends_ten_minutes_after_the_pin_even_with_calls() {
    let rig = system("family-expiry");
    let svc = rig.svc();
    let mut c = face(&rig, &kid(), "screen");
    switch_on(&mut c, svc);
    open(&mut c, svc);
    // A call at 9 minutes: the session is still open, and the call does not move its end.
    rig.set_utc(min(9));
    assert_eq!(family(&mut c, svc)["pin_session"], json!(true), "after 9 minutes");
    assert!(c.call(svc, "goal.set", json!({ "minutes": 50 })).get("result").is_some());
    // At 10 minutes and a second after the PIN: the session is over, the next call is the child's.
    rig.set_utc(min(10) + 1_000);
    assert!(is_locked(&c.call(svc, "goal.set", json!({ "minutes": 40 }))));
    assert_eq!(family(&mut c, svc)["pin_session"], json!(false));
    // The PIN opens a new one.
    open(&mut c, svc);
    assert!(c.call(svc, "goal.set", json!({ "minutes": 40 })).get("result").is_some());
    rig.stop();
}

/// The unlock time is a family-mode setting: default 10 minutes, set only in a PIN session, 5, 10, 30 or 0 ("until I lock it").
#[test]
fn the_parent_chooses_how_long_the_pin_unlocks() {
    let rig = system("family-unlock-time");
    let svc = rig.svc();
    let mut c = face(&rig, &kid(), "screen");
    switch_on(&mut c, svc);
    assert_eq!(family(&mut c, svc)["unlock_minutes"], json!(10), "the default");
    // The child cannot set it: it needs the PIN session.
    assert!(is_locked(&c.call(svc, "family.set", json!({ "on": true, "unlock_minutes": 30 }))));
    open(&mut c, svc);
    let bad = c.call(svc, "family.set", json!({ "on": true, "unlock_minutes": 7 }));
    assert_eq!((error_name(&bad), reason(&bad)), ("bad_params", "bad_unlock"), "{bad}");
    assert_eq!(family(&mut c, svc)["unlock_minutes"], json!(10));
    // 5 minutes: the next session ends 5 minutes after the PIN.
    assert!(c.call(svc, "family.set", json!({ "on": true, "unlock_minutes": 5 })).get("result").is_some());
    assert_eq!(family(&mut c, svc)["unlock_minutes"], json!(5));
    c.call(svc, "pin.close", json!({}));
    let r = c.call(svc, "pin.open", json!({ "pin": PIN }));
    assert_eq!(result_of(&r)["expires_after_seconds"], json!(300), "{r}");
    rig.set_utc(min(4));
    assert_eq!(family(&mut c, svc)["pin_session"], json!(true), "after 4 minutes");
    rig.set_utc(min(5) + 1_000);
    assert!(is_locked(&c.call(svc, "goal.set", json!({ "minutes": 40 }))), "after 5 minutes and a second");
    // 0: until the parent locks it. A long time later the session still holds, and `pin.close` ends it.
    let r = c.call(svc, "pin.open", json!({ "pin": PIN }));
    assert_eq!(result_of(&r)["expires_after_seconds"], json!(300), "{r}");
    assert!(c.call(svc, "family.set", json!({ "on": true, "unlock_minutes": 0 })).get("result").is_some());
    c.call(svc, "pin.close", json!({}));
    let r = c.call(svc, "pin.open", json!({ "pin": PIN }));
    assert_eq!(result_of(&r)["expires_after_seconds"], json!(0), "{r}");
    rig.set_utc(min(600));
    assert_eq!(family(&mut c, svc)["pin_session"], json!(true), "ten hours later");
    c.call(svc, "pin.close", json!({}));
    assert_eq!(family(&mut c, svc)["pin_session"], json!(false));
    rig.stop();
}

/// Switching off needs the session, ends every session of the user, removes the lock, and keeps the rules.
#[test]
fn switching_family_mode_off_needs_the_pin_and_keeps_the_rules() {
    let rig = system("family-off");
    let svc = rig.svc();
    let mut parent = face(&rig, &kid(), "screen");
    let mut other = face(&rig, &kid(), "screen");
    switch_on(&mut parent, svc);
    assert!(is_locked(&other.call(svc, "family.set", json!({ "on": false }))), "the child cannot switch it off");
    open(&mut parent, svc);
    open(&mut other, svc);
    assert!(parent.call(svc, "goal.set", json!({ "minutes": 70 })).get("result").is_some());
    let r = parent.call(svc, "family.set", json!({ "on": false }));
    assert_eq!(result_of(&r)["on"], json!(false), "{r}");
    assert_eq!(family(&mut other, svc)["pin_session"], json!(false), "every session of the user ended");
    assert_eq!(family(&mut other, svc)["on"], json!(false));
    // No lock now, and the rule stays.
    assert!(other.call(svc, "goal.set", json!({ "minutes": 80 })).get("result").is_some());
    assert_eq!(error_name(&other.call(svc, "pin.open", json!({ "pin": PIN }))), "bad_params");
    // A PIN can be changed in a session, and the old one no longer opens.
    switch_on(&mut other, svc);
    open(&mut other, svc);
    assert!(other.call(svc, "family.set", json!({ "on": true, "pin": "908712" })).get("result").is_some());
    assert!(other.call(svc, "pin.close", json!({})).get("result").is_some());
    assert_eq!(reason(&other.call(svc, "pin.open", json!({ "pin": PIN }))), "pin_wrong");
    assert!(other.call(svc, "pin.open", json!({ "pin": "908712" })).get("result").is_some());
    rig.stop();
}

/// Wrong tries slow down: from the 5th, 1 minute, then doubling; the wait is kept over a restart; a right PIN clears the count; the
/// PIN is never written to the data folder.
#[test]
fn wrong_tries_slow_down_and_the_wait_survives_a_restart() {
    let rig = system("family-wait");
    let dir = rig.dir.clone();
    let svc = rig.svc();
    let mut c = face(&rig, &kid(), "screen");
    switch_on(&mut c, svc);
    for n in 1..=4 {
        let r = c.call(svc, "pin.open", json!({ "pin": WRONG }));
        assert_eq!((error_name(&r), reason(&r)), ("bad_params", "pin_wrong"), "try {n}: {r}");
        assert!(r["error"]["data"].get("retry_after_ms").is_none(), "no wait before the 5th try: {r}");
    }
    let r = c.call(svc, "pin.open", json!({ "pin": WRONG }));
    assert_eq!(r["error"]["data"]["retry_after_ms"], json!(60_000), "the 5th wrong try starts 1 minute: {r}");
    // During the wait even the right PIN is refused, and the refusal is not counted.
    let r = c.call(svc, "pin.open", json!({ "pin": PIN }));
    assert_eq!(error_name(&r), "busy", "{r}");
    assert_eq!(r["error"]["data"]["retry_after_ms"], json!(60_000), "{r}");
    assert_eq!(family(&mut c, svc)["wait_seconds"], json!(60));

    // A restart at 30 s changes nothing: family mode is on, the wait goes on.
    rig.set_utc(T0_UTC + 30_000);
    rig.stop();
    let rig = Rig::start_in(&dir, T0_UTC + 30_000, |c| c.run_mode = RunMode::System);
    let svc = rig.svc();
    let mut c = face(&rig, &kid(), "screen");
    assert_eq!(family(&mut c, svc)["on"], json!(true), "family mode is kept over a restart");
    assert!(is_locked(&c.call(svc, "goal.set", json!({ "minutes": 90 }))));
    let r = c.call(svc, "pin.open", json!({ "pin": PIN }));
    assert_eq!(error_name(&r), "busy", "{r}");
    assert_eq!(r["error"]["data"]["retry_after_ms"], json!(30_000), "the wait is the old one, 30 s are left: {r}");

    // After the minute a wrong try is the 6th: 2 minutes.
    rig.set_utc(T0_UTC + 61_000);
    let r = c.call(svc, "pin.open", json!({ "pin": WRONG }));
    assert_eq!(r["error"]["data"]["retry_after_ms"], json!(120_000), "{r}");
    rig.set_utc(T0_UTC + 61_000 + 119_000);
    assert_eq!(error_name(&c.call(svc, "pin.open", json!({ "pin": PIN }))), "busy");
    rig.set_utc(T0_UTC + 61_000 + 121_000);
    // The right PIN tells the parent the count (kept over the restart: 4 + the 5th + the 6th) and when the last one was, once.
    let r = c.call(svc, "pin.open", json!({ "pin": PIN }));
    assert_eq!(result_of(&r)["wrong_tries"], json!(6), "{r}");
    assert_eq!(result_of(&r)["last_wrong_ms"], json!(T0_UTC + 61_000), "{r}");
    // The right PIN cleared the count: the next 5th wrong try is 1 minute again.
    assert!(c.call(svc, "pin.close", json!({})).get("result").is_some());
    let mut last = Value::Null;
    for _ in 0..5 {
        last = c.call(svc, "pin.open", json!({ "pin": WRONG }));
    }
    assert_eq!(last["error"]["data"]["retry_after_ms"], json!(60_000), "{last}");

    // The PIN is not in any file of the data folder (the hash is in the encrypted data file, the logs say "a wrong PIN").
    rig.stop();
    let mut seen = 0;
    let mut stack = vec![dir];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).expect("read the data folder").flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(bytes) = std::fs::read(&p) {
                seen += 1;
                for pin in [PIN, WRONG] {
                    assert!(!bytes.windows(pin.len()).any(|w| w == pin.as_bytes()), "{} holds a PIN", p.display());
                }
            }
        }
    }
    assert!(seen > 0, "the scan saw no file");
}

/// An AI asks for a change; the child cannot approve it, the PIN session can. An AI never touches the PIN or the switch.
#[test]
fn an_ai_change_waits_for_the_pin_sessions_confirm_and_never_for_the_childs() {
    let rig = system("family-mcp");
    let svc = rig.svc();
    let mut child = face(&rig, &kid(), "cli");
    let mut parent = face(&rig, &kid(), "screen");
    let mut ai = face(&rig, &kid(), "mcp");
    switch_on(&mut child, svc);
    open(&mut parent, svc);

    let asked = ai.call(svc, "goal.set", json!({ "minutes": 45 }));
    assert_eq!(error_name(&asked), "needs_confirm", "an AI change waits for a confirm, also in family mode: {asked}");
    let id = asked["error"]["data"]["confirm_id"].as_str().expect("a confirm id").to_string();
    assert_eq!(result_of(&child.call(svc, "rules.get", json!({})))["goal"]["minutes"], Value::Null, "nothing changed before the answer");

    // The child's answer, with the child's own connection: refused by the lock, and the request still waits.
    let r = child.call(svc, "confirm.answer", json!({ "confirm_id": id, "answer": "yes", "input": "typed" }));
    assert!(is_locked(&r), "{r}");
    let pending = result_of(&child.call(svc, "confirm.pending", json!({}))).clone();
    assert_eq!(pending["requests"].as_array().map(Vec::len), Some(1), "{pending}");
    // The AI itself can not answer, open a PIN session or switch family mode.
    for (call, params) in [
        ("confirm.answer", json!({ "confirm_id": id, "answer": "yes", "input": "click" })),
        ("pin.open", json!({ "pin": PIN })),
        ("pin.close", json!({})),
        ("family.set", json!({ "on": false })),
    ] {
        let r = ai.call(svc, call, params);
        assert_eq!(error_name(&r), "not_allowed", "{call} from an AI: {r}");
    }
    // The parent answers in the session.
    let r = parent.call(svc, "confirm.answer", json!({ "confirm_id": id, "answer": "yes", "input": "click" }));
    assert_eq!(result_of(&r)["outcome"], json!("approved"), "{r}");
    assert_eq!(result_of(&child.call(svc, "rules.get", json!({})))["goal"]["minutes"], json!(45));
    rig.stop();
}

/// Developer mode needs the PIN in family mode, and a `tool` (a program that the child writes) is an `os_user` like the rest.
#[test]
fn developer_mode_and_a_tool_do_not_get_around_the_lock() {
    let rig = system("family-tool");
    let svc = rig.svc();
    let mut child = face(&rig, &kid(), "cli");
    let mut parent = face(&rig, &kid(), "screen");
    let mut tool = face(&rig, &kid(), "tool");
    switch_on(&mut child, svc);
    assert!(is_locked(&child.call(svc, "developer.set", json!({ "on": true }))), "developer mode needs the PIN");
    open(&mut parent, svc);
    // In system mode developer mode is not offered at all (review finding L1), also to the PIN session.
    assert_eq!(error_name(&parent.call(svc, "developer.set", json!({ "on": true }))), "not_available");
    // With no developer mode a tool may not change anything (client_kind), so the lock is not reached.
    let r = tool.call(svc, "goal.set", json!({ "minutes": 30 }));
    assert_eq!(error_name(&r), "not_allowed", "{r}");
    for (call, params) in [("pin.open", json!({ "pin": PIN })), ("family.set", json!({ "on": false })), ("pin.close", json!({}))] {
        assert_eq!(error_name(&tool.call(svc, call, params)), "not_allowed", "{call} from a tool");
    }
    // The only way to a PIN session is `pin.open` from a face of Pulse.
    assert_eq!(family(&mut tool, svc)["pin_session"], json!(false));
    rig.stop();
}

/// Review finding L1: an install that had developer mode on before the fix keeps `developer.json` with the flag set. In system mode
/// the flag counts for nothing: a `tool` may not change anything, so it never reaches the family lock, and nobody can switch the
/// flag off because `developer.set` is refused.
#[test]
fn a_stored_developer_flag_does_not_let_a_tool_write_in_system_mode() {
    let dir = test_dir("family-stored-dev");
    std::fs::write(dir.join("developer.json"), br#"{"developer":true}"#).expect("write the old flag");
    let rig = Rig::start_in(&dir, T0_UTC, |c| c.run_mode = RunMode::System);
    let svc = rig.svc();
    let mut child = face(&rig, &kid(), "cli");
    let mut tool = face(&rig, &kid(), "tool");
    switch_on(&mut child, svc);
    let r = tool.call(svc, "goal.set", json!({ "minutes": 30 }));
    assert_eq!(error_name(&r), "not_allowed", "{r}");
    assert_eq!(reason(&r), "client_kind", "{r}");
    rig.stop();
}

/// The screen writes the place of its window and the first-run mark with no person at the keys; they are not rules.
#[test]
fn the_notes_of_the_window_are_not_locked_but_any_other_setting_is() {
    let rig = system("family-window");
    let svc = rig.svc();
    let mut c = face(&rig, &kid(), "screen");
    switch_on(&mut c, svc);
    for ok in [json!({ "window_state": "10,10,800,600,0" }), json!({ "first_run_completed": true }), json!({ "import_notice_closed": true, "close_to_tray_hint_shown": true })] {
        let r = c.call(svc, "settings.set", ok.clone());
        assert!(r.get("result").is_some(), "{ok}: {r}");
    }
    for locked in [json!({ "theme": "light" }), json!({ "window_state": "1,1,1,1,0", "theme": "light" }), json!({}), json!({ "retention_months": 3 })] {
        let r = c.call(svc, "settings.set", locked.clone());
        assert!(is_locked(&r), "{locked}: {r}");
    }
    rig.stop();
}

/// The web address of developer mode (the bridge) acts for a read key, which reaches only calls of the class read that have no
/// family lock, so the bridge can never open the PIN or a locked change.
#[test]
fn a_read_key_and_a_linked_device_never_reach_the_pin_calls() {
    for call in CALLS {
        if matches!(call.name, "pin.open" | "pin.close" | "family.set") {
            assert!(!call.callers.contains(&CallerKind::ReadKey) && !call.callers.contains(&CallerKind::LinkedDevice), "{}", call.name);
        }
        if call.callers.contains(&CallerKind::ReadKey) {
            assert!(matches!(call.class, CallClass::Session | CallClass::Read | CallClass::Events) && !call.family_lock, "{}", call.name);
        }
    }
}

/// `rules.get` says who set a rule (`set_by`): a parent in a PIN session marks it; a rule changed with family mode off has no mark;
/// the child reads the mark.
#[test]
fn rules_get_says_who_set_a_rule() {
    let rig = system("family-set-by");
    let svc = rig.svc();
    let mut child = face(&rig, &kid(), "screen");
    let mut parent = face(&rig, &kid(), "screen");
    // Before family mode: no mark.
    assert!(child.call(svc, "goal.set", json!({ "minutes": 60 })).get("result").is_some());
    assert!(result_of(&child.call(svc, "rules.get", json!({})))["goal"].get("set_by").is_none());
    switch_on(&mut parent, svc);
    open(&mut parent, svc);
    assert!(parent.call(svc, "goal.set", json!({ "minutes": 90 })).get("result").is_some());
    assert!(parent.call(svc, "break.set", json!({ "enabled": true, "interval_minutes": 20 })).get("result").is_some());
    let rules = result_of(&child.call(svc, "rules.get", json!({}))).clone();
    assert_eq!(rules["goal"]["set_by"], json!("parent"), "{rules}");
    assert_eq!(rules["break"]["set_by"], json!("parent"), "{rules}");
    assert!(rules["winddown"].get("set_by").is_none(), "{rules}");
    // The mark goes when family mode is off and the person changes the rule.
    assert!(parent.call(svc, "family.set", json!({ "on": false })).get("result").is_some());
    assert!(child.call(svc, "goal.set", json!({ "minutes": 80 })).get("result").is_some());
    let rules = result_of(&child.call(svc, "rules.get", json!({}))).clone();
    assert!(rules["goal"].get("set_by").is_none(), "{rules}");
    assert_eq!(rules["break"]["set_by"], json!("parent"), "{rules}");
    rig.stop();
}

///: an administrator resets family mode of one user whose PIN is lost, with the service stopped. It refuses while the service
/// runs, for a caller who is no administrator and for an unknown user. It writes one line in the log. The rules stay, the PIN is gone.
#[test]
fn an_administrator_resets_a_lost_pin_with_the_service_stopped() {
    use pulse_service::family_reset::{reset, Done, Fault};
    let rig = system("family-reset");
    let dir = rig.dir.clone();
    let svc = rig.svc();
    let mut c = face(&rig, &kid(), "screen");
    switch_on(&mut c, svc);
    open(&mut c, svc);
    let r = c.call(svc, "goal.set", json!({ "minutes": 90 }));
    assert!(r.get("result").is_some(), "the parent sets a goal: {r}");
    c.close();
    let params = || pulse_store::OpenParams::new(T0_UTC, pulse_service::os::os_code(), "test").with_fixed_key(TEST_KEY);
    let root = Identity { admin: true, account_admin: true, ..who(0, "root", true) };
    let log_for = || pulse_service::log::Logger::open(&dir, Box::new(|| (T0_UTC, OFF)));
    let user = kid().sys_id;

    // The service runs: refused, and nothing changes.
    let r = reset(&dir, &user, &root, &params(), log_for);
    assert!(matches!(r, Err(Fault::ServiceRuns)), "{r:?}");
    rig.stop();

    // Not an administrator: refused.
    let r = reset(&dir, &user, &who(702, "anna", false), &params(), log_for);
    assert!(matches!(r, Err(Fault::NotAdmin)), "{r:?}");
    // An unknown user: refused.
    let r = reset(&dir, "nobody", &root, &params(), log_for);
    assert!(matches!(r, Err(Fault::UnknownUser(ref u)) if u == "nobody"), "{r:?}");
    // No data file in the folder: refused, and no file is made.
    let empty = test_dir("family-reset-empty");
    let r = reset(&empty, &user, &root, &params(), log_for);
    assert!(matches!(r, Err(Fault::NoData)), "{r:?}");
    assert!(!empty.join(pulse_store::DB_NAME).exists());
    let logs = |d: &std::path::Path| -> String {
        let mut text = String::new();
        for e in std::fs::read_dir(d.join("logs")).into_iter().flatten().flatten() {
            text.push_str(&std::fs::read_to_string(e.path()).unwrap_or_default());
        }
        text
    };
    assert!(!logs(&dir).contains("family mode was reset"), "a refusal writes no reset line");

    // The administrator resets it by the user name (macOS and Linux) or the whole system id.
    #[cfg(unix)]
    let name = "annakid".to_string();
    #[cfg(not(unix))]
    let name = user.clone();
    let r = reset(&dir, &name, &root, &params(), log_for);
    assert!(matches!(r, Ok(Done::Reset)), "{r:?}");
    let line = logs(&dir);
    assert!(line.contains("family mode was reset for the user"), "the reset is in the log: {line}");
    assert!(!line.contains(PIN), "the PIN is not in the log");
    // A second reset has nothing to do.
    assert!(matches!(reset(&dir, &name, &root, &params(), log_for), Ok(Done::WasOff)));

    // The service starts again: family mode is off, the goal of the parent stays, and a new PIN can be set.
    let rig = Rig::start_in(&dir, T0_UTC, |c| c.run_mode = RunMode::System);
    let svc = rig.svc();
    let mut c = face(&rig, &kid(), "screen");
    assert_eq!(family(&mut c, svc)["on"], json!(false));
    let r = c.call(svc, "rules.get", json!({}));
    assert_eq!(result_of(&r)["goal"]["minutes"], json!(90), "{r}");
    switch_on_with(svc, "135790");
    let r = c.call(svc, "pin.open", json!({ "pin": PIN }));
    assert_eq!((error_name(&r), reason(&r)), ("bad_params", "pin_wrong"), "the old PIN no longer opens: {r}");
    c.close();
    rig.stop();
}

/// The parent sees how many wrong PINs were typed since the last right one, and when the last one was. The right PIN is the moment
/// the parent sees it, and it sets both back to 0 (door `pin.open`).
#[test]
fn the_parent_sees_the_wrong_tries_once_and_the_right_pin_resets_them() {
    let rig = system("family-wrong-count");
    let svc = rig.svc();
    let mut c = face(&rig, &kid(), "screen");
    switch_on(&mut c, svc);
    let count = |r: &Value| (result_of(r)["wrong_tries"].clone(), result_of(r)["last_wrong_ms"].clone());
    // No wrong try yet: the first right PIN shows 0 and no time.
    let r = c.call(svc, "pin.open", json!({ "pin": PIN }));
    assert_eq!(count(&r), (json!(0), json!(0)), "{r}");
    assert!(c.call(svc, "pin.close", json!({})).get("result").is_some());
    // Three wrong tries at three moments (under the 5 that start a wait).
    for n in 1..=3 {
        rig.set_utc(T0_UTC + n * 1_000);
        let r = c.call(svc, "pin.open", json!({ "pin": WRONG }));
        assert_eq!(reason(&r), "pin_wrong", "try {n}: {r}");
    }
    // The child's own state does not carry the count.
    assert!(!c.call(svc, "status.get", json!({})).to_string().contains("last_wrong"));
    rig.set_utc(T0_UTC + 10_000);
    let r = c.call(svc, "pin.open", json!({ "pin": PIN }));
    assert_eq!(count(&r), (json!(3), json!(T0_UTC + 3_000)), "{r}");
    // Seen once: the next right PIN has nothing to report.
    assert!(c.call(svc, "pin.close", json!({})).get("result").is_some());
    let r = c.call(svc, "pin.open", json!({ "pin": PIN }));
    assert_eq!(count(&r), (json!(0), json!(0)), "{r}");
    rig.stop();
}
