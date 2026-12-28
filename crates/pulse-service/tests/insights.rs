//! through the door: `insights.list`, `insights.act` and `insights.dismiss` on the two weeks of
//! `common::insights_rows`. The intent check of the card in a test: the service says the same sentences as the probe of card
//! an earlier step (the project notes) on the same rows, week by week, in the fixed order, three at a time.

mod common;

use common::insights_rows::*;
use common::seed::Seed;
use common::*;
use serde_json::{json, Value};

#[allow(dead_code)]
#[path = "insights_reference/insights.rs"]
mod probe;

const DAY: i64 = 86_400_000;

/// A service on the two weeks, a client of its socket (a `tray`, language English), and what the probe says of the same file.
fn start(name: &str) -> (Rig, Sock, probe::Report) {
    let dir = test_dir(name);
    let mut seed = Seed::open(&dir, START);
    make_two_weeks(&mut seed);
    let report = probe::analyse(&seed.store, seed.user).expect("the probe reads the rows");
    seed.close();
    let rig = Rig::start_in(&dir, START, |_| {});
    let mut door = rig.sock();
    door.hello(rig.svc(), "tray");
    let r = door.call(rig.svc(), "settings.set", json!({ "language": "en" }));
    assert!(r.get("result").is_some(), "{r}");
    (rig, door, report)
}

/// The (id, sentence) of each insight of a list answer.
fn shown(r: &Value) -> Vec<(String, String)> {
    result_of(r)["insights"]
        .as_array()
        .expect("insights")
        .iter()
        .map(|i| (i["id"].as_str().expect("id").to_string(), i["text"].as_str().expect("text").to_string()))
        .collect()
}

/// What the probe found in a week, in the order of the spec.
fn probe_week(w: &probe::WeekResult) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = w.findings.iter().map(|f| (f.id.to_string(), f.sentence.clone())).collect();
    v.sort_by_key(|(id, _)| pulse_core::insights::rank(id));
    v
}

#[test]
fn insights_the_service_says_what_the_probe_says_week_by_week() {
    let (rig, mut door, report) = start("insights-probe");
    let svc = rig.svc();
    assert_eq!(report.weeks.len(), 2, "the two weeks of the rows");
    for week in &report.weeks {
        let date = pulse_core::time::format_day(week.monday);
        let r = door.call(svc, "insights.list", json!({ "date": date }));
        assert_eq!(result_of(&r)["week_start"], json!(date));
        let mut want = probe_week(week);
        want.truncate(3);
        assert_eq!(shown(&r), want, "the first three of the week of {date}");
    }
    // Week B fires all ten rules. Dismissing the three that show makes the next three come, until the ten have come, in the
    // fixed order and with the sentences of the probe.
    let week_b = report.weeks.iter().find(|w| w.monday == WEEK_B).expect("week B");
    let date = pulse_core::time::format_day(WEEK_B);
    let mut all: Vec<(String, String)> = Vec::new();
    for _ in 0..5 {
        let r = door.call(svc, "insights.list", json!({ "date": date }));
        let now = shown(&r);
        if now.is_empty() {
            break;
        }
        assert!(now.len() <= 3, "{now:?}");
        for (id, _) in &now {
            let d = door.call(svc, "insights.dismiss", json!({ "id": id }));
            assert!(d.get("result").is_some(), "{d}");
        }
        all.extend(now);
    }
    assert_eq!(all.len(), 10, "{all:?}");
    assert_eq!(all, probe_week(week_b));
    let ids: Vec<&str> = all.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(
        ids,
        ["limit_passed", "goal_streak", "late_night", "late_app", "no_break", "app_grew", "top_app_share", "no_focus", "busy_hour", "loud_days"]
    );
    rig.stop();
}

