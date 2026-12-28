//! The checks of a Windows test machine run for an earlier step (the test script). They read the record that the test
//! peer of the door made (`examples/door_peer.rs`: every line that the helper sent) and the logs of the test script,
//! and give a verdict for each question. No system call here, so a macOS test machine tests the checks themselves.
//!
//! The questions are the probe's M1, M2, M9 and M10 (the project notes), asked of the real helper:
//!
//! - **M1** The front app events match the test machine's switch log: same apps in the same order, each within 1 s.
//! - **M2** The seconds per app that the events give equal the seconds that the switch log gives, within 1 s per
//!   app. (The probe asked the MCP answer; with the real service this is the lead's step, see the notes.)
//! - **M9** The helper did not crash or hang: it answered every poll and ended with exit code 0 when the door closed.
//! - **M10** Idle is readable and rises while nobody touches the PC; the idle notice carries the moment the threshold
//!   was passed (last input + threshold), and input coming back gives the notice `active` at once.
//! - **D** (desktop to front) After the desktop comes to the front, the next check of the helper shows that nothing
//!   trackable is in front, within 5 seconds; and the safety checks always show what the log says is in front.

use serde_json::{Value, json};

/// How close two times must be in M1 (the probe: 1 s).
pub const M1_GAP_MS: i64 = 1_000;
/// The safety check runs every 5 s; a late answer is still a miss.
pub const REPAIR_LIMIT_MS: i64 = 5_000;
/// Time for the pipe and the scheduler on top of the 5 s.
pub const REPAIR_SLACK_MS: i64 = 1_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub id: &'static str,
    pub pass: bool,
    pub text: String,
}

impl Verdict {
    fn new(id: &'static str, pass: bool, text: String) -> Verdict {
        Verdict { id, pass, text }
    }

    pub fn to_json(&self) -> Value {
        json!({"id": self.id, "result": if self.pass { "PASS" } else { "FAIL" }, "text": self.text})
    }
}

/// `exe name` of the test machine log to the key that the helper sends: no `.exe`, lower case.
pub fn key_of_exe(exe: &str) -> String {
    let lower = exe.trim().to_lowercase();
    lower.strip_suffix(".exe").map(str::to_string).unwrap_or(lower)
}

/// One line of `switch.log` or `phases.log`: `unix_ms<TAB>text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub ms: i64,
    pub text: String,
}

pub fn parse_log(text: &str) -> Vec<LogLine> {
    text.lines()
        .filter_map(|l| {
            let (ms, rest) = l.split_once('\t')?;
            Some(LogLine { ms: ms.trim().parse().ok()?, text: rest.trim().to_string() })
        })
        .collect()
}

/// One line of the peer's record: what the helper sent, when the peer got it (unix ms), and the message.
#[derive(Debug, Clone)]
pub struct Sent {
    pub got_ms: i64,
    pub method: String,
    pub params: Value,
}

pub fn parse_record(text: &str) -> Vec<Sent> {
    text.lines()
        .filter_map(|l| {
            let v: Value = serde_json::from_str(l).ok()?;
            if v.get("dir")? != "in" {
                return None;
            }
            let msg = v.get("msg")?;
            Some(Sent { got_ms: v.get("t")?.as_i64()?, method: msg.get("method")?.as_str()?.to_string(), params: msg.get("params").cloned().unwrap_or(Value::Null) })
        })
        .collect()
}

#[derive(Debug, Clone)]
struct FrontEvent {
    utc_ms: i64,
    mono_ms: i64,
    key: Option<String>,
}

fn front_events(record: &[Sent]) -> Vec<FrontEvent> {
    record
        .iter()
        .filter(|s| s.method == "sys.front_app")
        .filter_map(|s| {
            Some(FrontEvent {
                utc_ms: s.params.pointer("/at/utc_ms")?.as_i64()?,
                mono_ms: s.params.get("mono_ms")?.as_i64()?,
                key: s.params.pointer("/front_app/app").and_then(Value::as_str).map(str::to_string),
            })
        })
        .collect()
}

/// The switches of the test script, after the lines that are not a switch (`app-front <exe>` in `phases.log`
/// are separate). `switch.log` has only switches.
fn switches(log: &[LogLine]) -> Vec<(i64, String)> {
    log.iter().map(|l| (l.ms, key_of_exe(&l.text))).collect()
}

/// The front app events (with an app) from just before the first switch to just after the last one. Later events
/// belong to the other parts of the test machine run (the desktop case, a resume).
fn rows_in_switch_window(record: &[Sent], log: &[(i64, String)]) -> Vec<FrontEvent> {
    let (Some(first), Some(last)) = (log.first().map(|l| l.0), log.last().map(|l| l.0)) else { return Vec::new() };
    front_events(record).into_iter().filter(|e| e.key.is_some() && e.utc_ms >= first - M1_GAP_MS && e.utc_ms <= last + M1_GAP_MS).collect()
}

/// M1.
pub fn m1(record: &[Sent], switch_log: &[LogLine]) -> Verdict {
    let log = switches(switch_log);
    if log.is_empty() {
        return Verdict::new("M1", false, "the switch log is empty".into());
    }
    let rows = rows_in_switch_window(record, &log);
    let apps_rows: Vec<&str> = rows.iter().map(|e| e.key.as_deref().unwrap_or("")).collect();
    let apps_log: Vec<&str> = log.iter().map(|l| l.1.as_str()).collect();
    let n = log.len();
    let same = apps_rows == apps_log;
    let count_ok = rows.len() + 1 >= n && rows.len() <= n + 1;
    let gaps: Vec<i64> = rows.iter().zip(&log).map(|(e, l)| (e.utc_ms - l.0).abs()).collect();
    let max_gap = gaps.iter().copied().max();
    let gap_ok = max_gap.is_some_and(|g| g <= M1_GAP_MS);
    let pass = same && count_ok && gap_ok;
    let mut text = format!("switches={n} events={} same_apps_in_order={same} max_gap_ms={}", rows.len(), max_gap.map_or("none".into(), |g| g.to_string()));
    if !pass {
        text.push_str(&format!(" events_first={:?} log_first={:?}", &apps_rows[..apps_rows.len().min(8)], &apps_log[..apps_log.len().min(8)]));
    }
    Verdict::new("M1", pass, text)
}

