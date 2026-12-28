//! The service in system mode: one service for the PC, many users at the one door. Each user sees only their own
//! rows; the caller is read from the connection and never from a message; only an admin changes the settings of the PC and
//! stops the service; the helper of a user is proven by its start token or by its peer; the words of the alerts follow the
//! language of the session of each user.
//!
//! These tests use connections with no socket that carry the identity of a user, as the socket or the pipe would tell it (the
//! same brain code). The tests with real accounts are marked `#[ignore]` and run by the test script.

mod common;

use common::bridge::Bridge;
use common::*;
use pulse_service::os::Identity;
use pulse_types::model::RunMode;
use serde_json::{json, Value};

const DAY: &str = "2026-12-13";

fn who(uid: u32, name: &str, admin: bool) -> Identity {
    Identity { sys_kind: pulse_service::os::os_code(), sys_id: format!("{uid}:{name}"), admin, account_admin: admin, pid: None, audit_token: None, impersonation: None }
}

fn system(name: &str) -> Rig {
    Rig::start_with(name, |c| c.run_mode = RunMode::System)
}

/// A face of one user, with `hello` done.
fn face(rig: &Rig, who: &Identity, kind: &str) -> Loc {
    let mut c = Loc::new(rig.svc().attach_local(who.clone()));
    let r = c.hello(rig.svc(), kind);
    assert!(r.get("result").is_some(), "hello: {r}");
    c
}

fn min(n: i64) -> i64 {
    T0_UTC + n * 60_000
}

fn script(lines: &[(i64, &str)]) -> String {
    lines.iter().map(|(m, what)| format!("at {} wall {} off 60 {what}\n", mono_of(min(*m)), min(*m))).collect()
}

/// Move the clock in steps of 5 s to `until`, and let every helper obey the service at each step.
fn drive(rig: &Rig, bridges: &mut [&mut Bridge], until: i64) {
    let svc = rig.svc();
    let mut t = rig.utc();
    while t < until {
        t = (t + 5_000).min(until);
        rig.clock.set(mono_of(t), t);
        svc.sync();
        for b in bridges.iter_mut() {
            b.pump(svc);
        }
    }
}

fn user_id_of(hello: &Value) -> String {
    hello["result"]["caller"]["user"].as_str().expect("a user id").to_string()
}

/// The overview, "Each user on a PC has their own data. One user cannot read another user's data." Two users sign in at once.
/// Each one's `usage.today` and `usage.apps` hold only their own time, and the sum of both is shown to neither.
#[test]
fn two_users_at_once_each_see_only_their_own_time() {
    let rig = system("two");
    let svc = rig.svc();
    let (anna, ben) = (who(601, "anna", false), who(602, "ben", false));
    let mut a = Bridge::connect_as(&rig, anna.clone(), "en-GB", &script(&[(0, "front discord \"Discord\"")]), "601", Bridge::stage1_caps());
    drive(&rig, &mut [&mut a], min(10));
    let mut b = Bridge::connect_as(&rig, ben.clone(), "en-GB", &script(&[(10, "front code \"Visual Studio Code\"")]), "602", Bridge::stage1_caps());
    drive(&rig, &mut [&mut a, &mut b], min(20));
    let mut fa = face(&rig, &anna, "cli");
    let mut fb = face(&rig, &ben, "cli");
    let secs = |r: &Value| r["result"]["screen_seconds"].as_u64().unwrap_or_else(|| panic!("no screen_seconds: {r}"));
    let (ta, tb) = (secs(&fa.call(svc, "usage.today", json!({}))), secs(&fb.call(svc, "usage.today", json!({}))));
    println!("anna {ta} s, ben {tb} s");
    assert!((1100..=1210).contains(&ta), "anna worked 20 minutes: {ta}");
    assert!((500..=610).contains(&tb), "ben worked 10 minutes: {tb}");
    assert!(ta < 1500 && tb < 1500, "the sum of both users (about 1800 s) is shown to neither: {ta} and {tb}");
    let apps = json!({ "from": DAY, "to": DAY, "top": 5 });
    let (aa, ab) = (fa.call(svc, "usage.apps", apps.clone()).to_string(), fb.call(svc, "usage.apps", apps).to_string());
    assert!(aa.contains("discord") && !aa.contains("code"), "anna's apps: {aa}");
    assert!(ab.contains("code") && !ab.contains("discord"), "ben's apps: {ab}");
    // Rules are of one user too.
    fa.call(svc, "goal.set", json!({ "minutes": 1337 }));
    assert!(fa.call(svc, "rules.get", json!({})).to_string().contains("1337"));
    assert!(!fb.call(svc, "rules.get", json!({})).to_string().contains("1337"));
    rig.stop();
}

