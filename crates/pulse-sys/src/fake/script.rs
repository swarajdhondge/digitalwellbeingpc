//! The script of the fake system part: plain text, one step per line.
//!
//! ```text
//! # a comment; empty lines are fine
//! at <mono ms> wall <utc ms> off <minutes> front <app id> "<display name>" [fullscreen]
//! at <mono ms> wall <utc ms> off <minutes> front none
//! at <mono ms> wall <utc ms> off <minutes> input
//! at <mono ms> wall <utc ms> off <minutes> session locked|unlocked|sleep|wake|signout|timezone|remote_on|remote_off
//! at <mono ms> wall <utc ms> off <minutes> clockjump <new wall utc ms>
//! at <mono ms> wall <utc ms> off <minutes> sound <level 0..1> <playing 0|1> <device kind> [app ids]
//! at <mono ms> wall <utc ms> off <minutes> alertclick <alert id> <alert kind> <click target>
//! at <mono ms> wall <utc ms> off <minutes> error <item name> "<text>"
//! ```
//!
//! `wall` and `off` are the wall clock at that step. The `at` times never go down from line to line.
//! On a `clockjump` line, `wall` is the wall clock just before the jump and the argument is the clock after it.
//! There is no line for an idle notice: the fake makes it from `input` lines and the registered thresholds.

use crate::caps::SysItem;
use crate::types::{FrontApp, SessionKind, SoundSample};
use pulse_types::model::{AlertKind, AppKey, ClickTarget, DeviceKind};

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Front(FrontApp),
    Input,
    Session(SessionKind),
    /// The new wall clock in UTC milliseconds.
    ClockJump(i64),
    /// The system's focus mode went on or off (`osfocus on` or `osfocus off`).
    OsFocus(bool),
    Sound(SoundSample),
    AlertClick { id: String, kind: AlertKind, click: ClickTarget },
    Error { item: SysItem, text: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// The line number in the script text, from 1.
    pub line: usize,
    pub mono_ms: u64,
    pub wall_utc_ms: i64,
    pub off_min: i32,
    pub action: Action,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "script line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ParseError {}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Script {
    pub steps: Vec<Step>,
}

/// Split a line in words. A word in double quotes may hold spaces; `\"` and `\\` work inside quotes.
fn tokens(line: &str) -> Result<Vec<(String, bool)>, String> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else if c == '"' {
            chars.next();
            let mut word = String::new();
            loop {
                match chars.next() {
                    None => return Err("a quote was opened and never closed".to_string()),
                    Some('"') => break,
                    Some('\\') => match chars.next() {
                        Some(e @ ('"' | '\\')) => word.push(e),
                        _ => return Err("after a backslash in quotes, expected a quote or a backslash".to_string()),
                    },
                    Some(other) => word.push(other),
                }
            }
            out.push((word, true));
        } else {
            let mut word = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                word.push(c);
                chars.next();
            }
            out.push((word, false));
        }
    }
    Ok(out)
}

struct Cursor {
    words: Vec<(String, bool)>,
    pos: usize,
}

impl Cursor {
    fn next(&mut self, expected: &str) -> Result<String, String> {
        match self.words.get(self.pos) {
            Some((w, _)) => {
                self.pos += 1;
                Ok(w.clone())
            }
            None => Err(format!("expected {expected}, found the end of the line")),
        }
    }

    fn peek(&self) -> Option<&str> {
        self.words.get(self.pos).map(|(w, _)| w.as_str())
    }

    fn keyword(&mut self, word: &str) -> Result<(), String> {
        let got = self.next(&format!("`{word}`"))?;
        if got == word { Ok(()) } else { Err(format!("expected `{word}`, found `{got}`")) }
    }

    fn number<T: std::str::FromStr>(&mut self, what: &str) -> Result<T, String> {
        let got = self.next(what)?;
        got.parse::<T>().map_err(|_| format!("expected {what}, found `{got}`"))
    }

    fn end(&self) -> Result<(), String> {
        match self.words.get(self.pos) {
            None => Ok(()),
            Some((w, _)) => Err(format!("expected the end of the line, found `{w}`")),
        }
    }
}

