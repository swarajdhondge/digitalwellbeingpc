//! The system side of the move from the light version to the full version (data-format 6.7): which folder of the
//! light version belongs to the person who asks.
//!
//! The service runs as SYSTEM and can read every folder of the PC. So the folder is never named by the caller: it comes from the
//! verified account (its profile folder in the registry), and every path that is read from it must really lie inside that
//! profile. A person who makes the folder `Pulse3` a link (a junction or a symbolic link) to the folder of another person would
//! otherwise make the service copy the other person's history into their own file.

use pulse_store::{DB_NAME, KEY_BAK_NAME, KEY_NAME};
use std::path::{Path, PathBuf};

/// The data folder of the light version inside a profile folder (`%LocalAppData%\Pulse3`).
pub fn light_folder_in(profile: &Path) -> PathBuf {
    profile.join("AppData").join("Local").join("Pulse3")
}

/// `dir`, with every link resolved, when it and the three files that the move reads lie inside `profile`. Else the reason.
pub fn confine(profile: &Path, dir: &Path) -> Result<PathBuf, String> {
    let root = std::fs::canonicalize(profile).map_err(|e| format!("the profile folder {} cannot be resolved: {e}", profile.display()))?;
    let real = std::fs::canonicalize(dir).map_err(|e| format!("the folder {} cannot be resolved: {e}", dir.display()))?;
    if !real.starts_with(&root) {
        return Err(format!("the folder {} is a link to {}, outside the profile of this person", dir.display(), real.display()));
    }
    for name in [DB_NAME, KEY_NAME, KEY_BAK_NAME] {
        let file = real.join(name);
        if !file.exists() {
            continue;
        }
        let target = std::fs::canonicalize(&file).map_err(|e| format!("{} cannot be resolved: {e}", file.display()))?;
        if !target.starts_with(&root) {
            return Err(format!("{} is a link to {}, outside the profile of this person", file.display(), target.display()));
        }
    }
    Ok(real)
}

/// The light folder of the person with the system id `sys_id` (a Windows SID text), when it holds a data file. `Ok(None)`: the
/// person has no such folder. `Err`: it exists but cannot be trusted or read (the reason is for the log).
pub fn light_folder_of(sys_id: &str) -> Result<Option<PathBuf>, String> {
    #[cfg(windows)]
    {
        let Some(profile) = crate::os::install_win::profile_dir(sys_id).map_err(|e| format!("the profile of {sys_id} cannot be read: {e}"))? else {
            return Ok(None);
        };
        let dir = light_folder_in(&profile);
        if !dir.join(DB_NAME).is_file() {
            return Ok(None);
        }
        confine(&profile, &dir).map(Some)
    }
    #[cfg(not(windows))]
    {
        let _ = sys_id;
        Ok(None)
    }
}

/// Two tokens are the same text. The time does not depend on where they differ.
pub fn tokens_equal(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Check the token that a call presents against the one that the elevated install of the move left (admin-only, in the registry), and
/// spend it: the value is deleted when it matches, so a token works once. `Ok(false)`: there is no token or it is another one.
pub fn spend_move_token(presented: &str) -> Result<bool, String> {
    if presented.len() < 32 {
        return Ok(false);
    }
    #[cfg(windows)]
    {
        crate::os::install_win::spend_move_token(presented).map_err(|e| e.to_string())
    }
    #[cfg(not(windows))]
    {
        Ok(false)
    }
}

/// Remove the full install of this PC, from inside its own service (SYSTEM needs no second admin prompt). `msiexec /x` runs as its own
/// process that the removal of the service does not end (it is not a child job of the service). If the product code is not found or
/// `msiexec` does not start, the service is set to disabled and stopped instead, so that it cannot run beside the light version.
/// The answer says which way was taken.
pub fn remove_full_install() -> Result<&'static str, String> {
    #[cfg(windows)]
    {
        crate::os::install_win::remove_full_install()
    }
    #[cfg(not(windows))]
    {
        Err("the full install is removed on Windows only".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn scratch(name: &str) -> PathBuf {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tmp/light-move-tests").join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("a test folder");
        p
    }

    #[test]
    fn the_light_folder_is_under_appdata_local_pulse3() {
        let f = light_folder_in(Path::new(r"C:\Users\anna"));
        assert!(f.ends_with(Path::new("AppData").join("Local").join("Pulse3")));
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_is_a_link_to_another_profile_is_refused() {
        let root = scratch("confine");
        let (anna, ben) = (root.join("anna"), root.join("ben"));
        let own = anna.join("AppData/Local/Pulse3");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join(DB_NAME), b"x").unwrap();
        let other = ben.join("AppData/Local/Pulse3");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join(DB_NAME), b"y").unwrap();
        // Her own folder is fine.
        assert_eq!(confine(&anna, &own).unwrap(), std::fs::canonicalize(&own).unwrap());
        // A folder that is a link to Ben's folder is not.
        let linked = anna.join("AppData/Local/Linked");
        std::os::unix::fs::symlink(&other, &linked).unwrap();
        let e = confine(&anna, &linked).expect_err("a link out of the profile");
        assert!(e.contains("outside the profile"), "{e}");
        // A file inside her own folder that is a link to Ben's file is not fine either.
        std::fs::remove_file(own.join(DB_NAME)).unwrap();
        std::os::unix::fs::symlink(other.join(DB_NAME), own.join(DB_NAME)).unwrap();
        let e = confine(&anna, &own).expect_err("a file that is a link out of the profile");
        assert!(e.contains("outside the profile"), "{e}");
    }

    #[test]
    fn tokens_are_equal_only_when_the_whole_text_is() {
        assert!(tokens_equal("abc123", "abc123"));
        assert!(!tokens_equal("abc123", "abc124"));
        assert!(!tokens_equal("abc123", "abc12"));
        assert!(!tokens_equal("", "a"));
        assert_eq!(spend_move_token("short"), Ok(false), "a short text is never a token");
    }

    #[test]
    fn a_system_that_has_no_such_profile_gives_none() {
        assert_eq!(light_folder_of("S-1-5-21-0-0-0-1").unwrap_or(None), None);
    }
}
