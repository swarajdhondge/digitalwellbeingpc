//! (The service uses `uid:name` as the id of a macOS user, `spec/system-part.md` "macOS names"; this reader is not used for it.)
//! The stable id of a macOS user is the GeneratedUID. A uid
//! can be given to a new user later, who would then get the data of the old one.
//!
//! This module reads the GeneratedUID text from the output of `dscl`. It runs `dscl` (a program that every Mac has) and
//! does not link the OpenDirectory framework. The service holds the user's identity; the service side still uses the uid
//! and the user name for macOS (`crates/pulse-service/src/os/unix.rs`) and takes this function in a later card.

use std::process::Command;

/// The GeneratedUID from `dscl. -read /Users/<name> GeneratedUID` (`GeneratedUID: A1B2...`). A UUID text, or `None`.
pub fn parse_generated_uid(dscl_output: &str) -> Option<String> {
    let text = dscl_output.lines().find_map(|l| l.strip_prefix("GeneratedUID:"))?.trim();
    let ok = text.len() == 36
        && text.char_indices().all(|(i, c)| if matches!(i, 8 | 13 | 18 | 23) { c == '-' } else { c.is_ascii_hexdigit() });
    ok.then(|| text.to_string())
}

/// The first user name in the output of `dscl. -search /Users UniqueID <uid>` (`name<TAB>UniqueID = (501)`).
pub fn parse_user_name(dscl_output: &str) -> Option<String> {
    let line = dscl_output.lines().find(|l| l.contains("UniqueID"))?;
    let name = line.split_whitespace().next()?;
    (name != "UniqueID").then(|| name.to_string())
}

/// The GeneratedUID of the user with this uid.
pub fn generated_uid(uid: u32) -> Result<String, String> {
    let run = |args: &[&str]| -> Result<String, String> {
        let out = Command::new("/usr/bin/dscl").args(args).output().map_err(|e| format!("dscl could not run: {e}"))?;
        if !out.status.success() {
            return Err(format!("dscl {} failed: {}", args.join(" "), out.status));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let search = run(&[".", "-search", "/Users", "UniqueID", &uid.to_string()])?;
    let name = parse_user_name(&search).ok_or_else(|| format!("no user has the uid {uid}"))?;
    let read = run(&[".", "-read", &format!("/Users/{name}"), "GeneratedUID"])?;
    parse_generated_uid(&read).ok_or_else(|| format!("the user {name} has no GeneratedUID"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_generated_uid_is_read_from_the_dscl_line() {
        assert_eq!(
            parse_generated_uid("GeneratedUID: A1B2C3D4-0000-1111-2222-ABCDEF012345\n").as_deref(),
            Some("A1B2C3D4-0000-1111-2222-ABCDEF012345")
        );
        assert_eq!(parse_generated_uid("GeneratedUID: not-a-uuid"), None);
        assert_eq!(parse_generated_uid("No such key: GeneratedUID"), None);
    }

    #[test]
    fn the_user_name_is_the_first_word_of_the_search_line() {
        assert_eq!(parse_user_name("admin\t\t\tUniqueID = (\n\t501\n)\n").as_deref(), Some("admin"));
        assert_eq!(parse_user_name(""), None);
    }
}
