//! A start that fails (a full disk above all): the reason goes to the log, and the person is told in plain words.
//!
//! Why: the service program has no console (a window program in a release build, started with its output closed), so a start
//! that only ended with an error left no trace: no log line, no event, no notice (Windows Sandbox run of plan path h, 2026-12-25).
//! `start` writes the reason through `log_start_failure`; `main` shows `person_words` through `tell_person`.

use crate::log::Logger;
use crate::StartError;
use pulse_texts::{format_in, get_in, Language};
use std::path::Path;

use pulse_store::free_bytes;

/// The text of the free space for a log line.
fn free_text(dir: &Path) -> String {
    match free_bytes(dir) {
        Some(n) => format!("{n} bytes free"),
        None => "free space unknown".to_string(),
    }
}

/// Write the reason of a failed start to the log of the data folder. A second service of the same user and a door of another
/// account are not faults of this start (the first one logs its own line, the second one changed nothing).
pub fn log_start_failure(data_dir: &Path, e: &StartError, stamp: crate::log::Stamper) {
    if matches!(e, StartError::AlreadyRunning(_) | StartError::OtherAccount) {
        return;
    }
    let log = Logger::open(data_dir, stamp);
    if e.is_disk_full(data_dir) {
        log.error(&format!("the service could not start, the disk is full ({}): {e}", free_text(data_dir)), None);
    } else {
        log.error(&format!("the service could not start: {e}"), None);
    }
}

/// The title and the words for the person, in `lang`. The free space is told in MB, as the person sees it in the tools of the PC.
pub fn person_words(e: &StartError, data_dir: &Path, lang: &Language) -> (String, String) {
    let title = get_in(lang, "Start_Failed_Title");
    let body = if e.is_disk_full(data_dir) {
        match free_bytes(data_dir) {
            Some(n) => format_in(lang, "Start_DiskFull_Body", &[&(n / (1024 * 1024)).to_string()]),
            None => get_in(lang, "Start_DiskFull_BodyUnknown"),
        }
    } else {
        format_in(lang, "Start_Failed_Body", &[&e.to_string()])
    };
    (title, body)
}

/// Tell the person that Pulse did not start. Windows: a small window (the program has no console). Elsewhere the error output
/// already reaches the terminal that started the program, and the helper is not running yet to show a notice.
pub fn tell_person(e: &StartError, data_dir: &Path) {
    if matches!(e, StartError::AlreadyRunning(_) | StartError::OtherAccount) {
        return;
    }
    #[cfg(windows)]
    {
        let lang = pulse_texts::resolve(&pulse_texts::system_language());
        let (title, body) = person_words(e, data_dir, lang);
        crate::os::uninstall_dialog_win::start_failed_notice(&title, &body, &get_in(lang, "Inst_Close"));
    }
    #[cfg(not(windows))]
    let _ = data_dir;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_bytes_of_a_real_folder_can_be_read() {
        let dir = std::env::temp_dir();
        assert!(free_bytes(&dir).is_some_and(|n| n > 0), "the free space of {} is not read", dir.display());
    }

    #[test]
    fn the_words_say_what_happened_in_every_language() {
        let dir = std::env::temp_dir();
        for tag in ["en", "de", "es", "fr", "hi", "id", "it", "ja", "ko", "pt-BR", "ru", "tr", "zh-Hans", "zh-Hant"] {
            let lang = pulse_texts::resolve(tag);
            let (title, body) = person_words(&StartError::DiskFull("x".into()), &dir, lang);
            assert!(!title.is_empty() && !body.contains("{0}") && body != "Start_DiskFull_Body", "{tag}: {body}");
            let (_, other) = person_words(&StartError::Other("boom".into()), &dir, lang);
            assert!(other.contains("boom"), "{tag}: {other}");
        }
    }
}
