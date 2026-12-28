//! The controls from the command line: `pulse controls`, `limit`, `bedtime`, `break`, `focus`, `insights` and
//! `confirm`. They are clients of the door like every command: `controls.get`, `controls.set`, `limit.delete`,
//! `limit.more_time`, `insights.*` and `confirm.*`. `pulse` has the client kind `cli`, so its changes run at once. The one
//! thing it never does is answer for an AI: `pulse confirm` reads the answer as typed text in a terminal, and refuses
//! to read it from a pipe (door E.4, step 5). There is no switch that skips the question.

use super::{CliApp, OK, now_utc_ms};
use crate::door::{CallError, Door};
use crate::fmt;
use crate::texts;
use pulse_types::model::Stamp;
use serde_json::{Value, json};

impl CliApp<'_> {
    /// `pulse controls [--json]`: every control and its number.
    pub(super) fn controls(&mut self, options: &[String]) -> i32 {
        let json = match self.only_json("controls", options) {
            Ok(j) => j,
            Err(code) => return code,
        };
        self.with_door(|me, door| match me.ask::<Value>(door, "controls.get", json!({})) {
            Ok((raw, _)) if json => me.print_json(&raw),
            Ok((raw, _)) => me.print_controls(&raw, None),
            Err(code) => code,
        })
    }

    /// `pulse limit set <app> <minutes> | on <app> | off <app> | remove <app> | more <app>`, with `--block`, `--warn`, `--json`.
    pub(super) fn limit(&mut self, options: &[String]) -> i32 {
        let (mut words, mut json, mut block, mut warn) = (Vec::new(), false, false, false);
        for o in options {
            match o.to_lowercase().as_str() {
                "--json" => json = true,
                "--block" => block = true,
                "--warn" => warn = true,
                x if x.starts_with("--") => return self.fail(texts::format("Cli_BadOption", &[o, "limit"])),
                _ => words.push(o.clone()),
            }
        }
        let verb = words.first().map(|w| w.to_lowercase()).unwrap_or_default();
        if !matches!(verb.as_str(), "set" | "on" | "off" | "remove" | "more") || words.len() < 2 || (block && warn) {
            return self.fail(texts::get("Cli_Help_Limit"));
        }
        let target = words[1].to_lowercase();
        let minutes = if verb == "set" {
            match words.get(2).and_then(|m| m.parse::<u32>().ok()) {
                Some(m) => Some(m),
                None => return self.fail(texts::format("Cli_BadMinutes", &[words.get(2).map_or("", String::as_str)])),
            }
        } else {
            None
        };
        if words.len() > if verb == "set" { 3 } else { 2 } {
            return self.fail(texts::format("Cli_BadOption", &[&words[words.len() - 1], "limit"]));
        }
        self.with_door(|me, door| match verb.as_str() {
            "remove" => match me.ask::<Value>(door, "limit.delete", json!({ "app": target })) {
                Ok((raw, _)) if json => me.print_json(&raw),
                Ok((raw, _)) if raw["deleted"] == json!(true) => {
                    me.line(&texts::format("Cli_LimitRemoved", &[&target]));
                    OK
                }
                Ok(_) => me.fail(texts::format("Cli_LimitNotFound", &[&target])),
                Err(code) => code,
            },
            "more" => match me.ask::<Value>(door, "limit.more_time", json!({ "app": target })) {
                Ok((raw, _)) if json => me.print_json(&raw),
                Ok((raw, _)) => {
                    let until = serde_json::from_value::<Stamp>(raw["until"].clone()).map_or_else(|_| String::new(), |s| fmt::when(&s, now_utc_ms()));
                    me.line(&texts::format("Cli_MoreTime", &[&target, &until]));
                    OK
                }
                Err(code) => code,
            },
            _ => {
                // A limit keeps its kind unless the person says `--block` or `--warn`: turning a block off must not turn it into
                // a time limit (controls.set sets the level by the control).
                let control = if block {
                    "block"
                } else if warn {
                    "time_limit"
                } else {
                    match me.ask::<Value>(door, "controls.get", json!({})) {
                        Ok((c, _)) if c["blocks"].as_array().is_some_and(|b| b.iter().any(|x| x["target"] == json!(target))) => "block",
                        Ok(_) => "time_limit",
                        Err(code) => return code,
                    }
                };
                let mut params = json!({ "control": control, "target": target });
                match verb.as_str() {
                    "set" => params["number"] = json!(minutes),
                    other => params["enabled"] = json!(other == "on"),
                }
                me.change_control(door, params, json, Some(&target))
            }
        })
    }

    /// `pulse bedtime [on|off] [HH:MM]`
    pub(super) fn bedtime(&mut self, options: &[String]) -> i32 {
        self.simple_control("bedtime", options, |me, word| match parse_clock(word) {
            Some(m) => Ok(m),
            None => Err(me.fail(texts::format("Cli_BadTime", &[word]))),
        })
    }

    /// `pulse break [on|off] [minutes]`
    pub(super) fn break_reminder(&mut self, options: &[String]) -> i32 {
        self.simple_control("break", options, |me, word| match word.parse::<u32>() {
            Ok(m) => Ok(m),
            Err(_) => Err(me.fail(texts::format("Cli_BadMinutes", &[word]))),
        })
    }

    /// `pulse focus [start [minutes] | stop]`
    pub(super) fn focus(&mut self, options: &[String]) -> i32 {
        let mut json = false;
        let mut words = Vec::new();
        for o in options {
            if o.eq_ignore_ascii_case("--json") {
                json = true;
            } else {
                words.push(o.to_lowercase());
            }
        }
        let mut params = json!({ "control": "focus_session" });
        match words.first().map(String::as_str) {
            None => return self.show("focus_session", json),
            Some("start") => {
                params["enabled"] = json!(true);
                if let Some(m) = words.get(1) {
                    match m.parse::<u32>() {
                        Ok(n) => params["number"] = json!(n),
                        Err(_) => return self.fail(texts::format("Cli_BadMinutes", &[m])),
                    }
                }
            }
            Some("stop") => params["enabled"] = json!(false),
            Some(other) => return self.fail(texts::format("Cli_BadOption", &[other, "focus"])),
        }
        if words.len() > 2 || words.len() == 2 && words[0] == "stop" {
            return self.fail(texts::format("Cli_BadOption", &[&words[words.len() - 1], "focus"]));
        }
        self.with_door(|me, door| me.change_control(door, params, json, None))
    }

    /// `pulse insights [--json]`, `pulse insights act <id>`, `pulse insights dismiss <id>`.
    pub(super) fn insights(&mut self, options: &[String]) -> i32 {
        let json = options.iter().any(|o| o.eq_ignore_ascii_case("--json"));
        let words: Vec<&String> = options.iter().filter(|o| !o.eq_ignore_ascii_case("--json")).collect();
        let (method, id) = match words.as_slice() {
            [] => ("insights.list", None),
            [verb, id] if verb.eq_ignore_ascii_case("act") => ("insights.act", Some(id.to_string())),
            [verb, id] if verb.eq_ignore_ascii_case("dismiss") => ("insights.dismiss", Some(id.to_string())),
            [first, ..] => return self.fail(texts::format("Cli_BadOption", &[first, "insights"])),
        };
        self.with_door(|me, door| {
            let params = id.as_ref().map_or_else(|| json!({}), |id| json!({ "id": id }));
            let (raw, _) = match me.ask::<Value>(door, method, params) {
                Ok(v) => v,
                Err(code) => return code,
            };
            if json {
                return me.print_json(&raw);
            }
            match method {
                "insights.act" => me.line(&texts::get("Cli_InsightDone")),
                "insights.dismiss" => me.line(&texts::get("Cli_InsightHidden")),
                _ => {
                    let list = raw["insights"].as_array().cloned().unwrap_or_default();
                    if list.is_empty() {
                        me.line(&texts::get("Cli_NoInsights"));
                    }
                    for i in &list {
                        me.line(&format!("{}: {}", i["id"].as_str().unwrap_or(""), i["text"].as_str().unwrap_or("")));
                        if i["action"].is_object() {
                            me.line(&texts::format("Cli_InsightHint", &[i["id"].as_str().unwrap_or("")]));
                        }
                    }
                }
            }
            OK
        })
    }

    /// `pulse confirm [--json]`: the changes that an AI asked for. The person answers each one by typing `yes` or `no`.
    /// With `--json` it only lists them. The answer is `input` = `typed` and is read from a terminal only.
    pub(super) fn confirm(&mut self, options: &[String]) -> i32 {
        let json = match self.only_json("confirm", options) {
            Ok(j) => j,
            Err(code) => return code,
        };
        self.with_door(|me, door| {
            let (raw, _) = match me.ask::<Value>(door, "confirm.pending", json!({})) {
                Ok(v) => v,
                Err(code) => return code,
            };
            if json {
                return me.print_json(&raw);
            }
            let requests = raw["requests"].as_array().cloned().unwrap_or_default();
            if requests.is_empty() {
                me.line(&texts::get("Cli_ConfirmNone"));
                return OK;
            }
            let mut code = OK;
            for r in &requests {
                let id = r["confirm_id"].as_str().unwrap_or("");
                me.line(&texts::format("Cli_ConfirmAsk", &[r["summary"].as_str().unwrap_or("")]));
                me.line(&texts::get("Cli_ConfirmPrompt"));
                let Some(typed) = me.backend.typed_answer() else {
                    return me.fail(texts::get("Cli_ConfirmNeedsTerminal"));
                };
                // Only the word `yes` allows the change. Anything else refuses it.
                let yes = typed.trim().eq_ignore_ascii_case("yes");
                match door.call("confirm.answer", json!({ "confirm_id": id, "answer": if yes { "yes" } else { "no" }, "input": "typed" })) {
                    Ok(_) => me.line(&texts::get(if yes { "Cli_ConfirmApproved" } else { "Cli_ConfirmDeclined" })),
                    Err(e) => code = me.call_failed(&e).max(code),
                }
            }
            code
        })
    }

    // ---------------- helpers ----------------

    /// `bedtime` and `break`: words `on`, `off` and one number; no word shows the control.
    fn simple_control(&mut self, control: &str, options: &[String], number: impl Fn(&mut Self, &str) -> Result<u32, i32>) -> i32 {
        let mut params = json!({ "control": control });
        let mut json = false;
        for o in options {
            match o.to_lowercase().as_str() {
                "--json" => json = true,
                "on" => params["enabled"] = json!(true),
                "off" => params["enabled"] = json!(false),
                _ => match number(self, o.as_str()) {
                    Ok(n) => params["number"] = json!(n),
                    Err(code) => return code,
                },
            }
        }
        if params.as_object().is_some_and(|p| p.len() == 1) {
            return self.show(control, json);
        }
        self.with_door(|me, door| me.change_control(door, params, json, None))
    }

    fn show(&mut self, control: &str, json: bool) -> i32 {
        let control = control.to_string();
        self.with_door(|me, door| match me.ask::<Value>(door, "controls.get", json!({})) {
            Ok((raw, _)) if json => me.print_json(&raw),
            Ok((raw, _)) => me.print_controls(&raw, Some((control.as_str(), None))),
            Err(code) => code,
        })
    }

    /// One `controls.set`, then the changed control (or the whole answer with `--json`).
    fn change_control(&mut self, door: &mut dyn Door, params: Value, json: bool, target: Option<&str>) -> i32 {
        let control = params["control"].as_str().unwrap_or("").to_string();
        match me_set(self, door, params) {
            Ok(raw) if json => self.print_json(&raw),
            Ok(raw) => self.print_controls(&raw, Some((control.as_str(), target))),
            Err(code) => code,
        }
    }

    /// Print the controls; with `only`, the one control (and for a limit, its target).
    fn print_controls(&mut self, c: &Value, only: Option<(&str, Option<&str>)>) -> i32 {
        let want = |control: &str, target: &str| only.is_none_or(|(k, t)| k == control && t.is_none_or(|t| t == target));
        let on = |v: &Value| texts::get(if v.as_bool() == Some(true) { "Cli_ControlOn" } else { "Cli_ControlOff" });
        let mut lines = Vec::new();
        for (list, label_key) in [("time_limits", "Cli_ControlTimeLimit"), ("blocks", "Cli_ControlBlock")] {
            for l in c[list].as_array().into_iter().flatten() {
                let (control, target) = (l["control"].as_str().unwrap_or(""), l["target"].as_str().unwrap_or(""));
                if !want(control, target) {
                    continue;
                }
                let name = fmt::printable(l["name"].as_str().unwrap_or(target));
                let mut line = format!("{}: {name} ({target}): {}", texts::get(label_key), on(&l["enabled"]));
                if let Some(m) = l["minutes"].as_u64().filter(|m| *m > 0) {
                    line.push_str(&format!(", {}", texts::format("Limits_SummaryMinutesPerDay", &[&m.to_string()])));
                }
                if l["reached"] == json!(true) {
                    line.push_str(&format!(", {}", texts::get("Cli_ControlReached")));
                }
                lines.push(line);
            }
        }
        if only.is_none() && lines.is_empty() {
            lines.push(texts::get("Cli_ControlsNone"));
        }
        if only.is_none_or(|(k, _)| k == "bedtime") {
            let b = &c["bedtime"];
            let clock = |v: &Value| clock_text(v.as_u64().unwrap_or(0));
            lines.push(format!(
                "{}: {}, {}",
                texts::get("Cli_ControlBedtime"),
                on(&b["enabled"]),
                texts::format("Settings_WindDownActiveRange", &[&clock(&b["start_minute"]), &clock(&b["end_minute"])])
            ));
        }
        for (key, label_key) in [("focus_session", "Cli_ControlFocus"), ("break", "Cli_ControlBreak")] {
            if only.is_none_or(|(k, _)| k == key) {
                let v = &c[key];
                let minutes = v["minutes"].as_u64().unwrap_or(0).to_string();
                lines.push(format!("{}: {}, {}", texts::get(label_key), on(&v["enabled"]), texts::format("Time_MinutesLong", &[&minutes])));
            }
        }
        for l in lines {
            self.line(&l);
        }
        OK
    }
}

/// `controls.set`. A change that waits for a person cannot happen from the command line (it is a `cli` client), so any
/// answer other than a result is a fault to show.
fn me_set(app: &mut CliApp<'_>, door: &mut dyn Door, params: Value) -> Result<Value, i32> {
    match door.call("controls.set", params) {
        Ok(v) => Ok(v),
        Err(e @ CallError::NeedsConfirm { .. }) => Err(app.fail(texts::format("Cli_Failed", &[&e.text()]))),
        Err(e) => Err(app.call_failed(&e)),
    }
}

/// `22:30` or `22.30` to minutes after midnight.
fn parse_clock(word: &str) -> Option<u32> {
    let (h, m) = word.split_once([':', '.'])?;
    let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
    (h < 24 && m < 60 && h.to_string().len() <= 2 && m.to_string().len() <= 2).then_some(h * 60 + m)
}

fn clock_text(minute: u64) -> String {
    format!("{:02}:{:02}", minute / 60 % 24, minute % 60)
}