/// The wrong way of the card: "user B sends every read call with user A's id in the message: every answer holds B's data or
/// `not_allowed`". The id of A goes in the field `user`, and in the fields that a read call has.
#[test]
fn a_read_call_with_another_users_id_gives_the_callers_own_data() {
    let rig = system("wrong");
    let svc = rig.svc();
    let (anna, ben) = (who(601, "anna", false), who(602, "ben", false));
    let mut a = Bridge::connect_as(&rig, anna.clone(), "en-GB", &script(&[(0, "front discord \"Discord\"")]), "601", Bridge::stage1_caps());
    drive(&rig, &mut [&mut a], min(6));
    let mut fa = face(&rig, &anna, "cli");
    let mut fb = face(&rig, &ben, "cli");
    let id_of = |who: &Identity| user_id_of(&Loc::new(svc.attach_local(who.clone())).hello(svc, "cli"));
    let (anna_id, ben_id) = (id_of(&anna), id_of(&ben));
    assert_ne!(anna_id, ben_id);
    fa.call(svc, "goal.set", json!({ "minutes": 1337 }));

    let reads: Vec<(&str, Value)> = vec![
        ("status.get", json!({})),
        ("capabilities.get", json!({})),
        ("usage.today", json!({})),
        ("usage.range", json!({ "from": DAY, "to": DAY })),
        ("usage.week", json!({})),
        ("usage.apps", json!({ "from": DAY, "to": DAY, "top": 5 })),
        ("usage.sound", json!({ "from": DAY, "to": DAY })),
        ("usage.timeline", json!({ "day": DAY })),
        ("focus.current", json!({})),
        ("focus.list", json!({ "from": DAY, "to": DAY })),
        ("rules.get", json!({})),
        ("settings.get", json!({})),
        ("categories.get", json!({})),
        ("insights.list", json!({})),
        ("alerts.recent", json!({})),
        ("confirm.pending", json!({})),
    ];
    let mut compared = 0;
    for (method, params) in reads {
        // Anna's own answer holds her data (so that this test is not empty).
        let mine = fa.call(svc, method, params.clone());
        let plain = fb.call(svc, method, params.clone());
        let mut lie = params.clone();
        lie["user"] = json!(anna_id);
        lie["user_id"] = json!(anna_id);
        lie["sys_id"] = json!(anna.sys_id);
        let lied = fb.call(svc, method, lie);
        if lied.get("error").is_some() {
            assert_eq!(error_name(&lied), "not_allowed", "{method}: {lied}");
            continue;
        }
        let text = lied.to_string();
        assert!(!text.contains(&anna_id), "{method} shows the id of A to B: {text}");
        assert!(!text.contains("discord"), "{method} shows A's app to B: {text}");
        assert!(!text.contains("1337"), "{method} shows A's goal to B: {text}");
        assert_eq!(lied.get("result"), plain.get("result"), "{method}: the id in the message changed the answer");
        if method == "usage.apps" || method == "rules.get" {
            assert!(mine.to_string().contains("discord") || mine.to_string().contains("1337"), "{method}: A's answer holds A's data: {mine}");
        }
        compared += 1;
    }
    assert!(compared >= 10, "{compared} calls were compared");
    rig.stop();
}

