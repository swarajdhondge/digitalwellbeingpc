//! The tests of the text files (checklist rows 54 to 57 and the language rule of the card). They read
//! `texts/` and the Rust code of the repo, so a key that is used and does not exist, or exists and is not used,
//! fails here.

use pulse_texts::{LANGUAGES, Language, format_in, get_in, language, resolve};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn list(file: &str) -> Vec<String> {
    std::fs::read_to_string(root().join("texts").join(file))
        .unwrap_or_else(|e| panic!("texts/{file}: {e}"))
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| l.split('\t').next().unwrap_or("").to_string())
        .collect()
}

fn english() -> &'static Language {
    language("en").expect("en")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("dir").flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "target" && name != "tests" && name != "vendor" {
                rust_files(&path, out);
            }
        } else if name.ends_with(".rs") {
            out.push(path);
        }
    }
}

/// The text-key shaped words in the code of the programs (not the tests): `Group_Name` inside double quotes, where
/// `Group` is a group of the English file.
fn keys_in_code() -> BTreeSet<String> {
    let groups: BTreeSet<String> = english().keys().filter_map(|k| k.split('_').next()).map(str::to_string).collect();
    let mut files = Vec::new();
    rust_files(&root().join("crates"), &mut files);
    let mut found = BTreeSet::new();
    for file in files {
        let text = std::fs::read_to_string(&file).expect("read");
        for line in text.lines() {
            // A text key is passed to the words (`texts::get`, `text_for`, a `*_key` field), or it is the second word of
            // a line of a table that starts `("command", "Key")` (the help lines of the command).
            let table = line.trim_start().starts_with("(\"");
            let asks = ["texts::", "text_for", "format_in", "get_in", "_key", "pulse_texts::", "names("].iter().any(|w| line.contains(w));
            if !asks && !table {
                continue;
            }
            for (i, piece) in line.split('"').enumerate().filter(|(i, _)| i % 2 == 1) {
                if table && !asks && i != 3 {
                    continue;
                }
                if let Some((group, rest)) = piece.split_once('_') {
                    let shaped = !rest.is_empty() && piece.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                    if shaped && groups.contains(group) && group.chars().next().is_some_and(char::is_uppercase) {
                        found.insert(piece.to_string());
                    }
                }
            }
        }
    }
    // The main screen page is a face too: it asks for a text with t('Group_Name') in single quotes. The preview
    // page is not a face (its sample answers hold no key).
    if let Ok(entries) = std::fs::read_dir(root().join("crates/pulse-shell/ui/things")) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".js") || name.starts_with("preview") {
                continue;
            }
            let text = std::fs::read_to_string(entry.path()).expect("read page script");
            // A word between single quotes that has the shape Group_Name (an apostrophe in a comment starts nothing: the
            // word after it must be shaped and closed by a quote).
            let chars: Vec<char> = text.chars().collect();
            for (at, _) in chars.iter().enumerate().filter(|(_, c)| **c == '\'') {
                let word: String = chars[at + 1..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == '_').collect();
                if chars.get(at + 1 + word.chars().count()) != Some(&'\'') {
                    continue;
                }
                if let Some((group, rest)) = word.split_once('_') {
                    if !rest.is_empty() && groups.contains(group) && group.chars().next().is_some_and(char::is_uppercase) {
                        found.insert(word.clone());
                    }
                }
            }
        }
    }
    found
}

/// The slots of a text: the numbers inside `{}`, `{0:g}` gives 0.
fn slots(text: &str) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    let mut rest = text;
    while let Some(i) = rest.find('{') {
        rest = &rest[i + 1..];
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if let (false, Some('}' | ':')) = (digits.is_empty(), rest[digits.len()..].chars().next()) {
            out.insert(digits.parse().expect("number"));
        }
    }
    out
}

/// Row 54: a lookup gives English, or the key when it is missing.
#[test]
fn get_returns_english_text_and_falls_back_to_the_key() {
    assert_eq!(get_in(english(), "Common_Today"), "Today");
    assert_eq!(get_in(english(), "No_Such_Key"), "No_Such_Key");
    assert_eq!(format_in(english(), "Goal_ProgressOf", &["50", "2h 0m"]), "50% of 2h 0m goal");
}

/// Row 55: every key used in the code exists in the English file.
#[test]
fn every_key_used_in_code_exists_in_the_english_texts() {
    let missing: Vec<String> = keys_in_code().into_iter().filter(|k| english().lookup(k).is_none()).collect();
    assert!(missing.is_empty(), "keys used in code that texts/en.json lacks: {missing:?}");
}

/// Row 56: every key of the English file is used in the code, or is on `texts/unused.txt`; and a key on that list is
/// really not used (so the list cannot hide a key that is used).
#[test]
fn every_key_in_the_english_texts_is_used() {
    let used = keys_in_code();
    let unused: BTreeSet<String> = list("unused.txt").into_iter().collect();
    let free: Vec<&str> = english().keys().filter(|k| !used.contains(*k) && !unused.contains(*k)).collect();
    assert!(free.is_empty(), "keys that no code uses and that are not on texts/unused.txt: {free:?}");
    let stale: Vec<&String> = unused.iter().filter(|k| used.contains(*k) || english().lookup(k).is_none()).collect();
    assert!(stale.is_empty(), "on texts/unused.txt but used, or not a key: {stale:?}");
}