#[test]
fn insights_with_no_date_the_week_is_the_week_before_on_a_monday() {
    let (rig, mut door, _) = start("insights-monday");
    let svc = rig.svc();
    // START is Monday 2026-12-14: this week has no day yet, so the list is about the week of 2026-12-07.
    let r = door.call(svc, "insights.list", json!({}));
    let res = result_of(&r);
    assert_eq!((res["week_start"].as_str(), res["week_end"].as_str()), (Some("2026-12-07"), Some("2026-12-13")));
    assert_eq!(res["insights"].as_array().expect("insights").len(), 3);
    // A week with fewer than 3 days gives nothing.
    let r = door.call(svc, "insights.list", json!({ "date": "2026-10-05" }));
    assert!(shown(&r).is_empty(), "{r}");
    rig.stop();
}

#[test]
fn insights_a_dismissed_one_comes_back_on_the_seventh_day() {
    let (rig, mut door, _) = start("insights-dismiss");
    let svc = rig.svc();
    let first = |door: &mut Sock| shown(&door.call(svc, "insights.list", json!({ "date": "2026-12-07" }))).into_iter().map(|(id, _)| id).collect::<Vec<_>>();
    assert_eq!(first(&mut door), ["limit_passed", "goal_streak", "late_night"]);
    let d = door.call(svc, "insights.dismiss", json!({ "id": "limit_passed" }));
    assert_eq!(result_of(&d)["back_on"], json!("2026-12-21"));
    assert_eq!(first(&mut door), ["goal_streak", "late_night", "late_app"], "the next one takes its place");
    // The setting is kept: a restart of the service keeps the dismissal.
    let dir = rig.dir.clone();
    rig.stop();
    let rig = Rig::start_in(&dir, START, |_| {});
    let svc = rig.svc();
    let mut door = rig.sock();
    door.hello(svc, "tray");
    let first = |door: &mut Sock| shown(&door.call(svc, "insights.list", json!({ "date": "2026-12-07" }))).into_iter().map(|(id, _)| id).collect::<Vec<_>>();
    assert_eq!(first(&mut door), ["goal_streak", "late_night", "late_app"]);
    // Day 6 after the dismissal: still hidden. Day 7: back.
    rig.set_utc(START + 6 * DAY);
    assert_eq!(first(&mut door)[0], "goal_streak");
    rig.set_utc(START + 7 * DAY);
    assert_eq!(first(&mut door)[0], "limit_passed");
    rig.stop();
}

#[test]
fn insights_an_unknown_insight_and_an_insight_with_no_action_are_bad_params() {
    let (rig, mut door, _) = start("insights-errors");
    let svc = rig.svc();
    for (method, id) in [("insights.act", "made_up"), ("insights.dismiss", "made_up"), ("insights.act", "loud_days")] {
        let r = door.call(svc, method, json!({ "id": id }));
        assert_eq!(error_name(&r), "bad_params", "{method} {id}: {r}");
    }
    // `loud_days` holds this week but has no action.
    let r = door.call(svc, "insights.act", json!({ "id": "loud_days" }));
    assert_eq!(r["error"]["data"]["reason"], json!("no_action"), "{r}");
    rig.stop();
}