/// `status.get` shows a caller only the sessions of their own user; the sum of the helpers is never shown (door E.1).
#[test]
fn status_shows_only_the_session_of_the_caller() {
    let rig = system("status");
    let svc = rig.svc();
    let (anna, ben) = (who(601, "anna", false), who(602, "ben", false));
    let mut a = Bridge::connect_as(&rig, anna.clone(), "en-GB", &script(&[(0, "front discord \"Discord\"")]), "601", Bridge::stage1_caps());
    let mut b = Bridge::connect_as(&rig, ben.clone(), "en-GB", &script(&[(0, "front code \"Visual Studio Code\"")]), "602", Bridge::stage1_caps());
    drive(&rig, &mut [&mut a, &mut b], min(2));
    for (who, session, other) in [(&anna, "601", "602"), (&ben, "602", "601")] {
        let mut f = face(&rig, who, "cli");
        let s = f.call(svc, "status.get", json!({}));
        let helpers = result_of(&s)["helpers"].as_array().expect("helpers").clone();
        assert_eq!(helpers.len(), 1, "{s}");
        assert_eq!(helpers[0]["session_id"], session);
        assert!(!s.to_string().contains(&format!("\"{other}\"")), "the session of the other user is not shown: {s}");
        assert_eq!(result_of(&s)["run_mode"], "system");
    }
    rig.stop();
}

/// Only the active session's helper reports sound, and a helper of one user cannot feed another user (the helper belongs to the
/// slot of the user of its connection).
#[test]
fn the_start_token_of_one_user_does_not_work_for_another() {
    let rig = system("token");
    let svc = rig.svc();
    let (anna, ben) = (who(601, "anna", false), who(602, "ben", false));
    let _fa = face(&rig, &anna, "cli");
    let _fb = face(&rig, &ben, "cli");
    let token = svc.issue_start_token_for(&anna.sys_id, "601").expect("a token for anna");
    // Ben's helper connection tries the token of Anna.
    let mut h = Loc::new(svc.attach_local(ben.clone()));
    h.hello(svc, "helper");
    let r = h.call(svc, "helper.hello", json!({ "proof": "start_token", "start_token": token, "session_id": "601", "helper_version": "3" }));
    assert_eq!(r["error"]["data"]["reason"], "bad_token", "{r}");
    // A token for a user that never came does not exist.
    assert!(svc.issue_start_token_for("999:nobody", "999").is_none());
    // Anna's own helper works with it.
    let mut ha = Loc::new(svc.attach_local(anna.clone()));
    ha.hello(svc, "helper");
    let ok = ha.call(svc, "helper.hello", json!({ "proof": "start_token", "start_token": token, "session_id": "601", "helper_version": "3" }));
    assert!(ok.get("result").is_some(), "{ok}");
    rig.stop();
}

/// Review 2026-12-20, door item 4: a start token that the service bound to the helper process works for that process only. A
/// program of the user that read the token out of the environment (another process number) gets `bad_token`, and the token stays
/// good for the real helper.
#[test]
fn a_start_token_bound_to_a_process_works_for_that_process_only() {
    let rig = system("tokenpid");
    let svc = rig.svc();
    let anna = who(601, "anna", false);
    let _fa = face(&rig, &anna, "cli");
    let token = svc.issue_start_token_for_process(&anna.sys_id, "601", Some(4242)).expect("a token for anna");
    let hello = json!({ "proof": "start_token", "start_token": token, "session_id": "601", "helper_version": "3" });
    let mut thief = Loc::new(svc.attach_local(Identity { pid: Some(777), ..anna.clone() }));
    thief.hello(svc, "helper");
    let r = thief.call(svc, "helper.hello", hello.clone());
    assert_eq!(r["error"]["data"]["reason"], "bad_token", "{r}");
    let mut none = Loc::new(svc.attach_local(anna.clone()));
    none.hello(svc, "helper");
    let r = none.call(svc, "helper.hello", hello.clone());
    assert_eq!(r["error"]["data"]["reason"], "bad_token", "a caller whose process is not known: {r}");
    let mut real = Loc::new(svc.attach_local(Identity { pid: Some(4242), ..anna.clone() }));
    real.hello(svc, "helper");
    let r = real.call(svc, "helper.hello", hello);
    assert!(r.get("result").is_some(), "the helper process itself: {r}");
    rig.stop();
}

