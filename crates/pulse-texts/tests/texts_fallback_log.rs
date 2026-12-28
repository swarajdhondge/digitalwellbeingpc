//! The fallback to English writes one log line with the key only. A test file of its own: the logger of a
//! process is set once.

use std::sync::Mutex;

static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn sink(line: &str) {
    LINES.lock().expect("lock").push(line.to_string());
}

#[test]
fn texts_fallback_writes_one_log_line_with_the_key_only() {
    pulse_texts::set_logger(sink);
    let de = pulse_texts::language("de").expect("de");
    // A key that English lacks gives the key and one line; asked again, no second line.
    assert_eq!(pulse_texts::get_in(de, "Nope_Key"), "Nope_Key");
    assert_eq!(pulse_texts::get_in(de, "Nope_Key"), "Nope_Key");
    // A key that a real language has gives its text and no line.
    assert_eq!(pulse_texts::get_in(de, "Common_Today"), "Heute");
    let lines = LINES.lock().expect("lock").clone();
    assert_eq!(lines, vec!["text missing: key Nope_Key in de".to_string()]);
}