/// M2, as far as the helper reaches: the seconds per app by the events (monotonic clock) and by the log (wall
/// clock) for every stretch that has a known end.
pub fn m2(record: &[Sent], switch_log: &[LogLine]) -> Verdict {
    use std::collections::BTreeMap;
    let log = switches(switch_log);
    if log.is_empty() {
        return Verdict::new("M2", false, "the switch log is empty".into());
    }
    let rows = rows_in_switch_window(record, &log);
    let pairs = rows.len().min(log.len());
    if pairs < 2 {
        return Verdict::new("M2", false, format!("only {pairs} stretches to compare"));
    }
    let mut by_events: BTreeMap<String, f64> = BTreeMap::new();
    let mut by_log: BTreeMap<String, f64> = BTreeMap::new();
    for i in 0..pairs - 1 {
        let key = log[i].1.clone();
        *by_events.entry(key.clone()).or_default() += (rows[i + 1].mono_ms - rows[i].mono_ms) as f64 / 1000.0;
        *by_log.entry(key).or_default() += (log[i + 1].0 - log[i].0) as f64 / 1000.0;
    }
    let worst = by_log
        .iter()
        .map(|(k, v)| (v - by_events.get(k).copied().unwrap_or(0.0)).abs())
        .fold(0.0_f64, f64::max);
    Verdict::new("M2", worst <= 1.0, format!("stretches={} apps={} worst_difference_s={worst:.3} (events against the room's switch log; the service answer is the lead's step)", pairs - 1, by_log.len()))
}

/// The record of the helper's end: the exit code (None when it had to be stopped), and the polls the peer sent and
/// the answers that came back.
pub struct Ending {
    pub exit_code: Option<i32>,
    pub safety_polls_sent: usize,
}

/// M9.
pub fn m9(record: &[Sent], ending: &Ending) -> Verdict {
    let answers = record.iter().filter(|s| s.method == "sys.safety_check").count();
    // The last poll may be answered after the peer closed the door: one may be missing.
    let all_answered = answers + 1 >= ending.safety_polls_sent && answers > 0;
    let exit_ok = ending.exit_code == Some(0);
    Verdict::new(
        "M9",
        all_answered && exit_ok,
        format!("exit_code={:?} safety_polls_sent={} answered={answers}", ending.exit_code, ending.safety_polls_sent),
    )
}

struct Check {
    utc_ms: i64,
    idle_seconds: Option<i64>,
    front: Option<String>,
}

fn checks(record: &[Sent]) -> Vec<Check> {
    record
        .iter()
        .filter(|s| s.method == "sys.safety_check")
        .filter_map(|s| {
            Some(Check {
                utc_ms: s.params.pointer("/at/utc_ms")?.as_i64()?,
                idle_seconds: s.params.get("idle_seconds").and_then(Value::as_i64),
                front: s.params.pointer("/front_app/app").and_then(Value::as_str).map(str::to_string),
            })
        })
        .collect()
}

/// M10. `phases` has `last-input` (the last input of the script before the quiet stretch) and `input-back` (the
/// script presses a key after the stretch). `threshold_s` is the idle threshold that the peer registered.
pub fn m10(record: &[Sent], phases: &[LogLine], threshold_s: i64) -> Verdict {
    let find = |name: &str| phases.iter().find(|l| l.text == name).map(|l| l.ms);
    let (Some(last_input), Some(back)) = (find("last-input"), find("input-back")) else {
        return Verdict::new("M10", false, "the room log has no last-input and input-back lines".into());
    };
    let quiet: Vec<Check> = checks(record).into_iter().filter(|c| c.utc_ms > last_input + 1_500 && c.utc_ms < back).collect();
    let readable = !quiet.is_empty() && quiet.iter().all(|c| c.idle_seconds.is_some());
    let values: Vec<i64> = quiet.iter().filter_map(|c| c.idle_seconds).collect();
    let rising = values.len() >= 2 && values.windows(2).all(|w| w[1] >= w[0]) && values.last().unwrap_or(&0) - values.first().unwrap_or(&0) >= 5;
    // The notices of the quiet stretch only (the PC is idle at the start of the run too, and again after the last key).
    let notices: Vec<&Sent> = record
        .iter()
        .filter(|s| s.method == "sys.idle_notice")
        .filter(|s| s.params.pointer("/at/utc_ms").and_then(Value::as_i64).is_some_and(|t| t >= last_input - 1_000 && t <= back + 1_500))
        .collect();
    let idle_notice = notices
        .iter()
        .find(|s| s.params["state"] == "idle" && s.params["threshold_s"] == threshold_s)
        .map(|s| (s.params.pointer("/at/utc_ms").and_then(Value::as_i64).unwrap_or(0), s.got_ms));
    let active_notice = notices
        .iter()
        .find(|s| s.params["state"] == "active" && s.params.pointer("/at/utc_ms").and_then(Value::as_i64).unwrap_or(0) >= back - 1_500)
        .map(|s| (s.params.pointer("/at/utc_ms").and_then(Value::as_i64).unwrap_or(0), s.got_ms));
    let want_idle = last_input + threshold_s * 1000;
    let idle_ok = idle_notice.is_some_and(|(at, _)| (at - want_idle).abs() <= 1_500);
    let active_ok = active_notice.is_some_and(|(at, got)| (at - back).abs() <= 1_500 && got - back <= 2_500);
    let one_idle = notices.iter().filter(|s| s.params["state"] == "idle").count() == 1;
    let pass = readable && rising && idle_ok && active_ok && one_idle;
    Verdict::new(
        "M10",
        pass,
        format!(
            "quiet_checks={} readable={readable} idle_first={:?} idle_last={:?} rising={rising} idle_notice_at_minus_expected_ms={:?} active_notice_at_minus_input_ms={:?} idle_notices={}",
            quiet.len(),
            values.first(),
            values.last(),
            idle_notice.map(|(at, _)| at - want_idle),
            active_notice.map(|(at, _)| at - back),
            notices.iter().filter(|s| s.params["state"] == "idle").count()
        ),
    )
}