#[test]
fn insights_act_runs_the_change_call_that_each_control_names() {
    let (rig, mut door, _) = start("insights-act");
    let svc = rig.svc();
    let rules = |door: &mut Sock| result_of(&door.call(svc, "rules.get", json!({}))).clone();
    let act = |door: &mut Sock, id: &str| -> Value {
        let r = door.call(svc, "insights.act", json!({ "id": id }));
        assert!(r.get("result").is_some(), "{id}: {r}");
        assert_eq!(result_of(&r)["id"], json!(id));
        result_of(&r).clone()
    };
    let limit_of = |rules: &Value, app: &str| rules["limits"].as_array().expect("limits").iter().find(|l| l["app"] == json!(app)).cloned();

    // block: the limit of Beta that was passed becomes a block, with the same 180 minutes.
    assert_eq!(limit_of(&rules(&mut door), "beta").expect("the limit")["enforcement"], json!("warn"));
    let r = act(&mut door, "limit_passed");
    assert_eq!(r["call"], json!("limit.put"));
    let l = limit_of(&rules(&mut door), "beta").expect("the limit");
    assert_eq!((l["enforcement"].clone(), l["daily_minutes"].clone()), (json!("block"), json!(180)));

    // bedtime: the wind-down turns on, and the window stays.
    assert_eq!(rules(&mut door)["winddown"]["enabled"], json!(false));
    assert_eq!(act(&mut door, "late_night")["call"], json!("winddown.set"));
    let w = rules(&mut door)["winddown"].clone();
    assert_eq!((w["enabled"].clone(), w["start_minute"].clone(), w["end_minute"].clone()), (json!(true), json!(1260), json!(420)));

    // block in the window: Gamma gets a limit that blocks between 21:00 and 07:00 (no cap).
    assert_eq!(act(&mut door, "late_app")["call"], json!("limit.put"));
    let g = limit_of(&rules(&mut door), "gamma").expect("the limit of Gamma");
    assert_eq!(
        (g["enforcement"].clone(), g["daily_minutes"].clone(), g["schedule"].clone()),
        (json!("block"), json!(0), json!({ "start_minute": 1260, "end_minute": 420 }))
    );

    // break: the reminder turns on.
    assert_eq!(rules(&mut door)["break"]["enabled"], json!(false));
    assert_eq!(act(&mut door, "no_break")["call"], json!("break.set"));
    assert_eq!(rules(&mut door)["break"]["enabled"], json!(true));

    // focus session: a session starts.
    assert_eq!(result_of(&door.call(svc, "focus.current", json!({})))["session"], Value::Null);
    assert_eq!(act(&mut door, "no_focus")["call"], json!("focus.start"));
    assert!(result_of(&door.call(svc, "focus.current", json!({})))["session"].is_object());

    // time limit: Beta grew; the limit is last week's average a day (70 minutes a day last week is 70, 4 hours a day is 240).
    // Beta is a block now (above): the new minutes keep the block, they do not turn it into a warning.
    assert_eq!(act(&mut door, "app_grew")["call"], json!("limit.put"));
    let l = limit_of(&rules(&mut door), "beta").expect("the limit");
    assert_eq!((l["enforcement"].clone(), l["daily_minutes"].clone()), (json!("block"), json!(70)));

    // An insight that was acted on is hidden for 7 days.
    let r = door.call(svc, "insights.list", json!({}));
    let ids: Vec<String> = shown(&r).into_iter().map(|(id, _)| id).collect();
    for done in ["limit_passed", "late_night", "late_app"] {
        assert!(!ids.iter().any(|i| i == done), "{done} is hidden after the act: {ids:?}");
    }
    rig.stop();
}

#[test]
fn insights_an_ai_asks_for_the_change_and_a_person_confirms_it() {
    let (rig, mut door, _) = start("insights-mcp");
    let svc = rig.svc();
    let mut mcp = rig.local();
    mcp.hello(svc, "mcp");
    // The list is a read call: an AI may ask.
    let r = mcp.call(svc, "insights.list", json!({}));
    assert_eq!(shown(&r).len(), 3, "{r}");
    // The act changes nothing: it returns needs_confirm for the change call of the insight.
    let r = mcp.call(svc, "insights.act", json!({ "id": "limit_passed" }));
    assert_eq!(error_name(&r), "needs_confirm", "{r}");
    let summary = r["error"]["data"]["summary"].as_str().expect("a summary").to_string();
    assert!(summary.contains("180 minutes") && summary.contains("Beta"), "{summary}");
    let rules = result_of(&door.call(svc, "rules.get", json!({}))).clone();
    assert_eq!(rules["limits"][0]["enforcement"], json!("warn"), "nothing changed yet");
    let pending = door.call(svc, "confirm.pending", json!({}));
    assert_eq!(result_of(&pending)["requests"][0]["call"], json!("limit.put"));
    let id = result_of(&pending)["requests"][0]["confirm_id"].as_str().expect("an id").to_string();
    // The dismiss is a change: it needs a confirm too.
    let r = mcp.call(svc, "insights.dismiss", json!({ "id": "goal_streak" }));
    assert_eq!(error_name(&r), "needs_confirm", "{r}");
    // A person answers the first one.
    let r = door.call(svc, "confirm.answer", json!({ "confirm_id": id, "answer": "yes", "input": "click" }));
    assert!(r.get("result").is_some(), "{r}");
    let rules = result_of(&door.call(svc, "rules.get", json!({}))).clone();
    assert_eq!(rules["limits"][0]["enforcement"], json!("block"));
    rig.stop();
}