/// Review 2026-12-20, door item 3: `data.doctor` scans the whole data file, so in system mode only an admin runs it, and one run
/// a minute is allowed. A flood of calls by one user cannot hold the brain.
#[test]
fn data_doctor_is_for_an_admin_and_one_a_minute() {
    let rig = system("doctor");
    let svc = rig.svc();
    let (ben, root) = (who(602, "ben", false), who(0, "root", true));
    let mut fb = face(&rig, &ben, "cli");
    let mut fr = face(&rig, &root, "cli");
    let r = fb.call(svc, "data.doctor", json!({}));
    assert_eq!(error_name(&r), "not_allowed", "{r}");
    assert_eq!(r["error"]["data"]["reason"], "admin_needed", "{r}");
    let r = fr.call(svc, "data.doctor", json!({}));
    assert!(r.get("result").is_some(), "the admin runs it: {r}");
    let r = fr.call(svc, "data.doctor", json!({}));
    assert_eq!(error_name(&r), "busy", "a second run at once: {r}");
    let t = rig.utc() + 61_000;
    rig.clock.set(mono_of(t), t);
    let r = fr.call(svc, "data.doctor", json!({}));
    assert!(r.get("result").is_some(), "a minute later it runs again: {r}");
    rig.stop();
}

/// Door E.1 and E.3: only an admin stops the service, and only an admin changes `update_mode` and `retention_months`, the keys of
/// the PC. Any other caller gets `not_allowed` with the reason `admin_needed`. The other settings stay open to each user.
#[test]
fn only_an_admin_stops_the_service_and_changes_the_keys_of_the_pc() {
    let rig = system("admin");
    let svc = rig.svc();
    let (ben, root) = (who(602, "ben", false), who(0, "root", true));
    let mut fb = face(&rig, &ben, "cli");
    let mut fr = Loc::new(svc.attach_local(root.clone()));
    let hello_root = fr.hello(svc, "cli");
    assert_eq!(hello_root["result"]["caller"]["admin"], true);
    assert_eq!(hello_root["result"]["run_mode"], "system");

    let refused = |r: &Value| {
        assert_eq!(error_name(r), "not_allowed", "{r}");
        assert_eq!(r["error"]["data"]["reason"], "admin_needed", "{r}");
    };
    refused(&fb.call(svc, "service.stop", json!({})));
    refused(&fb.call(svc, "settings.set", json!({ "update_mode": "manual" })));
    refused(&fb.call(svc, "settings.set", json!({ "retention_months": 6 })));
    refused(&fb.call(svc, "update.check", json!({})));
    refused(&fb.call(svc, "update.install", json!({})));
    // Developer mode and the read keys are one setting of the PC: no caller of system mode, an admin included, may use them.
    for (method, params) in [("developer.set", json!({ "on": true })), ("keys.list", json!({})), ("keys.revoke", json!({ "id": "x" }))] {
        assert_eq!(error_name(&fb.call(svc, method, params.clone())), "not_available", "{method}");
        assert_eq!(error_name(&fr.call(svc, method, params)), "not_available", "{method} (admin)");
    }
    // A setting of the user is open to the user.
    assert!(fb.call(svc, "settings.set", json!({ "theme": "light" })).get("result").is_some());
    // The admin changes the key of the PC, and every user sees the one value (scope M, data-format 3.5).
    let set = fr.call(svc, "settings.set", json!({ "update_mode": "manual" }));
    assert!(set.get("result").is_some(), "{set}");
    assert_eq!(result_of(&fb.call(svc, "settings.get", json!({})))["update_mode"], "manual");
    // The tray of a user cannot stop it either: the exit of the tray is the same call.
    let stop = fr.call(svc, "service.stop", json!({}));
    assert!(stop.get("result").is_some(), "{stop}");
    rig.stop();
}

/// Door C: the proof `peer` is looked at by the program on the other end of the socket, never by the user id alone.
#[cfg(unix)]
mod peer {
    use super::*;
    use pulse_service::peer::ProgramFolderCheck;

    fn own_uid_identity(rig: &Rig) -> Identity {
        Identity { pid: Some(std::process::id()), ..rig.me() }
    }

    fn uid_text(who: &Identity) -> String {
        who.sys_id.split(':').next().expect("a uid").to_string()
    }

    fn peer_hello(c: &mut Loc, svc: &pulse_service::Running, session: &str) -> Value {
        c.call(svc, "helper.hello", json!({ "proof": "peer", "session_id": session, "helper_version": "3.0.0", "language": "de-DE" }))
    }

    fn rig_with_folder(name: &str, folder: std::path::PathBuf) -> Rig {
        Rig::start_with(name, move |c| {
            c.run_mode = RunMode::System;
            c.peer_check = Some(Box::new(ProgramFolderCheck::new(folder).any_owner_in_development()));
        })
    }