/// D: the desktop to the front, and back. `phases` has `desktop-front` and `app-front <exe>` lines.
pub fn desktop(record: &[Sent], phases: &[LogLine]) -> Verdict {
    let Some(desk) = phases.iter().find(|l| l.text == "desktop-front").map(|l| l.ms) else {
        return Verdict::new("D", false, "the room log has no desktop-front line".into());
    };
    let Some(back) = phases.iter().find(|l| l.ms > desk && l.text.starts_with("app-front ")) else {
        return Verdict::new("D", false, "the room log has no app-front line after desktop-front".into());
    };
    let back_key = key_of_exe(back.text.trim_start_matches("app-front "));
    let limit = REPAIR_LIMIT_MS + REPAIR_SLACK_MS;
    // The desktop: an event with no app, or a safety check with no app, not older than the moment it came to front.
    let seen_desktop = record.iter().find_map(|s| {
        let at = s.params.pointer("/at/utc_ms").and_then(Value::as_i64)?;
        let none = (s.method == "sys.front_app" || s.method == "sys.safety_check") && s.params.get("front_app").is_none_or(Value::is_null);
        (none && at >= desk - 200).then_some((s.method.clone(), s.got_ms))
    });
    let desk_ok = seen_desktop.as_ref().is_some_and(|(_, got)| *got - desk <= limit);
    // Back: the same for the app.
    let seen_app = record.iter().find_map(|s| {
        let at = s.params.pointer("/at/utc_ms").and_then(Value::as_i64)?;
        let app = s.params.pointer("/front_app/app").and_then(Value::as_str)?;
        ((s.method == "sys.front_app" || s.method == "sys.safety_check") && app == back_key && at >= back.ms - 200).then_some((s.method.clone(), s.got_ms))
    });
    let app_ok = seen_app.as_ref().is_some_and(|(_, got)| *got - back.ms <= limit);
    Verdict::new(
        "D",
        desk_ok && app_ok,
        format!(
            "desktop shown by {:?} after {:?} ms; app back shown by {:?} after {:?} ms (limit {limit} ms)",
            seen_desktop.as_ref().map(|s| &s.0),
            seen_desktop.as_ref().map(|s| s.1 - desk),
            seen_app.as_ref().map(|s| &s.0),
            seen_app.as_ref().map(|s| s.1 - back.ms)
        ),
    )
}

/// The safety checks always show what the test machine log says is in front (a check never contradicts the log).
pub fn checks_match_the_log(record: &[Sent], switch_log: &[LogLine]) -> Verdict {
    let log = switches(switch_log);
    let mut tested = 0;
    let mut wrong = Vec::new();
    let (first, last) = (log.first().map_or(i64::MAX, |l| l.0), log.last().map_or(i64::MIN, |l| l.0));
    for c in checks(record) {
        // Only the checks of the switch run: the desktop case and the rest come later.
        if c.utc_ms < first || c.utc_ms > last + 3_000 {
            continue;
        }
        // The check must be at least 1.5 s after a switch and before the next one, to leave time for the switch.
        let idx = log.iter().rposition(|l| l.0 + 1_500 <= c.utc_ms);
        let Some(i) = idx else { continue };
        if log.get(i + 1).is_some_and(|n| n.0 <= c.utc_ms + 500) {
            continue;
        }
        tested += 1;
        if c.front.as_deref() != Some(log[i].1.as_str()) {
            wrong.push(format!("{:?} instead of {}", c.front, log[i].1));
        }
    }
    Verdict::new("S", tested > 0 && wrong.is_empty(), format!("checks_compared={tested} wrong={}{}", wrong.len(), wrong.first().map(|w| format!(" (first: {w})")).unwrap_or_default()))
}

/// Sound (2.x row `IsPassivelyConsuming_NoLiveApp_DoesNotThrow`): the helper answers every sound poll, with a level
/// from 0 to 1, also when the PC has no sound device or no app plays; and it reports no sound fault.
pub fn sound(record: &[Sent]) -> Verdict {
    let samples: Vec<&Sent> = record.iter().filter(|s| s.method == "sys.sound").collect();
    let faults = record.iter().filter(|s| s.method == "sys.error" && s.params["item"].as_str().is_some_and(|i| i.starts_with("sound"))).count();
    let levels_ok = samples.iter().all(|s| s.params["level"].as_f64().is_some_and(|l| (0.0..=1.0).contains(&l)) && s.params["playing"].is_boolean());
    let first = samples.first();
    Verdict::new(
        "SOUND",
        !samples.is_empty() && levels_ok && faults == 0,
        format!(
            "samples={} faults={faults} first: device={:?} kind={:?} level={:?} playing={:?} apps={:?}",
            samples.len(),
            first.map(|s| &s.params["device_name"]),
            first.map(|s| &s.params["device_kind"]),
            first.map(|s| &s.params["level"]),
            first.map(|s| &s.params["playing"]),
            first.map(|s| &s.params["playing_apps"]),
        ),
    )
}

/// The session events that the test script makes happen, one line in `phases.log` for each:
/// `msg-lock`, `msg-unlock`, `msg-sleep`, `msg-wake` (a Windows message sent to the helper's window: the mapping
/// is proven, the delivery by the system is not), and `clock-change`, `zone-change` (a real change of the clock and of
/// the time zone: the delivery is proven). After an unlock and a wake the helper must also report the front app.
pub fn sessions(record: &[Sent], phases: &[LogLine]) -> Verdict {
    let expected = [
        ("msg-lock", "lock"),
        ("msg-unlock", "unlock"),
        ("msg-sleep", "sleep"),
        ("msg-wake", "wake"),
        ("clock-change", "clock_change"),
        ("zone-change", "zone_change"),
    ];
    let mut missing = Vec::new();
    let mut seen = 0;
    for line in phases {
        let Some((_, event)) = expected.iter().find(|(label, _)| *label == line.text) else { continue };
        seen += 1;
        let found = record.iter().find(|s| {
            s.method == "sys.session"
                && s.params["event"] == *event
                && s.params.pointer("/at/utc_ms").and_then(Value::as_i64).is_some_and(|at| at >= line.ms - 300 && at <= line.ms + 4_000)
        });
        match found {
            None => missing.push(format!("{event} at {}", line.ms)),
            Some(session) if *event == "unlock" || *event == "wake" => {
                let at = session.params.pointer("/at/utc_ms").and_then(Value::as_i64).unwrap_or(0);
                let resumed = record.iter().any(|s| {
                    s.method == "sys.front_app" && s.params.pointer("/at/utc_ms").and_then(Value::as_i64).is_some_and(|t| t >= at && t <= at + 2_000)
                });
                if !resumed {
                    missing.push(format!("front app report after {event} at {}", line.ms));
                }
            }
            Some(_) => {}
        }
    }
    Verdict::new("SESSION", seen >= 6 && missing.is_empty(), format!("events_asked={seen} missing={missing:?}"))
}