///: an act says what it changed, `insights.undo` puts the old limit back in the same week and not later, and
/// `insights.restore` shows a dismissed insight again.
#[test]
fn insights_act_can_be_taken_back_and_a_hidden_one_shown_again() {
    let (rig, mut door, _) = start("insights-undo");
    let svc = rig.svc();
    let act = door.call(svc, "insights.act", json!({ "id": "limit_passed" }));
    let c = &result_of(&act)["changed"];
    assert_eq!((c["before"]["enforcement"].as_str(), c["after"]["enforcement"].as_str(), c["undoable"].as_bool()), (Some("warn"), Some("block"), Some(true)), "{act}");
    let undo = door.call(svc, "insights.undo", json!({ "id": "limit_passed" }));
    assert_eq!(result_of(&undo)["result"]["enforcement"], json!("warn"), "{undo}");
    let rules = door.call(svc, "rules.get", json!({}));
    assert_eq!(result_of(&rules)["limits"][0]["enforcement"], json!("warn"));
    assert!(shown(&door.call(svc, "insights.list", json!({}))).iter().any(|(id, _)| id == "limit_passed"), "the insight shows again");
    assert_eq!(error_name(&door.call(svc, "insights.undo", json!({ "id": "limit_passed" }))), "bad_params", "once only");
    // Another act, then a later week: too late.
    door.call(svc, "insights.act", json!({ "id": "limit_passed" }));
    rig.set_utc(START + 8 * DAY);
    let late = door.call(svc, "insights.undo", json!({ "id": "limit_passed" }));
    assert_eq!(error_name(&late), "bad_params", "{late}");
    // restore
    door.call(svc, "insights.dismiss", json!({ "id": "goal_streak" }));
    let r = door.call(svc, "insights.restore", json!({ "id": "goal_streak" }));
    assert_eq!(result_of(&r)["was_hidden"], json!(true));
    rig.stop();
}

///: `hearing.set` takes 60 to 95 dB only, and `rules.get` says so.
#[test]
fn hearing_threshold_is_kept_to_the_range_of_the_slider() {
    let (rig, mut door, _) = start("hearing-range");
    let svc = rig.svc();
    for bad in [59.9, 95.1, 0.0] {
        assert_eq!(error_name(&door.call(svc, "hearing.set", json!({ "threshold_db": bad }))), "bad_params", "{bad}");
    }
    for ok in [60.0, 95.0] {
        assert!(door.call(svc, "hearing.set", json!({ "threshold_db": ok })).get("result").is_some(), "{ok}");
    }
    let h = door.call(svc, "rules.get", json!({}));
    assert_eq!((result_of(&h)["hearing"]["threshold_min_db"].clone(), result_of(&h)["hearing"]["threshold_max_db"].clone()), (json!(60.0), json!(95.0)));
    rig.stop();
}

///: each day keeps the goal that was in force on it.
#[test]
fn each_day_keeps_its_own_goal() {
    let (rig, mut door, _) = start("goal-days");
    let svc = rig.svc();
    // The rows set a goal of 240 minutes (a Pulse 2 goal): every day has it until the first change.
    let d = |n: i64| pulse_core::time::format_day(WEEK_B + n);
    let before = door.call(svc, "usage.range", json!({ "from": d(0), "to": d(7) }));
    assert!(result_of(&before)["days"].as_array().expect("days").iter().all(|x| x["goal_minutes"] == json!(240)), "{before}");
    door.call(svc, "goal.set", json!({ "minutes": 120 }));
    let after = door.call(svc, "usage.range", json!({ "from": d(0), "to": d(7) }));
    let goals: Vec<Value> = result_of(&after)["days"].as_array().expect("days").iter().map(|x| x["goal_minutes"].clone()).collect();
    assert_eq!(goals, [240, 240, 240, 240, 240, 240, 240, 120].map(|g| json!(g)), "{after}");
    rig.stop();
}