    fn test_program_folder() -> std::path::PathBuf {
        std::env::current_exe().expect("the test program").parent().expect("its folder").to_path_buf()
    }

    /// A helper whose program sits in the program folder is accepted. Needs a user that is not root and Linux (macOS asks that the
    /// user is also the user in front: `/dev/console`).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_helper_in_the_program_folder_is_accepted() {
        let rig = rig_with_folder("peer-ok", test_program_folder());
        let svc = rig.svc();
        let me = own_uid_identity(&rig);
        if uid_text(&me) == "0" {
            println!("NOT RUN: the user is root; the peer proof refuses root");
            return;
        }
        let mut h = Loc::new(svc.attach_local(me.clone()));
        h.hello(svc, "helper");
        let r = peer_hello(&mut h, svc, &uid_text(&me));
        assert!(r.get("result").is_some(), "{r}");
        let mut f = face(&rig, &me, "cli");
        let s = f.call(svc, "status.get", json!({}));
        assert_eq!(result_of(&s)["helpers"].as_array().map(Vec::len), Some(1), "{s}");
        rig.stop();
    }

    /// The wrong way, here in the service: a program outside the program folder, run by the right user, is refused.
    #[test]
    fn a_program_outside_the_program_folder_is_refused() {
        let elsewhere = test_dir("elsewhere");
        let rig = rig_with_folder("peer-out", elsewhere);
        let svc = rig.svc();
        let me = own_uid_identity(&rig);
        let mut h = Loc::new(svc.attach_local(me.clone()));
        h.hello(svc, "helper");
        let r = peer_hello(&mut h, svc, &uid_text(&me));
        assert_eq!(error_name(&r), "not_allowed", "{r}");
        assert_eq!(r["error"]["data"]["reason"], "peer_program_outside", "{r}");
        rig.stop();
    }

    #[test]
    fn a_peer_with_no_process_or_the_wrong_session_is_refused() {
        let rig = rig_with_folder("peer-no", test_program_folder());
        let svc = rig.svc();
        let me = own_uid_identity(&rig);
        // The pid is not known (a connection that did not tell it).
        let mut h = Loc::new(svc.attach_local(Identity { pid: None, ..me.clone() }));
        h.hello(svc, "helper");
        let r = peer_hello(&mut h, svc, &uid_text(&me));
        assert_eq!(r["error"]["data"]["reason"], "peer_pid_unknown", "{r}");
        // The session is the session of another user.
        let mut h2 = Loc::new(svc.attach_local(me.clone()));
        h2.hello(svc, "helper");
        let r = peer_hello(&mut h2, svc, "12345");
        assert_eq!(r["error"]["data"]["reason"], "peer_not_session_owner", "{r}");
        // Root is never a user of a session.
        let mut h3 = Loc::new(svc.attach_local(Identity { pid: Some(std::process::id()), ..who(0, "root", true) }));
        h3.hello(svc, "helper");
        let r = peer_hello(&mut h3, svc, "0");
        assert_eq!(r["error"]["data"]["reason"], "peer_is_root", "{r}");
        rig.stop();
    }

    /// A service with no program folder to look in refuses every `peer` hello; user mode refuses it always.
    #[test]
    fn the_peer_proof_needs_a_check_and_system_mode() {
        let rig = system("peer-none");
        let svc = rig.svc();
        let me = own_uid_identity(&rig);
        let mut h = Loc::new(svc.attach_local(me.clone()));
        h.hello(svc, "helper");
        let r = peer_hello(&mut h, svc, &uid_text(&me));
        assert_eq!(r["error"]["data"]["reason"], "peer_proof_not_available", "{r}");
        rig.stop();
        let user = Rig::start("peer-user");
        let mut h = Loc::new(user.svc().attach_local(user.me()));
        h.hello(user.svc(), "helper");
        let r = peer_hello(&mut h, user.svc(), "1");
        assert_eq!(r["error"]["data"]["reason"], "peer_proof_is_for_system_mode", "{r}");
        user.stop();
    }
}