fn parse_line(line_no: usize, text: &str) -> Result<Step, String> {
    let words = tokens(text)?;
    let mut c = Cursor { words, pos: 0 };
    c.keyword("at")?;
    let mono_ms: u64 = c.number("a monotonic time in milliseconds")?;
    c.keyword("wall")?;
    let wall_utc_ms: i64 = c.number("a wall clock time in UTC milliseconds")?;
    c.keyword("off")?;
    let off_min: i32 = c.number("an offset in minutes")?;
    let verb = c.next("a step name (front, input, session, osfocus, clockjump, sound, alertclick, error)")?;
    let action = match verb.as_str() {
        "front" => {
            let app = c.next("an app id or `none`")?;
            if app == "none" {
                c.end()?;
                Action::Front(FrontApp::Nothing)
            } else {
                let app = AppKey::new(&app).map_err(|e| format!("bad app id: {e}"))?;
                let name = c.next("a display name in quotes")?;
                let mut fullscreen = false;
                if c.peek() == Some("fullscreen") {
                    c.pos += 1;
                    fullscreen = true;
                }
                c.end()?;
                Action::Front(FrontApp::App { app, name, fullscreen, path: None })
            }
        }
        "input" => {
            c.end()?;
            Action::Input
        }
        "session" => {
            let what = c.next("a session event name")?;
            let kind = match what.as_str() {
                "locked" => SessionKind::Locked,
                "unlocked" => SessionKind::Unlocked,
                "sleep" => SessionKind::GoingToSleep,
                "wake" => SessionKind::WokeUp,
                "signout" => SessionKind::SigningOut,
                "timezone" => SessionKind::TimeZoneChanged,
                "remote_on" => SessionKind::RemoteConnected,
                "remote_off" => SessionKind::RemoteDisconnected,
                other => {
                    return Err(format!(
                        "expected locked, unlocked, sleep, wake, signout, timezone, remote_on or remote_off, found `{other}`"
                    ));
                }
            };
            c.end()?;
            Action::Session(kind)
        }
        "osfocus" => {
            let word = c.next("`on` or `off`")?;
            let active = match word.as_str() {
                "on" => true,
                "off" => false,
                other => return Err(format!("expected on or off, found `{other}`")),
            };
            c.end()?;
            Action::OsFocus(active)
        }
        "clockjump" => {
            let new_wall: i64 = c.number("the new wall clock in UTC milliseconds")?;
            c.end()?;
            Action::ClockJump(new_wall)
        }
        "sound" => {
            let level: f64 = c.number("a level from 0 to 1")?;
            if !(0.0..=1.0).contains(&level) {
                return Err(format!("expected a level from 0 to 1, found `{level}`"));
            }
            let playing = match c.next("playing 0 or 1")?.as_str() {
                "0" => false,
                "1" => true,
                other => return Err(format!("expected playing 0 or 1, found `{other}`")),
            };
            let kind_word = c.next("a device kind")?;
            let device_kind = DeviceKind::ALL
                .iter()
                .copied()
                .find(|k| k.wire_name() == kind_word)
                .ok_or_else(|| {
                    let names: Vec<_> = DeviceKind::ALL.iter().map(|k| k.wire_name()).collect();
                    format!("expected a device kind ({}), found `{kind_word}`", names.join(", "))
                })?;
            let mut playing_apps = Vec::new();
            while c.peek().is_some() {
                let a = c.next("an app id")?;
                playing_apps.push(AppKey::new(&a).map_err(|e| format!("bad app id: {e}"))?);
            }
            Action::Sound(SoundSample {
                level,
                playing,
                device_name: format!("fake {kind_word}"),
                device_kind,
                playing_apps,
            })
        }
        "alertclick" => {
            let id = c.next("an alert id")?;
            let kind_word = c.next("an alert kind")?;
            let kind = AlertKind::ALL.iter().copied().find(|k| k.wire_name() == kind_word).ok_or_else(|| {
                let names: Vec<_> = AlertKind::ALL.iter().map(|k| k.wire_name()).collect();
                format!("expected an alert kind ({}), found `{kind_word}`", names.join(", "))
            })?;
            let click_word = c.next("a click target")?;
            let click = ClickTarget::ALL.iter().copied().find(|k| k.wire_name() == click_word).ok_or_else(|| {
                let names: Vec<_> = ClickTarget::ALL.iter().map(|k| k.wire_name()).collect();
                format!("expected a click target ({}), found `{click_word}`", names.join(", "))
            })?;
            c.end()?;
            Action::AlertClick { id, kind, click }
        }
        "error" => {
            let item_word = c.next("an item name")?;
            let item = SysItem::from_name(&item_word)
                .ok_or_else(|| format!("expected an item name such as `front_app_events`, found `{item_word}`"))?;
            let text = c.next("the error text in quotes")?;
            c.end()?;
            Action::Error { item, text }
        }
        other => {
            return Err(format!(
                "expected a step name (front, input, session, osfocus, clockjump, sound, alertclick, error), found `{other}`"
            ));
        }
    };
    Ok(Step { line: line_no, mono_ms, wall_utc_ms, off_min, action })
}

impl Script {
    pub fn parse(text: &str) -> Result<Script, ParseError> {
        let mut steps: Vec<Step> = Vec::new();
        for (i, raw) in text.lines().enumerate() {
            let line_no = i + 1;
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let step = parse_line(line_no, trimmed).map_err(|message| ParseError { line: line_no, message })?;
            if let Some(prev) = steps.last() {
                if step.mono_ms < prev.mono_ms {
                    return Err(ParseError {
                        line: line_no,
                        message: format!(
                            "the time {} is before the time {} of line {}; times must not go down",
                            step.mono_ms, prev.mono_ms, prev.line
                        ),
                    });
                }
            }
            steps.push(step);
        }
        Ok(Script { steps })
    }
}