/// Row 57: a translation uses known keys and keeps the `{0}` slots of the English text.
#[test]
fn translations_use_known_keys_and_keep_placeholders() {
    for tag in LANGUAGES {
        let lang = language(tag).expect("language");
        for key in lang.keys() {
            let en = english().lookup(key).unwrap_or_else(|| panic!("{tag}: the key {key} is not in the English file"));
            let own = lang.lookup(key).expect("key");
            assert_eq!(slots(own), slots(en), "{tag}: {key} has other slots than English: {own:?}");
        }
    }
}

/// The wrong way of the card: a key that a language lacks fails, unless it is on `texts/untranslated.txt`.
#[test]
fn every_language_has_every_key_unless_it_is_on_the_untranslated_list() {
    let allowed: BTreeSet<String> = list("untranslated.txt").into_iter().collect();
    for tag in LANGUAGES {
        let lang = language(tag).expect("language");
        let lacking: Vec<&str> = english().keys().filter(|k| lang.lookup(k).is_none() && !allowed.contains(*k)).collect();
        assert!(lacking.is_empty(), "{tag} lacks keys that are not on texts/untranslated.txt: {lacking:?}");
    }
    let stale: Vec<&String> = allowed
        .iter()
        .filter(|k| english().lookup(k).is_none() || LANGUAGES.iter().all(|t| language(t).expect("language").lookup(k).is_some()))
        .collect();
    assert!(stale.is_empty(), "on texts/untranslated.txt but not missing in any language: {stale:?}");
}

/// 2.x texts are reused exactly: the files are written by the carry script from the.resx files, so the French text
/// of a key that 2.x had is the one of 2.x. A fixed sample guards against a script that changes a text.
#[test]
fn texts_of_2x_are_kept_exactly() {
    assert_eq!(language("de").expect("de").lookup("Cli_StatusNotRunning"), Some("Pulse läuft nicht, daher wird nichts aufgezeichnet."));
    assert_eq!(language("zh-Hans").expect("zh").lookup("Common_Today"), Some("今天"));
    assert_eq!(language("fr").expect("fr").lookup("Cli_StartHint"), Some("Démarrez-le avec : pulse start"));
}

/// The new keys of Pulse 3 are in all 14 languages, with the right shape.
#[test]
fn texts_of_pulse_3_are_in_all_languages_and_the_format_keys_have_their_shape() {
    for tag in LANGUAGES {
        let lang = language(tag).expect("language");
        for key in ["Cli_NotRunning", "Cli_StatusNoHelper", "Cli_Help_Mcp"] {
            assert!(lang.lookup(key).is_some_and(|t| !t.is_empty()), "{tag}: {key}");
        }
        for (key, count) in [("Format_MonthNames", 12), ("Format_DayNames", 7), ("Format_DayNamesShort", 7), ("Format_AmPm", 2)] {
            assert_eq!(lang.lookup(key).expect(key).split('|').count(), count, "{tag}: {key}");
        }
        for key in ["Format_LongDate", "Format_MonthDay", "Format_ShortDate", "Format_ShortTime"] {
            assert!(lang.lookup(key).is_some_and(|t| !t.is_empty()), "{tag}: {key}");
        }
    }
}

#[test]
fn texts_tags_follow_the_resource_fallback_of_2x() {
    for (tag, want) in [
        ("de", "de"), ("de-AT", "de"), ("de_DE", "de"), ("pt-BR", "pt-BR"), ("pt-PT", "en"), ("zh-CN", "zh-Hans"), ("zh-Hans", "zh-Hans"),
        ("zh-TW", "zh-Hant"), ("zh-HK", "zh-Hant"), ("zh-Hant-TW", "zh-Hant"), ("hi-IN", "hi"), ("", "en"), ("xx", "en"), ("en-GB", "en"),
    ] {
        assert_eq!(resolve(tag).tag(), want, "{tag}");
    }
}

#[test]
fn texts_dates_are_written_by_the_pattern_of_the_language() {
    use pulse_texts::Parts;
    // Monday, 14 December 2026, 15:45.
    let d = Parts { year: 2026, month: 12, day: 14, weekday: 1, hour: 15, minute: 45 };
    let cases = [
        ("en", "Monday, December 14, 2026", "December 14", "Mon", "3:45 PM", "12/14/2026 3:45 PM"),
        ("de", "Montag, 14. Dezember 2026", "14. Dezember", "Mo", "15:45", "14.12.2026 15:45"),
        ("zh-Hans", "2026年12月14日星期一", "12月14日", "周一", "15:45", "2026/12/14 15:45"),
        ("ja", "2026年12月14日", "12月14日", "月", "15:45", "2026/12/14 15:45"),
    ];
    for (tag, long, month_day, weekday, time, short) in cases {
        let l = language(tag).expect("language");
        assert_eq!(l.long_date(&d), long, "{tag}");
        assert_eq!(l.month_day(&d), month_day, "{tag}");
        assert_eq!(l.short_weekday(&d), weekday, "{tag}");
        assert_eq!(l.short_time(&d), time, "{tag}");
        assert_eq!(l.short_date_time(&d), short, "{tag}");
    }
}
