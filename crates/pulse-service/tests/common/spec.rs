//! The examples of `spec/door.md`, read from the file (the same format that `pulse-types/tests/door_examples.rs` reads).

use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Example {
    pub name: String,
    pub kind: String,
    pub json: Value,
    pub line: usize,
}

pub struct Spec {
    pub examples: Vec<Example>,
}

pub fn spec_path() -> PathBuf {
    super::repo_dir().join("spec").join("door.md")
}

impl Spec {
    pub fn read() -> Spec {
        let path = spec_path();
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        let lines: Vec<&str> = text.lines().collect();
        let mut examples = Vec::new();
        let mut i = 0;
        while i < lines.len() {
            if let Some(rest) = lines[i].strip_prefix("Example: ") {
                let words: Vec<&str> = rest.split_whitespace().collect();
                if words.len() == 2 && lines.get(i + 1).map(|l| l.trim_end()) == Some("```json") {
                    let start = i + 2;
                    let mut end = start;
                    while end < lines.len() && lines[end].trim_end() != "```" {
                        end += 1;
                    }
                    let body = lines[start..end].join("\n");
                    let json: Value = serde_json::from_str(&body).unwrap_or_else(|e| panic!("line {}: bad JSON: {e}", i + 1));
                    examples.push(Example { name: words[0].to_string(), kind: words[1].to_string(), json, line: i + 1 });
                    i = end;
                }
            }
            i += 1;
        }
        Spec { examples }
    }

    /// The one example of a name and kind.
    pub fn get(&self, name: &str, kind: &str) -> &Example {
        let found: Vec<&Example> = self.examples.iter().filter(|e| e.name == name && e.kind == kind).collect();
        assert_eq!(found.len(), 1, "the spec has {} examples for `{name}` {kind}", found.len());
        found[0]
    }

    pub fn names(&self) -> BTreeMap<String, Vec<String>> {
        let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for e in &self.examples {
            m.entry(e.name.clone()).or_default().push(e.kind.clone());
        }
        m
    }
}
