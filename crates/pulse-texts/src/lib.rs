//! The words of Pulse 3, in English and in the 13 languages of 2.x. One set of files, `texts/<tag>.json`,
//! for every face: the command line, the service (alert and tray words) and the helper. The files are inside the
//! program, so a program never reads a text file at run time and a text file cannot be missing.
//!
//! A text is found by its key (the 2.x keys of `Strings.resx`, plus the new keys of Pulse 3). A key that a language
//! lacks gives the English text and writes one log line (the key only) through the logger that the program set with
//! [`set_logger`]; a key that English lacks gives the key itself, as `Loc.Get` of 2.x does. The tests fail on any key
//! that a language lacks and that is not on `texts/untranslated.txt`, so the fallback is a safety net and never a
//! way to hide a missing translation.

mod pattern;
mod system;

pub use pattern::Parts;
pub use system::system_language;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::sync::{Mutex, OnceLock};

/// The 14 languages: English and the 13 translations of 2.x. The tags are the 2.x tags.
pub const LANGUAGES: [&str; 14] = ["en", "de", "es", "fr", "hi", "id", "it", "ja", "ko", "pt-BR", "ru", "tr", "zh-Hans", "zh-Hant"];

const FILES: [&str; 14] = [
    include_str!("../../../texts/en.json"),
    include_str!("../../../texts/de.json"),
    include_str!("../../../texts/es.json"),
    include_str!("../../../texts/fr.json"),
    include_str!("../../../texts/hi.json"),
    include_str!("../../../texts/id.json"),
    include_str!("../../../texts/it.json"),
    include_str!("../../../texts/ja.json"),
    include_str!("../../../texts/ko.json"),
    include_str!("../../../texts/pt-BR.json"),
    include_str!("../../../texts/ru.json"),
    include_str!("../../../texts/tr.json"),
    include_str!("../../../texts/zh-Hans.json"),
    include_str!("../../../texts/zh-Hant.json"),
];

/// The texts of one language.
pub struct Language {
    tag: &'static str,
    map: BTreeMap<String, String>,
}

impl Language {
    pub fn tag(&self) -> &'static str {
        self.tag
    }

    /// The text of a key in this language only (`None` when the language lacks it).
    pub fn lookup(&self, key: &str) -> Option<&str> {
        self.map.get(key).map(String::as_str)
    }

    /// Every key of this language.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.map.keys().map(String::as_str)
    }
}

static LOADED: OnceLock<Vec<Language>> = OnceLock::new();

fn all() -> &'static [Language] {
    LOADED.get_or_init(|| {
        LANGUAGES
            .iter()
            .zip(FILES)
            .map(|(tag, body)| {
                // The files are checked by the tests; a file that does not parse is a fault of the build.
                let map: BTreeMap<String, String> = serde_json::from_str(body).unwrap_or_else(|e| panic!("texts/{tag}.json is not valid: {e}"));
                Language { tag, map }
            })
            .collect()
    })
}

/// The texts of a language tag that is one of [`LANGUAGES`] (exactly). Use [`resolve`] for a tag from a setting.
pub fn language(tag: &str) -> Option<&'static Language> {
    all().iter().find(|l| l.tag == tag)
}

fn english() -> &'static Language {
    &all()[0]
}

/// The language that serves a tag of the setting or of the system. This follows the resource fallback of.NET that
/// 2.x used: an exact tag first, then the tag without its last part (`de-AT` gives `de`), and for Chinese the script
/// (`zh-CN` and `zh-SG` give `zh-Hans`; `zh-TW`, `zh-HK` and `zh-MO` give `zh-Hant`). A tag with no match, and an
/// empty tag, give English (the caller of an empty tag asks the system first).
pub fn resolve(tag: &str) -> &'static Language {
    let tag = tag.trim().replace('_', "-");
    let lower = tag.to_ascii_lowercase();
    let mut parts: Vec<&str> = lower.split('-').collect();
    if parts.first() == Some(&"zh") {
        let hant = parts.iter().any(|p| matches!(*p, "hant" | "tw" | "hk" | "mo"));
        return language(if hant { "zh-Hant" } else { "zh-Hans" }).unwrap_or_else(english);
    }
    while !parts.is_empty() {
        let candidate = parts.join("-");
        if let Some(l) = all().iter().find(|l| l.tag.eq_ignore_ascii_case(&candidate)) {
            return l;
        }
        parts.pop();
    }
    english()
}

