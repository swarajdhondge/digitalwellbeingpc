#![cfg(feature = "linking")]
//!: remote control, and family mode across PCs. Two or three services (test machines) in one test process pass
//! locked envelopes by hand, as the ways of an earlier step do (the test pairing of `pulse_service::brain::remote::LinkReq`: two PCs
//! swap their public cards; the pairing with a code is not built). Every remote call must leave an alert on the controlled PC;
//! a removed PC, a read and a call that is not a remote control are refused and change nothing anywhere.

mod common;

use common::*;
use pulse_service::brain::remote::{Control, LinkAnswer, LinkReq, Member, MemberKind, Outcome, Waiting};
use pulse_service::testpair;
use pulse_service::errors::DoorError;
use serde_json::{json, Value};
use std::hash::{Hash, Hasher};

/// A control id (32 hex digits) made from a short name.
fn cid(name: &str) -> String {
    let mut a = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut a);
    let mut b = std::collections::hash_map::DefaultHasher::new();
    (name, 7u8).hash(&mut b);
    format!("{:016x}{:016x}", a.finish(), b.finish())
}

fn control(id: &str, call: &str, params: Value, made_ms: i64) -> Control {
    Control { control_id: cid(id), call: call.to_string(), params, made_ms, valid_until_ms: None, stops: None, pin_session: false }
}

/// Switch linking on for a rig and give its public card (the test pairing, `pulse_service::testpair`).
fn card_of(rig: &Rig, label: &str) -> Value {
    testpair::card_of(rig.svc(), label).expect("card")
}

fn id_of(card: &Value) -> String {
    testpair::member_id(card).expect("member id")
}

fn add(rig: &Rig, card: &Value, kind: MemberKind) -> Result<(), DoorError> {
    testpair::add_card(rig.svc(), card, kind)
}

fn alerts(rig: &Rig, kind: &str) -> Vec<Value> {
    let mut t = rig.local();
    t.hello(rig.svc(), "tray");
    let r = t.call(rig.svc(), "alerts.recent", json!({ "limit": 100 }));
    let list = result_of(&r)["alerts"].as_array().expect("alerts").iter().filter(|a| a["kind"] == kind).cloned().collect();
    t.close();
    list
}

fn rules(rig: &Rig) -> Value {
    let mut t = rig.local();
    t.hello(rig.svc(), "tray");
    let r = t.call(rig.svc(), "rules.get", json!({}));
    let v = result_of(&r).clone();
    t.close();
    v
}

/// Hand an envelope to a service: the outcome of the control in it, and the envelopes that go back to the sender.
fn recv_full(to: &Rig, env: Vec<u8>) -> Result<(Outcome, Vec<Vec<u8>>), DoorError> {
    match to.svc().link(LinkReq::Receive { env })? {
        LinkAnswer::Handled { outcome: Some(o), replies } => Ok((o, replies)),
        other => panic!("unexpected {other:?}"),
    }
}

fn recv(to: &Rig, env: Vec<u8>) -> Result<Outcome, DoorError> {
    recv_full(to, env).map(|(o, _)| o)
}

/// A control that a modified program of `from` sends to `to_id`: sealed with its keys, no check of the sending side.
fn forge(from: &Rig, to_id: &str, c: Control) -> Vec<u8> {
    match from.svc().link(LinkReq::Forge { to: to_id.to_string(), control: c }).expect("forge") {
        LinkAnswer::Env(e) => e,
        other => panic!("unexpected {other:?}"),
    }
}

fn counters(rig: &Rig) -> (u64, u64, usize) {
    match rig.svc().link(LinkReq::Counters).expect("counters") {
        LinkAnswer::Counters { refused, applied, waiting } => (refused, applied, waiting),
        other => panic!("unexpected {other:?}"),
    }
}

/// Two PCs of one person: A is "PC 1", B is "PC 2". On B, A is `kind_on_b`. Returns the ids of A and B.
fn pair(name: &str, kind_on_b: MemberKind) -> (Rig, Rig, String, String) {
    let a = Rig::start(&format!("{name}-a"));
    let b = Rig::start(&format!("{name}-b"));
    let (ca, cb) = (card_of(&a, "PC 1"), card_of(&b, "PC 2"));
    add(&a, &cb, MemberKind::SelfLink).expect("add b on a");
    add(&b, &ca, kind_on_b).expect("add a on b");
    let (ia, ib) = (id_of(&ca), id_of(&cb));
    (a, b, ia, ib)
}