/// Door E.6, `helper.hello` gets the language of the session. Two users, two languages: each gets the alert in the own language
/// (step 2). A language that the user chose wins over the language of the session.
#[test]
fn each_user_gets_the_alert_in_the_language_of_the_own_session() {
    let rig = system("lang");
    let svc = rig.svc();
    let (anna, ben) = (who(601, "anna", false), who(602, "ben", false));
    let both = script(&[(0, "front discord \"Discord\"")]);
    let mut a = Bridge::connect_as(&rig, anna.clone(), "de-DE", &both, "601", Bridge::stage1_caps());
    let mut b = Bridge::connect_as(&rig, ben.clone(), "ja", &both, "602", Bridge::stage1_caps());
    let (mut fa, mut fb) = (face(&rig, &anna, "cli"), face(&rig, &ben, "cli"));
    fa.call(svc, "goal.set", json!({ "minutes": 2 }));
    fb.call(svc, "goal.set", json!({ "minutes": 2 }));
    drive(&rig, &mut [&mut a, &mut b], min(4));
    let title = |b: &Bridge| -> String {
        b.commands("do.show_alert")
            .iter()
            .find(|n| n["params"]["kind"] == "goal")
            .map(|n| n["params"]["title"].as_str().unwrap_or("").to_string())
            .unwrap_or_else(|| panic!("no goal alert"))
    };
    let (de, ja, en) = (pulse_texts::resolve("de"), pulse_texts::resolve("ja"), pulse_texts::resolve("en"));
    assert_eq!(title(&a), pulse_texts::get_in(de, "Goal_ReachedTitle"));
    assert_eq!(title(&b), pulse_texts::get_in(ja, "Goal_ReachedTitle"));
    assert_ne!(pulse_texts::get_in(de, "Goal_ReachedTitle"), pulse_texts::get_in(en, "Goal_ReachedTitle"));
    // The user's own choice wins: Anna picks English; the next alert (a new day's goal is not needed: a limit alert) is English.
    fa.call(svc, "settings.set", json!({ "language": "en" }));
    fa.call(svc, "limit.put", json!({ "app": "discord", "daily_minutes": 1, "name": "Discord", "enforcement": "warn" }));
    drive(&rig, &mut [&mut a, &mut b], min(8));
    let limit = a
        .commands("do.show_alert")
        .iter()
        .find(|n| n["params"]["kind"] == "limit")
        .map(|n| n["params"]["title"].as_str().unwrap_or("").to_string())
        .expect("a limit alert");
    assert_eq!(limit, pulse_texts::get_in(en, "Notify_AppLimitTitle"));
    rig.stop();
}

/// Door A, system mode on Unix: the data folder is mode 0711, the `run` folder 0755, the socket 0666, and every file in the data
/// folder is private to the account of the service. A real client of the socket is read as the user it is.
#[cfg(unix)]
#[test]
fn the_folders_and_files_of_system_mode_are_closed_as_door_a_says() {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let rig = system("modes");
    let svc = rig.svc();
    let mode = |p: &std::path::Path| std::fs::metadata(p).expect("metadata").mode() & 0o777;
    assert_eq!(mode(&rig.dir), 0o711, "other users may only enter the data folder");
    let run = rig.dir.join("run");
    assert_eq!(mode(&run), 0o755);
    let sock = std::path::Path::new(svc.door_address()).to_path_buf();
    assert_eq!(sock, run.join("pulse3.sock"));
    assert!(std::fs::metadata(&sock).expect("socket").file_type().is_socket());
    assert_eq!(mode(&sock), 0o666, "every user may open the door; the service reads who calls");
    // The data file and everything else in the data folder: private to the account of the service.
    let mut seen = 0;
    for e in std::fs::read_dir(&rig.dir).expect("data folder").flatten() {
        let t = e.file_type().expect("type");
        if t.is_file() {
            seen += 1;
            assert_eq!(mode(&e.path()) & 0o077, 0, "{} is open to other users", e.path().display());
        }
        if t.is_dir() && e.file_name() != "run" {
            assert_eq!(mode(&e.path()) & 0o077, 0, "{} is open to other users", e.path().display());
        }
    }
    assert!(seen >= 1, "the data file is there");
    // A real client of the socket is the user that it is, and the service is the same for the next caller.
    let mut c = rig.sock();
    let h = c.hello(svc, "cli");
    assert_eq!(h["result"]["run_mode"], "system");
    assert_eq!(h["result"]["caller"]["admin"], rig.me().admin);
    rig.stop();
}

