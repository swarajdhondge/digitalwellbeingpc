//! Compare an answer of the service with an example of the spec.
//!
//! The rule: every field must be equal, with these allowances, each named by the test that uses it:
//! - `ignore`: a path that is not compared (the test says why).
//! - A random id (the user, an alert, a confirm request) is compared by its shape, and the real value is learned: the same
//!   example id must always stand for the same real id.
//! - `subset`: an array of the example may be shorter than the answer; each entry of the example is compared with the
//!   entry of the answer that has the same value in the named key.
//! - A number with a decimal point may differ by 0.05 (the text of the spec shows it rounded), as in the reports test.

use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default)]
pub struct Learned {
    /// The id of the example -> the real id.
    pub ids: BTreeMap<String, String>,
}

pub struct Rules<'a> {
    pub ignore: &'a [&'a str],
    /// (path of the array, key of an entry)
    pub subset: &'a [(&'a str, &'a str)],
}

pub const NO_RULES: Rules<'static> = Rules { ignore: &[], subset: &[] };

fn is_uuid(s: &str) -> bool {
    s.len() == 36 && s.chars().enumerate().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { c == '-' } else { c.is_ascii_hexdigit() && !c.is_ascii_uppercase() })
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// The ids of the examples that are random in the real service.
fn is_random_id(want: &str) -> bool {
    is_uuid(want) || (want.len() >= 16 && want.len() <= 20 && is_hex(want, want.len()))
}

pub fn compare(path: &str, got: &Value, want: &Value, rules: &Rules, learned: &mut Learned, out: &mut Vec<String>) {
    if rules.ignore.contains(&path) {
        return;
    }
    match (got, want) {
        (Value::Object(g), Value::Object(w)) => {
            let mut gk: Vec<&String> = g.keys().collect();
            let mut wk: Vec<&String> = w.keys().collect();
            gk.sort();
            wk.sort();
            if gk != wk {
                // A key that is ignored may be missing on one side.
                let miss: Vec<&&String> = gk.iter().filter(|k| !wk.contains(k)).collect();
                let extra: Vec<&&String> = wk.iter().filter(|k| !gk.contains(k)).collect();
                let relevant = |ks: &[&&String]| ks.iter().any(|k| !rules.ignore.contains(&format!("{path}.{k}").as_str()));
                if relevant(&miss) || relevant(&extra) {
                    out.push(format!("{path}: the fields differ: answer has {gk:?}, example has {wk:?}"));
                    return;
                }
            }
            for (k, wv) in w {
                if let Some(gv) = g.get(k) {
                    compare(&format!("{path}.{k}"), gv, wv, rules, learned, out);
                }
            }
        }
        (Value::Array(g), Value::Array(w)) => {
            let subset_key = rules.subset.iter().find(|(p, _)| *p == path).map(|(_, k)| *k);
            match subset_key {
                Some(key) => {
                    for (i, wv) in w.iter().enumerate() {
                        let id = &wv[key];
                        match g.iter().find(|gv| &gv[key] == id) {
                            Some(gv) => compare(&format!("{path}[{key}={id}]"), gv, wv, rules, learned, out),
                            None => out.push(format!("{path}: the answer has no entry with {key} = {id} (example entry {i})")),
                        }
                    }
                }
                None => {
                    if g.len() != w.len() {
                        out.push(format!("{path}: the list has {} entries, the example has {}", g.len(), w.len()));
                        return;
                    }
                    for (i, (gv, wv)) in g.iter().zip(w).enumerate() {
                        compare(&format!("{path}[]"), gv, wv, rules, learned, out);
                        let _ = i;
                    }
                }
            }
        }
        (Value::Number(g), Value::Number(w)) => {
            if g.is_f64() != w.is_f64() {
                out.push(format!("{path}: one is a whole number and the other has a decimal point ({g} / {w})"));
            } else if g.is_f64() {
                let (x, y) = (g.as_f64().unwrap_or(f64::NAN), w.as_f64().unwrap_or(f64::NAN));
                if (x - y).abs() >= 0.05 {
                    out.push(format!("{path}: {x} against {y}"));
                }
            } else if g != w {
                out.push(format!("{path}: {g} against {w}"));
            }
        }
        (Value::String(g), Value::String(w)) if is_random_id(w) => {
            let shape_ok = if is_uuid(w) { is_uuid(g) } else { is_hex(g, w.len()) };
            if !shape_ok {
                out.push(format!("{path}: `{g}` is not a random id like `{w}`"));
                return;
            }
            match learned.ids.get(w) {
                Some(real) if real != g => out.push(format!("{path}: the id `{w}` was `{real}` before, now `{g}`")),
                Some(_) => {}
                None => {
                    learned.ids.insert(w.clone(), g.clone());
                }
            }
        }
        _ => {
            if got != want {
                out.push(format!("{path}: {got} against {want}"));
            }
        }
    }
}

/// Compare and return the problems.
pub fn problems(got: &Value, want: &Value, rules: &Rules, learned: &mut Learned) -> Vec<String> {
    let mut out = Vec::new();
    compare("$", got, want, rules, learned, &mut out);
    out
}