/// The few controls: each runs on the controlled PC, changes its rules, and raises an alert that names the sending PC.
#[test]
fn every_remote_control_runs_and_leaves_an_alert() {
    let (a, b, _ia, ib) = pair("remote-all", MemberKind::SelfLink);
    let calls = [
        ("goal.set", json!({ "minutes": 240, "notify": true, "remind_every_minutes": 0 })),
        ("limit.put", json!({ "app": "discord", "daily_minutes": 60, "enforcement": "block" })),
        ("break.set", json!({ "enabled": true, "interval_minutes": 20 })),
        ("winddown.set", json!({ "enabled": true, "start_minute": 1260, "end_minute": 420 })),
        ("hearing.set", json!({ "threshold_db": 80.0 })),
        ("focus.start", json!({ "minutes": 25, "enforcement": "warn" })),
        ("focus.stop", json!({})),
        ("limit.delete", json!({ "app": "discord" })),
    ];
    for (i, (call, params)) in calls.iter().enumerate() {
        let c = control(&format!("c{i}"), call, params.clone(), 1_000 + i as i64);
        a.svc().link(LinkReq::Queue { to: ib.clone(), control: c }).expect("queued");
    }
    let LinkAnswer::Taken(list) = a.svc().link(LinkReq::Take { to: ib.clone() }).expect("take") else { panic!("taken") };
    assert_eq!(list.len(), calls.len());
    assert_eq!(counters(&a).2, calls.len());
    let before = alerts(&b, "linked_change").len();
    for (i, w) in list.into_iter().enumerate() {
        let Waiting { control_id, env } = w;
        let (outcome, replies) = recv_full(&b, env).unwrap_or_else(|e| panic!("{}: {:?}", calls[i].0, e));
        assert_eq!(outcome, Outcome::Applied, "{}", calls[i].0);
        let now = alerts(&b, "linked_change");
        assert_eq!(now.len(), before + i + 1, "an alert for {}", calls[i].0);
        assert_eq!(now[0]["args"]["pc"], "PC 1", "the alert names the sending PC");
        // B acks; the ack envelope, handed to A, empties its outbox of that control.
        assert_eq!(replies.len(), 1, "one ack for {control_id}");
        match a.svc().link(LinkReq::Receive { env: replies.into_iter().next().expect("ack") }).expect("ack received") {
            LinkAnswer::Handled { outcome: None, .. } => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!(counters(&a).2, 0, "the outbox is empty after the acks");
    // The goal that was set remotely is on B and not on A.
    assert_eq!(rules(&b)["goal"]["minutes"], 240);
    assert_ne!(rules(&a)["goal"]["minutes"], 240);
    a.stop();
    b.stop();
}

/// Reads, and every call that is not one of the few controls, are refused. Nothing changes and no alert is raised.
#[test]
fn a_read_and_a_call_outside_the_list_are_refused() {
    let (a, b, _ia, ib) = pair("remote-refuse", MemberKind::SelfLink);
    let rules_before = rules(&b);
    for call in ["usage.today", "rules.get", "settings.set", "category.set", "data.delete_all", "confirm.answer", "backup.restore", "link.remove", "nope"] {
        let env = forge(&a, &ib, control(&format!("x-{call}"), call, json!({}), 5));
        let e = recv(&b, env).expect_err(call);
        assert_eq!(e.code.wire_name(), "not_allowed", "{call}");
    }
    assert_eq!(rules(&b), rules_before);
    assert!(alerts(&b, "linked_change").is_empty());
    assert_eq!(counters(&b).0, 9);
    // The sender refuses to queue them too.
    assert!(a.svc().link(LinkReq::Queue { to: ib.clone(), control: control("q", "usage.today", json!({}), 5) }).is_err());
    a.stop();
    b.stop();
}

/// The intent check: a removed room sends a change and a read: both are refused, and the other test machines' data does not move.
#[test]
fn a_removed_pc_is_shut_out_and_the_other_rooms_do_not_move() {
    let a = Rig::start("remote-removed-a");
    let b = Rig::start("remote-removed-b");
    let c = Rig::start("remote-removed-c");
    let (ca, cb, cc) = (card_of(&a, "PC 1"), card_of(&b, "PC 2"), card_of(&c, "PC 3"));
    let (ia, ib, ic) = (id_of(&ca), id_of(&cb), id_of(&cc));
    add(&a, &cb, MemberKind::SelfLink).expect("a knows b");
    add(&a, &cc, MemberKind::SelfLink).expect("a knows c");
    add(&b, &ca, MemberKind::SelfLink).expect("b knows a");
    add(&c, &ca, MemberKind::SelfLink).expect("c knows a");
    let (b_before, c_before) = (rules(&b), rules(&c));
    // B removes A. A change and a read from A are both refused, on B.
    b.svc().link(LinkReq::RemoveMember(ia.clone())).expect("remove");
    let change = recv(&b, forge(&a, &ib, control("r1", "goal.set", json!({ "minutes": 99, "notify": true, "remind_every_minutes": 0 }), 9))).expect_err("change");
    let read = recv(&b, forge(&a, &ib, control("r2", "usage.today", json!({}), 9))).expect_err("read");
    assert_eq!(change.code.wire_name(), "not_allowed");
    assert_eq!(read.code.wire_name(), "not_allowed");
    assert_eq!(rules(&b), b_before);
    assert_eq!(rules(&c), c_before, "the other room did not move");
    assert!(alerts(&b, "linked_change").is_empty());
    // Nothing is queued for it any more, and it cannot come back with the same id.
    assert!(b.svc().link(LinkReq::Queue { to: ia.clone(), control: control("q", "goal.set", json!({}), 1) }).is_err());
    assert!(add(&b, &ca, MemberKind::SelfLink).is_err());
    let _ = ic;
    a.stop();
    b.stop();
    c.stop();
}

/// Hand an event (a link message that is no control) to a service: the envelopes that go back to the sender.
fn recv_event(to: &Rig, env: Vec<u8>) -> Vec<Vec<u8>> {
    match to.svc().link(LinkReq::Receive { env }).expect("receive an event") {
        LinkAnswer::Handled { outcome: None, replies } => replies,
        other => panic!("unexpected {other:?}"),
    }
}

/// Review 2026-12-20, linking item 2: a PC that a person removes on A is removed on B too, B hears it through the events that
/// A keeps until B acks them, and the removed PC is shut out on both.
#[test]
fn a_pc_removed_on_one_pc_is_removed_on_the_others_too() {
    let a = Rig::start("remote-rm3-a");
    let b = Rig::start("remote-rm3-b");
    let c = Rig::start("remote-rm3-c");
    let (ca, cb, cc) = (card_of(&a, "PC 1"), card_of(&b, "PC 2"), card_of(&c, "PC 3"));
    let (_ia, ib, ic) = (id_of(&ca), id_of(&cb), id_of(&cc));
    add(&a, &cb, MemberKind::SelfLink).expect("a knows b");
    add(&a, &cc, MemberKind::SelfLink).expect("a knows c");
    add(&b, &ca, MemberKind::SelfLink).expect("b knows a");
    add(&b, &cc, MemberKind::SelfLink).expect("b knows c");
    add(&c, &ca, MemberKind::SelfLink).expect("c knows a");
    add(&c, &cb, MemberKind::SelfLink).expect("c knows b");
    // The person removes C on A. A keeps a removed event and a roster for B.
    a.svc().link(LinkReq::RemoveMember(ic.clone())).expect("remove");
    let waiting = match a.svc().link(LinkReq::Take { to: ib.clone() }).expect("take") {
        LinkAnswer::Taken(w) => w,
        other => panic!("unexpected {other:?}"),
    };
    assert_eq!(waiting.len(), 2, "a removed event and a roster wait for B");
    assert_eq!(counters(&a).2, 2);
    // B gets them, removes C and acks. The acks reach A, and nothing waits any more.
    let mut acks = Vec::new();
    for w in waiting {
        acks.extend(recv_event(&b, w.env));
    }
    assert_eq!(acks.len(), 2);
    for e in acks {
        recv_event(&a, e);
    }
    assert_eq!(counters(&a).2, 0, "B acked: nothing waits");
    // B shut C out: a change from C is refused on B.
    let before = rules(&b);
    let change = recv(&b, forge(&c, &ib, control("rm3", "goal.set", json!({ "minutes": 99, "notify": true, "remind_every_minutes": 0 }), 9))).expect_err("change");
    assert_eq!(change.code.wire_name(), "not_allowed");
    assert_eq!(rules(&b), before);
    // The list of B shows C as removed.
    let mut t = b.local();
    t.hello(b.svc(), "screen");
    let l = t.call(b.svc(), "link.list", json!({}));
    let members = result_of(&l)["members"].as_array().expect("members").clone();
    t.close();
    let state_of_c = members.iter().find(|m| m["member"].as_str() == Some(ic.as_str())).map(|m| m["state"].clone());
    assert_eq!(state_of_c, Some(json!("removed")), "{l}");
    a.stop();
    b.stop();
    c.stop();
}

/// Removing a PC deletes its waiting outbox rows and, with it, the members that it introduced and nobody confirmed.
#[test]
fn removing_a_pc_clears_its_outbox_and_its_unconfirmed_introductions() {
    let a = Rig::start("remote-intro");
    let (b, c) = (Rig::start("remote-intro-b"), Rig::start("remote-intro-c"));
    card_of(&a, "PC 1");
    let (cb, cc) = (card_of(&b, "PC 2"), card_of(&c, "PC 3"));
    let (ib, ic) = (id_of(&cb), id_of(&cc));
    add(&a, &cb, MemberKind::SelfLink).expect("b");
    a.svc().link(LinkReq::AddMember(Member { card: cc, kind: MemberKind::SelfLink, introduced_by: Some(ib.clone()) })).expect("c");
    a.svc().link(LinkReq::Queue { to: ib.clone(), control: control("w", "goal.set", json!({ "minutes": 60, "notify": true, "remind_every_minutes": 0 }), 1) }).expect("queue");
    assert_eq!(counters(&a).2, 1);
    a.svc().link(LinkReq::RemoveMember(ib.clone())).expect("remove");
    assert_eq!(counters(&a).2, 0);
    assert!(a.svc().link(LinkReq::Take { to: ic.clone() }).is_err(), "the introduced member is removed too");
    a.stop();
    b.stop();
    c.stop();
}

/// Family mode: the parent's PC needs the PIN session for a locked rule; the child's PC refuses it without the flag and
/// shows who changed what.
#[test]
fn family_mode_needs_the_pin_session_for_a_locked_rule() {
    // On the parent's PC, the child is a member of kind `child`; on the child's PC, the parent is `parent`.
    let parent = Rig::start("remote-family-p");
    let child = Rig::start("remote-family-c");
    let (cp, ck) = (card_of(&parent, "PC 1"), card_of(&child, "Kid PC"));
    let kid = id_of(&ck);
    add(&parent, &ck, MemberKind::Child).expect("kid");
    add(&child, &cp, MemberKind::Parent).expect("mum");
    let limit = json!({ "app": "discord", "daily_minutes": 60, "enforcement": "block" });
    // No PIN session on the parent's side: refused before it is queued.
    let e = parent.svc().link(LinkReq::Queue { to: kid.clone(), control: control("f1", "limit.put", limit.clone(), 5) }).expect_err("no pin");
    assert_eq!(e.code.wire_name(), "pin_required");
    // A modified parent PC that seals it anyway is refused on the child's PC.
    let e = recv(&child, forge(&parent, &kid, control("f1", "limit.put", limit.clone(), 5))).expect_err("child refuses");
    assert_eq!(e.code.wire_name(), "pin_required");
    assert!(rules(&child)["limits"].as_array().is_none_or(|l| l.is_empty()));
    // With the PIN session: queued, taken, applied, and the alert says who changed what.
    let mut ok = control("f2", "limit.put", limit, 6);
    ok.pin_session = true;
    parent.svc().link(LinkReq::Queue { to: kid.clone(), control: ok }).expect("pin queue");
    let LinkAnswer::Taken(list) = parent.svc().link(LinkReq::Take { to: kid.clone() }).expect("take") else { panic!("taken") };
    assert_eq!(list.len(), 1);
    assert_eq!(recv(&child, list[0].env.clone()).expect("applied"), Outcome::Applied);
    let shown = alerts(&child, "linked_change");
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0]["body_key"], "Link_ParentChangeBody");
    assert_eq!(shown[0]["args"]["pc"], "PC 1");
    assert!(shown[0]["args"]["what"].as_str().expect("what").contains("discord"));
    // A focus session is not locked: no PIN session needed.
    let focus = forge(&parent, &kid, control("f3", "focus.start", json!({ "minutes": 25, "enforcement": "warn" }), 7));
    assert_eq!(recv(&child, focus).expect("focus"), Outcome::Applied);
    parent.stop();
    child.stop();
}