type Logger = fn(&str);

static LOGGER: OnceLock<Logger> = OnceLock::new();
static LOGGED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// The program says where the one line of a missing text goes. Set once; a second call changes nothing.
pub fn set_logger(logger: Logger) {
    let _ = LOGGER.set(logger);
}

fn log_missing(tag: &str, key: &str) {
    let Some(logger) = LOGGER.get() else { return };
    // One line for each language and key in the life of the program. The line holds the key only.
    let first = LOGGED.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get_or_insert_with(HashSet::new).insert(format!("{tag}\u{0}{key}"));
    if first {
        logger(&format!("text missing: key {key} in {tag}"));
    }
}

/// The text of a key in a language, with the fallbacks said above.
pub fn get_in(language: &Language, key: &str) -> String {
    if let Some(t) = language.lookup(key) {
        return t.to_string();
    }
    if let Some(t) = english().lookup(key) {
        if language.tag != "en" {
            log_missing(language.tag, key);
        }
        return t.to_string();
    }
    log_missing(language.tag, key);
    key.to_string()
}

/// A text with `{0}`, `{1}` filled in, as `Loc.Format` of 2.x does.
pub fn format_in(language: &Language, key: &str, args: &[&str]) -> String {
    let mut out = get_in(language, key);
    for (i, a) in args.iter().enumerate() {
        out = out.replace(&format!("{{{i}}}"), a);
    }
    out
}

thread_local! {
    static CURRENT: RefCell<&'static Language> = RefCell::new(english());
}

/// The language of this thread (English until a program sets it). A thread, not the process, so that two faces of one
/// process (and two tests) never change each other's words.
pub fn set_current(tag: &str) {
    CURRENT.with(|c| *c.borrow_mut() = resolve(tag));
}

pub fn current() -> &'static Language {
    CURRENT.with(|c| *c.borrow())
}

/// The text of a key in the language of this thread.
pub fn get(key: &str) -> String {
    get_in(current(), key)
}

/// The text of a key with its slots filled in, in the language of this thread.
pub fn format(key: &str, args: &[&str]) -> String {
    format_in(current(), key, args)
}

impl Language {
    /// The names of the 12 months in this language (`Format_MonthNames`, the forms that follow a day).
    fn names(&self, key: &str, count: usize) -> Vec<String> {
        let text = get_in(self, key);
        let names: Vec<String> = text.split('|').map(str::to_string).collect();
        if names.len() == count { names } else { english_names(key, count) }
    }
}

fn english_names(key: &str, count: usize) -> Vec<String> {
    english().lookup(key).map(|t| t.split('|').map(str::to_string).collect()).filter(|v: &Vec<String>| v.len() == count).unwrap_or_default()
}

impl Language {
    /// The long date of the language: "Monday, December 14, 2026" in English (`D` of.NET).
    pub fn long_date(&self, d: &Parts) -> String {
        pattern::apply(self, &get_in(self, "Format_LongDate"), d)
    }

    /// The month and the day: "December 14" (`MonthDayPattern` of.NET).
    pub fn month_day(&self, d: &Parts) -> String {
        pattern::apply(self, &get_in(self, "Format_MonthDay"), d)
    }

    /// The short weekday name: "Mon" (`ddd` of.NET).
    pub fn short_weekday(&self, d: &Parts) -> String {
        pattern::apply(self, "ddd", d)
    }

    /// The time of day only (`t` of.NET): "3:45 PM".
    pub fn short_time(&self, d: &Parts) -> String {
        pattern::apply(self, &get_in(self, "Format_ShortTime"), d)
    }

    /// The short date and the time (`g` of.NET): "12/13/2026 3:45 PM".
    pub fn short_date_time(&self, d: &Parts) -> String {
        let pattern = format!("{} {}", get_in(self, "Format_ShortDate"), get_in(self, "Format_ShortTime"));
        pattern::apply(self, &pattern, d)
    }
}