/// Alerts: `alerts.log` has `<ms>\ttoast-history <n>`, `<ms>\tcom-click-sent <alert id>` and
/// `<ms>\tcom-activation-no-helper started=<True|False>`; the commands 5001 (show) and 5002 (clear) were sent.
pub fn alerts(record: &[Sent], alerts_log: &[LogLine]) -> Verdict {
    let result_of = |id: u64| {
        record
            .iter()
            .find(|s| s.method == "sys.command_result" && s.params["command_id"] == id)
            .map(|s| s.params["outcome"].as_str().unwrap_or("?").to_string())
    };
    let shown = result_of(5001);
    let cleared = result_of(5002);
    let history: Option<i64> = alerts_log.iter().find_map(|l| l.text.strip_prefix("toast-history ").and_then(|n| n.trim().parse().ok()));
    let click_id = alerts_log.iter().find_map(|l| l.text.strip_prefix("com-click-sent ").map(|i| i.trim().to_string()));
    let clicked = click_id.as_ref().is_some_and(|id| {
        record.iter().any(|s| s.method == "sys.alert_clicked" && s.params["alert_id"] == id.as_str() && s.params["kind"] == "limit" && s.params["click"] == "limits")
    });
    let no_helper = alerts_log.iter().find_map(|l| l.text.strip_prefix("com-activation-no-helper started=").map(|v| v.trim().eq_ignore_ascii_case("true")));
    let pass = shown.as_deref() == Some("done") && history.is_some_and(|n| n >= 1) && clicked && cleared.as_deref() == Some("done") && no_helper == Some(true);
    Verdict::new(
        "ALERT",
        pass,
        format!("show_result={shown:?} toasts_in_history={history:?} click_reached_the_door={clicked} clear_result={cleared:?} windows_started_the_helper_for_a_click={no_helper:?} (a click by a person: not run)"),
    )
}

// ---------------------------------------------------------------------------------------------------------------
// The test machine run with the REAL service (the test script). There is no test
// peer: the service starts the helper, and `door_peer watch` is a client of the service. It records what the service says
// (events, and the answers of `usage.today`, `status.get` and `capabilities.get`). The questions are the same; the answers
// come through the service. What the service does not show (the raw idle counter, the raw safety checks) is not checked here;
// the run with the test peer checks it.

/// What the watcher recorded.
#[derive(Debug, Default)]
pub struct ServiceRecord {
    /// `front_app.changed` events as the helper's `sys.front_app` lines (`mono_ms` is the event's own time), in the form
    /// that M1 and D read. `got_ms` is when the watcher got the event.
    pub front: Vec<Sent>,
    /// `session.changed` events: (got_ms, state, at utc_ms).
    pub sessions: Vec<(i64, String, i64)>,
    /// `usage.today` answers: (got_ms, seconds of each app of the top 5).
    pub snapshots: Vec<(i64, std::collections::BTreeMap<String, f64>)>,
    /// `status.get` answers: (got_ms, a helper is present).
    pub statuses: Vec<(i64, bool)>,
    /// The `items` of the last `capabilities.get` answer.
    pub capabilities: Option<Value>,
    /// `helper.missing` events.
    pub helper_missing: usize,
}

/// Read `events.jsonl` of the watcher: `{"t": ms, "dir": "in", "msg": line, "call": name}` (`call` only on an answer).
pub fn parse_service_record(text: &str) -> ServiceRecord {
    let mut r = ServiceRecord::default();
    for l in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
        let (Some(t), Some(msg)) = (v.get("t").and_then(Value::as_i64), v.get("msg")) else { continue };
        if v.get("dir") != Some(&json!("in")) {
            continue;
        }
        if let Some(call) = v.get("call").and_then(Value::as_str) {
            let result = msg.get("result");
            match (call, result) {
                ("usage.today", Some(res)) => {
                    let apps = res["top_apps"]
                        .as_array()
                        .map(|a| a.iter().filter_map(|e| Some((e["app"].as_str()?.to_string(), e["seconds"].as_f64()?))).collect())
                        .unwrap_or_default();
                    r.snapshots.push((t, apps));
                }
                ("status.get", Some(res)) => {
                    let present = res["helpers"].as_array().is_some_and(|h| h.iter().any(|e| e["present"] == true));
                    r.statuses.push((t, present));
                }
                ("capabilities.get", Some(res)) => r.capabilities = res.get("items").cloned(),
                _ => {}
            }
            continue;
        }
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        match msg.get("method").and_then(Value::as_str) {
            Some("front_app.changed") => {
                let Some(utc) = params.pointer("/at/utc_ms").and_then(Value::as_i64) else { continue };
                let mut p = json!({"at": params["at"], "mono_ms": utc});
                if let Some(app) = params.get("app").and_then(Value::as_str) {
                    p["front_app"] = json!({"app": app, "name": params["name"], "path": null, "fullscreen": params["fullscreen"]});
                }
                r.front.push(Sent { got_ms: t, method: "sys.front_app".into(), params: p });
            }
            Some("session.changed") => {
                if let (Some(state), Some(at)) = (params["state"].as_str(), params.pointer("/at/utc_ms").and_then(Value::as_i64)) {
                    r.sessions.push((t, state.to_string(), at));
                }
            }
            Some("helper.missing") => r.helper_missing += 1,
            _ => {}
        }
    }
    r
}

/// M2 through the service: the seconds that `usage.today` adds for each app between two snapshots equal the seconds that the
/// switch log gives for the same stretch, within 3 s for each app (each snapshot cuts its seconds down: 1 s each, and the
/// counting works in whole ticks). The window starts at the first snapshot after the first switch and ends at the first
/// snapshot after the last switch plus 1 s.
pub fn m2_service(rec: &ServiceRecord, switch_log: &[LogLine]) -> Verdict {
    use std::collections::BTreeMap;
    let log = switches(switch_log);
    let (Some(first), Some(last)) = (log.first().map(|l| l.0), log.last().map(|l| l.0)) else {
        return Verdict::new("M2", false, "the switch log is empty".into());
    };
    let Some(before) = rec.snapshots.iter().find(|s| s.0 >= first) else {
        return Verdict::new("M2", false, "no usage.today answer after the first switch".into());
    };
    let Some(after) = rec.snapshots.iter().find(|s| s.0 >= last + 1_000) else {
        return Verdict::new("M2", false, "no usage.today answer after the last switch".into());
    };
    let (t0, t1) = (before.0, after.0);
    let mut by_log: BTreeMap<String, f64> = BTreeMap::new();
    for (i, (start, key)) in log.iter().enumerate() {
        let end = log.get(i + 1).map_or(i64::MAX, |n| n.0);
        let (a, b) = ((*start).max(t0), end.min(t1));
        if b > a {
            *by_log.entry(key.clone()).or_default() += (b - a) as f64 / 1000.0;
        }
    }
    let mut worst = 0.0_f64;
    let mut parts = Vec::new();
    for (k, want) in &by_log {
        let got = after.1.get(k).copied().unwrap_or(0.0) - before.1.get(k).copied().unwrap_or(0.0);
        worst = worst.max((got - want).abs());
        parts.push(format!("{k}:service={got:.0}s,log={want:.1}s"));
    }
    Verdict::new("M2", worst <= 3.0 && !by_log.is_empty(), format!("window={:.1}s apps={} worst_difference_s={worst:.1} [{}] (usage.today of the service against the room's switch log)", (t1 - t0) as f64 / 1000.0, by_log.len(), parts.join(" ")))
}