/// A control that arrives twice changes nothing the second time; the later of two rule controls wins whatever the order.
#[test]
fn doubles_and_wrong_order_end_the_same() {
    let (a, b, _ia, ib) = pair("remote-order", MemberKind::SelfLink);
    let goal = |m: i64| json!({ "minutes": m, "notify": true, "remind_every_minutes": 0 });
    assert_eq!(recv(&b, forge(&a, &ib, control("o2", "goal.set", goal(180), 200))).expect("later"), Outcome::Applied);
    assert_eq!(recv(&b, forge(&a, &ib, control("o2", "goal.set", goal(180), 200))).expect("again"), Outcome::Duplicate);
    assert_eq!(recv(&b, forge(&a, &ib, control("o1", "goal.set", goal(90), 100))).expect("earlier"), Outcome::Superseded);
    assert_eq!(rules(&b)["goal"]["minutes"], 180);
    assert_eq!(alerts(&b, "linked_change").len(), 1);
    a.stop();
    b.stop();
}

/// A start that waited too long does not run; a stop that comes before its start is kept and the start is dropped.
#[test]
fn a_late_start_is_not_run_and_an_early_stop_wins() {
    let (a, b, _ia, ib) = pair("remote-late", MemberKind::SelfLink);
    let mut late = control("l1", "focus.start", json!({ "minutes": 25, "enforcement": "warn" }), 1);
    late.valid_until_ms = Some(T0_UTC - 1);
    assert_eq!(recv(&b, forge(&a, &ib, late)).expect("late"), Outcome::TooLate);
    assert_eq!(alerts(&b, "linked_late").len(), 1);
    assert!(alerts(&b, "linked_change").is_empty());
    let mut stop = control("s1", "focus.stop", json!({}), 3);
    stop.stops = Some(cid("st1"));
    assert_eq!(recv(&b, forge(&a, &ib, stop)).expect("stop first"), Outcome::Dropped);
    let mut start = control("st1", "focus.start", json!({ "minutes": 25, "enforcement": "warn" }), 2);
    start.valid_until_ms = Some(T0_UTC + 1_500_000);
    assert_eq!(recv(&b, forge(&a, &ib, start)).expect("start after"), Outcome::Dropped);
    assert!(alerts(&b, "linked_change").is_empty());
    a.stop();
    b.stop();
}