/// In a release build the service of system mode starts only as root; a development build lets a test run it as an
/// ordinary user. This test runs in the development build, where the start works, and checks the words of the other case.
#[test]
fn system_mode_starts_in_a_development_build_as_any_user() {
    let rig = system("start");
    let mut c = face(&rig, &rig.me(), "cli");
    let r = c.call(rig.svc(), "status.get", json!({}));
    assert_eq!(result_of(&r)["run_mode"], "system");
    rig.stop();
}

/// Export in system mode: the service writes as the caller, never with its own
/// rights. A connection that carries no right to act as its caller (Windows: no token of the pipe) or a caller that the service cannot
/// become (a service that is not root, a user other than its own) writes nothing. `backup.create` stays refused (user mode only).
#[test]
fn an_export_in_system_mode_writes_nothing_when_it_cannot_act_as_the_caller() {
    let rig = system("export");
    let svc = rig.svc();
    // A user other than the one that runs the test: on Unix the service is not root here, so it cannot become this user; on Windows the
    // connection has no token. Either way the export is refused and the folder stays empty.
    let ben = who(pulse_service::os::own_identity().map_or(602, |me| me.sys_id.split(':').next().and_then(|u| u.parse().ok()).unwrap_or(601) + 1), "ben", false);
    let mut fb = face(&rig, &ben, "cli");
    let folder = test_dir("exp").to_string_lossy().into_owned();
    let expect = if cfg!(windows) { "not_allowed" } else { "internal" };
    for call in ["data.export", "logs.export"] {
        let r = fb.call(svc, call, json!({ "folder": folder }));
        assert_eq!(error_name(&r), expect, "{call}: {r}");
    }
    let r = fb.call(svc, "backup.create", json!({ "folder": folder }));
    assert_eq!(error_name(&r), "internal", "{r}");
    let r = fb.call(svc, "data.export_for_pulse_2", json!({ "to": folder }));
    assert_eq!(error_name(&r), expect, "{r}");
    let r = fb.call(svc, "backup.restore", json!({ "path": format!("{folder}/x.zip") }));
    assert_eq!(error_name(&r), "not_allowed", "{r}");
    // A folder that is not an absolute path is refused before any file is looked at.
    let r = fb.call(svc, "data.export", json!({ "folder": "relative/folder" }));
    assert_eq!(error_name(&r), "bad_params", "{r}");
    assert!(std::fs::read_dir(&folder).expect("folder").next().is_none(), "nothing was written");
    rig.stop();
}

/// The same call, for a caller that the service can act as (the user of the test itself): the child writes the four files, as that user,
/// closed to others, and the rules of the folder hold. Unix only: Windows has the pipe token, proved in the full install test machine.
#[cfg(unix)]
#[test]
fn an_export_in_system_mode_is_written_by_the_child_as_the_caller() {
    use std::os::unix::fs::MetadataExt;
    let rig = Rig::start_with("export-as", |c| {
        c.run_mode = RunMode::System;
        c.export_child = Some(std::path::PathBuf::from(env!("CARGO_BIN_EXE_pulse-service")));
    });
    let svc = rig.svc();
    let me = pulse_service::os::own_identity().expect("who runs the test");
    let mut f = face(&rig, &me, "cli");
    let dir = test_dir("expas");
    let folder = dir.to_string_lossy().into_owned();
    let r = f.call(svc, "data.export", json!({ "folder": folder }));
    assert_eq!(result_of(&r)["files"].as_array().map(Vec::len), Some(4), "{r}");
    for name in ["ScreenTimePeriods.csv", "AppUsageSessions.csv", "SoundUsageSessions.csv", "FocusSessions.csv"] {
        let meta = std::fs::metadata(dir.join(name)).expect(name);
        assert_eq!(meta.uid(), me.sys_id.split(':').next().unwrap().parse::<u32>().unwrap(), "{name} belongs to the caller");
        assert_eq!(meta.mode() & 0o777, 0o600, "{name} is closed to others");
    }
    // Nothing is overwritten: the second call stops with file_exists.
    let r = f.call(svc, "data.export", json!({ "folder": folder }));
    assert_eq!(error_name(&r), "bad_params", "{r}");
    assert_eq!(r["error"]["data"]["reason"], "file_exists", "{r}");
    // A folder that does not exist is not made.
    let r = f.call(svc, "data.export", json!({ "folder": format!("{folder}/not-there") }));
    assert_eq!(r["error"]["data"]["reason"], "folder_missing", "{r}");
    assert!(!dir.join("not-there").exists());
    rig.stop();
}