/// D through the service. The service does not send `front_app.changed` for what a safety check finds (the counting core
/// takes the answer), so the proof is in the seconds of `usage.today`: the app that was in front when the desktop came to the
/// front grew before, stops growing within 6 s (the 5 s of the safety check and 1 s for the pipe), and the event of the
/// helper brings the app back. `phases` has `desktop-front` and `app-front <exe>`; `switch_log` gives the last switch.
pub fn desktop_service(rec: &ServiceRecord, switch_log: &[LogLine], phases: &[LogLine]) -> Verdict {
    let fail = |t: &str| Verdict::new("D", false, t.to_string());
    let Some(desk) = phases.iter().find(|l| l.text == "desktop-front").map(|l| l.ms) else { return fail("the room log has no desktop-front line") };
    let Some(back) = phases.iter().find(|l| l.ms > desk && l.text.starts_with("app-front ")) else { return fail("the room log has no app-front line after desktop-front") };
    let key = key_of_exe(back.text.trim_start_matches("app-front "));
    let Some(last_switch) = switch_log.last().map(|l| l.ms) else { return fail("the switch log is empty") };
    let secs = |snap: Option<&(i64, std::collections::BTreeMap<String, f64>)>| snap.map(|s| s.1.get(&key).copied().unwrap_or(0.0));
    let s_start = rec.snapshots.iter().find(|s| s.0 >= last_switch + 500);
    let s_desk = rec.snapshots.iter().rev().find(|s| s.0 <= desk);
    let s_after = rec.snapshots.iter().find(|s| s.0 >= desk + REPAIR_LIMIT_MS + REPAIR_SLACK_MS);
    let s_back = rec.snapshots.iter().rev().find(|s| s.0 <= back.ms);
    let (Some(a), Some(b), Some(c), Some(d)) = (secs(s_start), secs(s_desk), secs(s_after), secs(s_back)) else { return fail("not enough usage.today answers around the desktop case") };
    let grew_before = b - a >= 4.0;
    let stopped = d - c <= 1.0;
    // The helper's own event brings the app back at once.
    let back_event = rec.front.iter().find(|s| s.params.pointer("/front_app/app").and_then(Value::as_str) == Some(key.as_str()) && s.params.pointer("/at/utc_ms").and_then(Value::as_i64).is_some_and(|t| t >= back.ms - 200)).map(|s| s.got_ms - back.ms);
    let back_ok = back_event.is_some_and(|ms| ms <= REPAIR_LIMIT_MS + REPAIR_SLACK_MS);
    Verdict::new(
        "D",
        grew_before && stopped && back_ok,
        format!(
            "app={key}: seconds grew {:.0} before the desktop came to the front, then {:.0} from {} ms after it until the app came back (limit 1); front_app.changed for the app came {back_event:?} ms after it was brought back",
            b - a,
            d - c,
            REPAIR_LIMIT_MS + REPAIR_SLACK_MS
        ),
    )
}

/// M9 through the service: the helper was present in every `status.get` answer, the service sent no `helper.missing`, and the
/// helper ended with exit code 0 when the service stopped.
pub fn m9_service(rec: &ServiceRecord, helper_exit: Option<i32>) -> Verdict {
    // The first answers can come before the service has started the helper (the test machine asks at once; a helper takes some
    // milliseconds to say hello). Those do not count: the helper must be present in every answer from its first one.
    let from_first = rec.statuses.iter().position(|s| s.1).map_or(&[][..], |i| &rec.statuses[i..]);
    let all_present = !from_first.is_empty() && from_first.iter().all(|s| s.1);
    Verdict::new(
        "M9",
        all_present && rec.helper_missing == 0 && helper_exit == Some(0),
        format!("status_answers={} (before_the_helper={}) helper_present_in_all={all_present} helper_missing_events={} helper_exit_code={helper_exit:?}", rec.statuses.len(), rec.statuses.len() - from_first.len(), rec.helper_missing),
    )
}

/// M10 through the service: the service says `idle` at the moment that is the last input plus the threshold, and `active` at
/// the next input. (The raw idle counter is not visible through the service; the run with the test peer shows it.)
pub fn m10_service(rec: &ServiceRecord, phases: &[LogLine], threshold_s: i64) -> Verdict {
    let find = |name: &str| phases.iter().find(|l| l.text == name).map(|l| l.ms);
    let (Some(last_input), Some(back)) = (find("last-input"), find("input-back")) else {
        return Verdict::new("M10", false, "the room log has no last-input and input-back lines".into());
    };
    let in_stretch: Vec<&(i64, String, i64)> = rec.sessions.iter().filter(|s| s.2 >= last_input - 1_000 && s.2 <= back + 1_500).collect();
    let idle = in_stretch.iter().find(|s| s.1 == "idle");
    let active = in_stretch.iter().find(|s| s.1 == "active" && s.2 >= back - 1_500);
    let want_idle = last_input + threshold_s * 1000;
    let idle_ok = idle.is_some_and(|s| (s.2 - want_idle).abs() <= 1_500);
    let active_ok = active.is_some_and(|s| (s.2 - back).abs() <= 1_500 && s.0 - back <= 2_500);
    let one_idle = in_stretch.iter().filter(|s| s.1 == "idle").count() == 1;
    Verdict::new(
        "M10",
        idle_ok && active_ok && one_idle,
        format!(
            "idle_event_at_minus_expected_ms={:?} active_event_at_minus_input_ms={:?} idle_events={} threshold_s={threshold_s}",
            idle.map(|s| s.2 - want_idle),
            active.map(|s| s.2 - back),
            in_stretch.iter().filter(|s| s.1 == "idle").count()
        ),
    )
}

/// The capability list that the service gives (`capabilities.get`) names the same items in the same states as `want` (the
/// Windows column of `spec/system-part.md`, `to_door` of the list of the Windows part). The service may add a reason to a
/// `no`, so only `item` and `state` are compared.
pub fn capabilities_via_service(items: Option<&Value>, want: &Value) -> Verdict {
    capabilities_via_service_either(items, want, &[])
}