/// A change for a PC that is off waits in the outbox of the sender, also over a restart of the sender.
#[test]
fn a_change_for_an_off_pc_waits_over_a_restart() {
    let a = Rig::start("remote-wait-a");
    let b = Rig::start("remote-wait-b");
    card_of(&a, "PC 1");
    let cb = card_of(&b, "PC 2");
    let ib = id_of(&cb);
    add(&a, &cb, MemberKind::SelfLink).expect("b");
    a.svc().link(LinkReq::Queue { to: ib.clone(), control: control("w1", "goal.set", json!({ "minutes": 60, "notify": true, "remind_every_minutes": 0 }), 1) }).expect("queue");
    let dir = a.dir.clone();
    let utc = a.utc();
    a.stop();
    let a2 = Rig::start_in(&dir, utc, |_| {});
    let LinkAnswer::Taken(list) = a2.svc().link(LinkReq::Take { to: ib }).expect("take") else { panic!("taken") };
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].control_id, cid("w1"));
    a2.stop();
    b.stop();
}

/// The optional field `person` of a read call: with no family link there is no person to name, so it is refused; the same
/// call without it answers as before.
#[test]
fn the_person_field_is_refused_with_no_family_link() {
    let rig = Rig::start("remote-person");
    let mut t = rig.local();
    t.hello(rig.svc(), "tray");
    let r = t.call(rig.svc(), "usage.today", json!({ "person": "0123456789abcdef0123456789abcdef" }));
    assert_eq!(error_name(&r), "not_allowed");
    let r = t.call(rig.svc(), "goal.set", json!({ "minutes": 60, "notify": true, "remind_every_minutes": 0, "person": "x" }));
    assert_eq!(error_name(&r), "not_allowed");
    assert!(t.call(rig.svc(), "usage.today", json!({})).get("result").is_some());
    t.close();
    rig.stop();
}