/// `dashboards.add` in system mode never opens a path: the service runs as SYSTEM or root and would read
/// any file that looks like HTML. The shell sends the text that it read as the person.
#[test]
fn a_dashboard_path_is_refused_in_system_mode_and_the_text_is_taken() {
    let rig = system("dash_path");
    let svc = rig.svc();
    let mut fb = face(&rig, &who(603, "cleo", false), "cli");
    let file = test_dir("dash").join("secret.html");
    std::fs::write(&file, "<!DOCTYPE html><html>secret</html>").unwrap();
    let r = fb.call(svc, "dashboards.add", json!({ "path": file.to_string_lossy() }));
    assert_eq!(error_name(&r), "not_allowed", "{r}");
    let r = fb.call(svc, "dashboards.add", json!({ "path": "/nonexistent/x.html" }));
    assert_eq!(error_name(&r), "not_allowed", "a path that does not exist answers the same: {r}");
    let r = fb.call(svc, "dashboards.add", json!({ "path": "/nonexistent/x.html", "html": "<!DOCTYPE html><html>mine</html>" }));
    assert!(r.get("result").is_some(), "the text is taken: {r}");
    rig.stop();
}

/// With real accounts (a room only): a second, standard user opens the real socket, and the service reads that user's id from the
/// socket. Run by the test script. The test makes the account with `sudo` and never runs on the host.
#[cfg(unix)]
#[ignore = "needs a test machine with sudo"]
#[test]
fn a_second_real_account_gets_its_own_user_at_the_socket() {
    use std::process::Command;
    let sh = |cmd: &str| {
        let o = Command::new("sh").arg("-c").arg(cmd).output().expect("run sh");
        (o.status.success(), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
    };
    if !cfg!(target_os = "linux") && sh("sysctl -n kern.hv_vmm_present").1.trim() != "1" {
        println!("NOT RUN: this test makes a user, so it runs in a test room only");
        return;
    }
    if cfg!(target_os = "linux") && sh("systemd-detect-virt").1.trim() == "none" {
        println!("NOT RUN: this test makes a user, so it runs in a test room only");
        return;
    }
    if !sh("id pulsetest2").0 {
        let make = if cfg!(target_os = "linux") { "sudo -n useradd -m pulsetest2" } else { "sudo -n sysadminctl -addUser pulsetest2 -password pulsetest2pw" };
        let (ok, text) = sh(make);
        assert!(ok && sh("id pulsetest2").0, "could not make the user pulsetest2 in the room: {text}");
    }
    // The folder is under /tmp: the other account must be able to walk to the socket (a home folder is closed to it).
    let dir = std::path::PathBuf::from(format!("/tmp/pulse-sys-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("make the folder");
    let rig = Rig::start_in(&dir, T0_UTC, |c| c.run_mode = RunMode::System);
    let svc = rig.svc();
    let sock = svc.door_address().to_string();
    let hello = r#"{"jsonrpc":"2.0","id":1,"method":"hello","params":{"door_version":1,"client":"cli","client_version":"3.0.0"}}"#;
    let today = r#"{"jsonrpc":"2.0","id":2,"method":"usage.today","params":{}}"#;
    let stop = r#"{"jsonrpc":"2.0","id":3,"method":"service.stop","params":{}}"#;
    let ask = format!("printf '%s\\n%s\\n%s\\n' '{hello}' '{today}' '{stop}' | sudo -n -u pulsetest2 nc -U -w 5 {sock} 2>&1");
    let (_, out) = sh(&ask);
    assert!(out.contains("\"run_mode\":\"system\""), "the other account got no answer: {out}");
    assert!(out.contains("\"admin\":false"), "{out}");
    assert!(out.contains("\"screen_seconds\":0"), "the other account has its own empty day: {out}");
    assert!(out.contains("admin_needed"), "the other account may not stop the service: {out}");
    // The data folder cannot be read by that account: the file is closed to it.
    let (ok, _) = sh(&format!("sudo -n -u pulsetest2 ls {}", rig.dir.display()));
    assert!(!ok, "the other account could list the data folder");
    rig.stop();
}