/// As [`capabilities_via_service`], but for the items in `either` a list of states is right, not one. A system part
/// decides some cells at run time (macOS: the alert items are `limited` without an app bundle, the sound cells depend on an
/// output device; spec 2.7 and 2.8), so the static list of the crate is the column only for the other items.
pub fn capabilities_via_service_either(items: Option<&Value>, want: &Value, either: &[(&str, &[&str])]) -> Verdict {
    let pairs = |v: &Value| -> Vec<(String, String)> {
        v.as_array().map(|a| a.iter().map(|e| (e["item"].as_str().unwrap_or("?").to_string(), e["state"].as_str().unwrap_or("?").to_string())).collect()).unwrap_or_default()
    };
    let (got, want) = (items.map(pairs).unwrap_or_default(), pairs(want));
    let got_all = got.len();
    // `websites` is not an item of the system part: the service adds it (the helper reads the address bar), so it is not compared.
    let got: Vec<(String, String)> = got.into_iter().filter(|(i, _)| i != "websites").collect();
    let cell_ok = |g: &(String, String), w: &(String, String)| {
        // an `either` item passes when the state of the service and the state of the column are both in its list
        g.0 == w.0
            && either
                .iter()
                .find(|(i, _)| *i == g.0)
                .map_or(g.1 == w.1, |(_, states)| states.contains(&g.1.as_str()) && states.contains(&w.1.as_str()))
    };
    let equal = !got.is_empty() && got.len() == want.len() && got.iter().zip(want.iter()).all(|(g, w)| cell_ok(g, w));
    let text = got.iter().map(|(i, s)| format!("{i}={s}")).collect::<Vec<_>>().join(" ");
    Verdict::new("C", equal, format!("{got_all} items ({} of the system part); equals the column of this system: {equal}; capabilities.get of the service: {text}", got.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn front(got: i64, utc: i64, mono: i64, app: Option<&str>) -> Sent {
        let mut params = json!({"at": {"utc_ms": utc, "offset_min": 0}, "mono_ms": mono});
        if let Some(a) = app {
            params["front_app"] = json!({"app": a, "name": a, "path": null, "fullscreen": false});
        }
        Sent { got_ms: got, method: "sys.front_app".into(), params }
    }

    fn check(got: i64, utc: i64, idle: Option<i64>, app: Option<&str>) -> Sent {
        let mut params = json!({"at": {"utc_ms": utc, "offset_min": 0}, "mono_ms": utc});
        if let Some(i) = idle {
            params["idle_seconds"] = json!(i);
        }
        if let Some(a) = app {
            params["front_app"] = json!({"app": a, "name": a, "path": null, "fullscreen": false});
        }
        Sent { got_ms: got, method: "sys.safety_check".into(), params }
    }

    fn log(lines: &[(i64, &str)]) -> Vec<LogLine> {
        lines.iter().map(|(ms, t)| LogLine { ms: *ms, text: t.to_string() }).collect()
    }

    #[test]
    fn exe_names_become_keys() {
        assert_eq!(key_of_exe("Notepad.EXE"), "notepad");
        assert_eq!(key_of_exe(" winver.exe "), "winver");
        assert_eq!(key_of_exe("explorer"), "explorer");
    }

    #[test]
    fn logs_parse() {
        let l = parse_log("1000\tnotepad.exe\nbad line\n2000\tmspaint.exe\n");
        assert_eq!(l, log(&[(1000, "notepad.exe"), (2000, "mspaint.exe")]));
        let rec = parse_record("{\"t\":5,\"dir\":\"in\",\"msg\":{\"method\":\"sys.session\",\"params\":{\"event\":\"lock\"}}}\n{\"t\":6,\"dir\":\"out\",\"msg\":{\"method\":\"do.poll\"}}\nnot json\n");
        assert_eq!(rec.len(), 1);
        assert_eq!(rec[0].method, "sys.session");
    }

    #[test]
    fn m1_and_m2_pass_for_events_that_follow_the_log() {
        let sw = log(&[(10_000, "a.exe"), (15_000, "b.exe"), (20_000, "a.exe"), (25_000, "b.exe")]);
        let rec = vec![
            front(10_100, 10_050, 5_050, Some("a")),
            front(15_100, 15_040, 10_040, Some("b")),
            front(20_100, 20_080, 15_080, Some("a")),
            front(25_100, 25_070, 20_070, Some("b")),
        ];
        assert!(m1(&rec, &sw).pass, "{}", m1(&rec, &sw).text);
        assert!(m2(&rec, &sw).pass, "{}", m2(&rec, &sw).text);
    }

    #[test]
    fn m1_ignores_events_after_the_last_switch_and_before_the_first() {
        let sw = log(&[(10_000, "a.exe"), (15_000, "b.exe")]);
        let rec = vec![
            front(0, 2_000, 0, Some("c")), // before the switch run
            front(0, 10_050, 5_050, Some("a")),
            front(0, 15_040, 10_040, Some("b")),
            front(0, 90_000, 85_000, Some("b")), // a resume report, later
        ];
        assert!(m1(&rec, &sw).pass, "{}", m1(&rec, &sw).text);
        assert!(m2(&rec, &sw).pass, "{}", m2(&rec, &sw).text);
    }

    #[test]
    fn m1_fails_for_a_wrong_order_a_late_event_and_a_missing_event() {
        let sw = log(&[(10_000, "a.exe"), (15_000, "b.exe"), (20_000, "a.exe")]);
        let wrong_order = vec![front(0, 10_050, 0, Some("a")), front(0, 15_040, 0, Some("c")), front(0, 20_080, 0, Some("a"))];
        assert!(!m1(&wrong_order, &sw).pass);
        let late = vec![front(0, 10_050, 0, Some("a")), front(0, 16_500, 0, Some("b")), front(0, 20_080, 0, Some("a"))];
        assert!(!m1(&late, &sw).pass);
        let missing = vec![front(0, 10_050, 0, Some("a")), front(0, 20_080, 0, Some("a"))];
        assert!(!m1(&missing, &sw).pass);
        assert!(!m1(&[], &[]).pass);
    }

    #[test]
    fn m2_fails_when_the_monotonic_clock_disagrees_with_the_wall_clock() {
        let sw = log(&[(10_000, "a.exe"), (15_000, "b.exe"), (20_000, "a.exe")]);
        let rec = vec![front(0, 10_000, 0, Some("a")), front(0, 15_000, 7_000, Some("b")), front(0, 20_000, 12_000, Some("a"))];
        assert!(!m2(&rec, &sw).pass);
    }

    #[test]
    fn m9_needs_a_clean_exit_and_the_answers() {
        let rec: Vec<Sent> = (0..5).map(|i| check(i, i, Some(1), Some("a"))).collect();
        assert!(m9(&rec, &Ending { exit_code: Some(0), safety_polls_sent: 5 }).pass);
        assert!(m9(&rec, &Ending { exit_code: Some(0), safety_polls_sent: 6 }).pass, "the last poll may be unanswered");
        assert!(!m9(&rec, &Ending { exit_code: Some(0), safety_polls_sent: 9 }).pass);
        assert!(!m9(&rec, &Ending { exit_code: Some(-1073741819), safety_polls_sent: 5 }).pass);
        assert!(!m9(&rec, &Ending { exit_code: None, safety_polls_sent: 5 }).pass, "a helper that had to be killed hung");
    }

    #[test]
    fn m10_checks_the_idle_counter_and_both_notices() {
        let phases = log(&[(100_000, "last-input"), (140_000, "input-back")]);
        let notice = |state: &str, thr: i64, at: i64, got: i64| Sent {
            got_ms: got,
            method: "sys.idle_notice".into(),
            params: json!({"threshold_s": thr, "state": state, "at": {"utc_ms": at, "offset_min": 0}, "mono_ms": at}),
        };
        let mut rec = vec![
            check(105_000, 105_000, Some(5), None),
            check(110_000, 110_000, Some(10), None),
            check(115_000, 115_000, Some(15), None),
            check(135_000, 135_000, Some(35), None),
            notice("idle", 20, 120_010, 120_050),
            notice("active", 0, 140_020, 140_100),
        ];
        let v = m10(&rec, &phases, 20);
        assert!(v.pass, "{}", v.text);
        // the idle counter goes down in the quiet stretch
        rec[2] = check(115_000, 115_000, Some(2), None);
        assert!(!m10(&rec, &phases, 20).pass);
        // the idle notice carries the wrong moment (the moment of the check, not of the threshold)
        rec[2] = check(115_000, 115_000, Some(15), None);
        rec[4] = notice("idle", 20, 123_500, 123_500);
        assert!(!m10(&rec, &phases, 20).pass);
        // an idle notice from before the quiet stretch (the PC was idle at the start too) or from after the last key
        // is not the one that is asked for, and does not make the answer wrong
        rec[4] = notice("idle", 20, 120_010, 120_050);
        rec.push(notice("idle", 20, 20_000, 20_050));
        rec.push(notice("idle", 20, 160_000, 160_050));
        assert!(m10(&rec, &phases, 20).pass, "{}", m10(&rec, &phases, 20).text);
    }

    #[test]
    fn desktop_must_show_within_five_seconds_by_event_or_by_check() {
        let phases = log(&[(50_000, "desktop-front"), (60_000, "app-front notepad.exe")]);
        // the event comes at once, the app comes back with a late check
        let rec = vec![front(50_100, 50_050, 0, None), check(64_000, 64_000, Some(1), Some("notepad"))];
        let v = desktop(&rec, &phases);
        assert!(v.pass, "{}", v.text);
        // the event is lost: the check 4.5 s later shows it
        let rec = vec![check(54_500, 54_500, Some(1), None), check(64_000, 64_000, Some(1), Some("notepad"))];
        assert!(desktop(&rec, &phases).pass);
        // nothing shows the desktop for 9 s
        let rec = vec![check(59_000, 59_000, Some(1), None), check(64_000, 64_000, Some(1), Some("notepad"))];
        assert!(!desktop(&rec, &phases).pass);
    }

    fn session(got: i64, event: &str, utc: i64) -> Sent {
        Sent { got_ms: got, method: "sys.session".into(), params: json!({"event": event, "at": {"utc_ms": utc, "offset_min": 0}, "mono_ms": 0}) }
    }

    #[test]
    fn sessions_need_each_event_and_the_front_report_after_a_resume() {
        let phases = log(&[
            (1_000, "msg-lock"), (2_000, "msg-unlock"), (3_000, "msg-sleep"), (4_000, "msg-wake"), (5_000, "clock-change"), (6_000, "zone-change"),
        ]);
        let mut rec = vec![
            session(1_010, "lock", 1_005),
            session(2_010, "unlock", 2_005),
            front(2_020, 2_010, 0, Some("a")),
            session(3_010, "sleep", 3_005),
            session(4_010, "wake", 4_005),
            front(4_020, 4_010, 0, Some("a")),
            session(5_010, "clock_change", 5_005),
            session(6_010, "zone_change", 6_005),
        ];
        assert!(sessions(&rec, &phases).pass, "{}", sessions(&rec, &phases).text);
        rec.remove(5); // no front report after the wake
        assert!(!sessions(&rec, &phases).pass);
        rec.truncate(3); // the rest is missing
        assert!(!sessions(&rec, &phases).pass);
    }

    #[test]
    fn alerts_need_the_toast_the_click_and_the_clear() {
        let result = |id: u64, outcome: &str| Sent { got_ms: 0, method: "sys.command_result".into(), params: json!({"command_id": id, "outcome": outcome, "mono_ms": 0}) };
        let clicked = Sent { got_ms: 0, method: "sys.alert_clicked".into(), params: json!({"alert_id": "abc", "kind": "limit", "click": "limits", "at": {"utc_ms": 1, "offset_min": 0}, "mono_ms": 1}) };
        let al = log(&[(1, "toast-history 1"), (2, "com-click-sent abc"), (3, "com-activation-no-helper started=True")]);
        let rec = vec![result(5001, "done"), clicked.clone(), result(5002, "done")];
        assert!(alerts(&rec, &al).pass, "{}", alerts(&rec, &al).text);
        assert!(!alerts(&[result(5001, "failed"), clicked.clone(), result(5002, "done")], &al).pass);
        assert!(!alerts(&[result(5001, "done"), result(5002, "done")], &al).pass, "the click did not reach the door");
        let none_in_history = log(&[(1, "toast-history 0"), (2, "com-click-sent abc"), (3, "com-activation-no-helper started=True")]);
        assert!(!alerts(&rec, &none_in_history).pass);
    }

    #[test]
    fn sound_needs_an_answer_in_range_and_no_fault() {
        let sample = |level: f64| Sent { got_ms: 0, method: "sys.sound".into(), params: json!({"level": level, "playing": false, "device_name": "", "device_kind": "other", "playing_apps": []}) };
        assert!(sound(&[sample(0.0), sample(0.5)]).pass);
        assert!(!sound(&[]).pass, "no sound answer at all");
        assert!(!sound(&[sample(1.5)]).pass);
        let fault = Sent { got_ms: 0, method: "sys.error".into(), params: json!({"item": "sound_level", "text": "x"}) };
        assert!(!sound(&[sample(0.5), fault]).pass);
    }

    #[test]
    fn a_safety_check_that_contradicts_the_log_fails() {
        let sw = log(&[(10_000, "a.exe"), (20_000, "b.exe")]);
        let good = vec![check(14_000, 14_000, Some(1), Some("a")), check(22_500, 22_500, Some(1), Some("b"))];
        assert!(checks_match_the_log(&good, &sw).pass);
        let bad = vec![check(14_000, 14_000, Some(1), Some("a")), check(22_500, 22_500, Some(1), Some("a"))];
        assert!(!checks_match_the_log(&bad, &sw).pass);
        // checks after the switch run (the desktop case) are not judged here
        let later = vec![check(14_000, 14_000, Some(1), Some("a")), check(22_500, 22_500, Some(1), Some("b")), check(60_000, 60_000, Some(1), None)];
        assert!(checks_match_the_log(&later, &sw).pass);
        // a check right after a switch is not judged: the switch is still happening
        let early = vec![check(20_300, 20_300, Some(1), Some("a"))];
        assert!(!checks_match_the_log(&early, &sw).pass, "nothing was judged, so no pass");
    }

    fn svc_line(t: i64, v: Value, call: Option<&str>) -> String {
        let mut line = json!({"t": t, "dir": "in", "msg": v});
        if let Some(c) = call {
            line["call"] = json!(c);
        }
        line.to_string()
    }

    fn today(t: i64, apps: &[(&str, i64)]) -> String {
        let top: Vec<Value> = apps.iter().map(|(a, s)| json!({"app": a, "seconds": s})).collect();
        svc_line(t, json!({"id": 1, "result": {"top_apps": top}}), Some("usage.today"))
    }

    #[test]
    fn the_service_record_gives_the_same_checks_as_the_peer_record() {
        let ev = |t: i64, at: i64, app: Value| svc_line(t, json!({"method": "front_app.changed", "params": {"app": app, "name": "x", "fullscreen": false, "at": {"utc_ms": at, "offset_min": 0}}}), None);
        let text = [
            ev(10_100, 10_050, json!("a")),
            ev(15_100, 15_040, json!("b")),
            ev(20_100, 20_080, json!("a")),
            ev(50_300, 50_200, Value::Null),
            svc_line(60_050, json!({"method": "session.changed", "params": {"session_id": "1", "state": "idle", "at": {"utc_ms": 60_020, "offset_min": 0}}}), None),
            svc_line(70_100, json!({"method": "session.changed", "params": {"session_id": "1", "state": "active", "at": {"utc_ms": 70_030, "offset_min": 0}}}), None),
            svc_line(5, json!({"id": 2, "result": {"helpers": [{"present": true}]}}), Some("status.get")),
            svc_line(6, json!({"id": 3, "result": {"items": [{"item": "tray", "state": "no", "reason": "x", "missing": null}]}}), Some("capabilities.get")),
            today(10_000, &[("a", 100)]),
            today(21_100, &[("a", 106), ("b", 5)]),
        ]
        .join("\n");
        let rec = parse_service_record(&text);
        let sw = log(&[(10_000, "a.exe"), (15_000, "b.exe"), (20_000, "a.exe")]);
        assert!(m1(&rec.front, &sw).pass, "{}", m1(&rec.front, &sw).text);
        let m2 = m2_service(&rec, &sw);
        assert!(m2.pass, "{}", m2.text);
        let phases = log(&[(40_000, "last-input"), (70_000, "input-back"), (50_000, "desktop-front"), (55_000, "app-front a.exe")]);
        let m10 = m10_service(&rec, &phases, 20);
        assert!(m10.pass, "{}", m10.text);
        assert!(m9_service(&rec, Some(0)).pass);
        assert!(!m9_service(&rec, Some(1)).pass);
        // a first answer before the helper has said hello does not count; a later gap does
        let mut early = parse_service_record(&text);
        early.statuses.insert(0, (1, false));
        assert!(m9_service(&early, Some(0)).pass);
        early.statuses.push((2, false));
        assert!(!m9_service(&early, Some(0)).pass);
        assert!(!m9_service(&rec, None).pass);
        let want = json!([{"item": "tray", "state": "no", "reason": null, "missing": null}]);
        assert!(capabilities_via_service(rec.capabilities.as_ref(), &want).pass);
        assert!(!capabilities_via_service(rec.capabilities.as_ref(), &json!([{"item": "tray", "state": "yes"}])).pass);
        let either: &[(&str, &[&str])] = &[("tray", &["yes", "no"])];
        assert!(capabilities_via_service_either(rec.capabilities.as_ref(), &json!([{"item": "tray", "state": "yes"}]), either).pass);
        assert!(!capabilities_via_service_either(rec.capabilities.as_ref(), &json!([{"item": "tray", "state": "limited"}]), either).pass);
        // the desktop case through the seconds of the service
        let ph = log(&[(40_000, "desktop-front"), (50_000, "app-front a.exe")]);
        let sw2 = log(&[(30_000, "a.exe")]);
        let snaps = |pairs: &[(i64, i64)]| parse_service_record(&pairs.iter().map(|(t, a)| today(*t, &[("a", *a)])).collect::<Vec<_>>().join("\n"));
        let good = snaps(&[(31_000, 10), (39_900, 19), (47_000, 19), (49_900, 19)]);
        let mut good_rec = good;
        good_rec.front.push(Sent { got_ms: 50_100, method: "sys.front_app".into(), params: json!({"at": {"utc_ms": 50_050, "offset_min": 0}, "mono_ms": 50_050, "front_app": {"app": "a"}}) });
        let v = desktop_service(&good_rec, &sw2, &ph);
        assert!(v.pass, "{}", v.text);
        let still_counting = snaps(&[(31_000, 10), (39_900, 19), (47_000, 26), (49_900, 29)]);
        assert!(!desktop_service(&still_counting, &sw2, &ph).pass);
        // the service says 20 s of "b" where the log says 5 s: M2 fails
        let bad = parse_service_record(&[today(10_000, &[("a", 100)]), today(21_100, &[("a", 109), ("b", 25)])].join("\n"));
        assert!(!m2_service(&bad, &sw).pass);
    }
}
