//! The `peer` proof of `helper.hello` (door C, system mode on macOS and Linux).
//!
//! In system mode on macOS and Linux a LaunchDaemon or a system service cannot start a process in a desktop session. The
//! system (launchd or systemd) starts the helper there, and the service looks at the program on the other end of the
//! socket. The user id alone is never enough (wrong way): a program that a user copied to a folder that the user
//! may write runs with the right user id, and must be refused. an earlier step proved the three checks on macOS (`M6` to `M9`).
//!
//! What this file checks:
//! 1. the user of the connection is not root, and is the owner of the session (Linux: the session number that the helper
//!    reports is the uid; macOS: the user in front, the owner of `/dev/console`);
//! 2. the program of the process, as the system tells it (`/proc/<pid>/exe` or `proc_pidpath`), sits inside the program folder
//!    of Pulse;
//! 3. the program file and the program folder belong to root and nobody else may write them.
//!
//! 4. macOS only (probe `M9`): the code signature of the peer, found from its audit token and checked with
//!    `SecCodeCheckValidity` against `helper_requirement`. With no real signature the requirement holds only the
//!    signing identifier, and an ad-hoc signature satisfies it; the path checks above still refuse a copy outside the folder.

use crate::os::Identity;
use std::path::PathBuf;

/// The check of the program on the other end of a socket. The brain holds one; a test puts its own in place.
pub trait PeerCheck: Send {
    /// `Ok` when the connection may be a helper of the session `session_id`. `Err` is the reason word for `not_allowed`.
    fn check(&self, who: &Identity, session_id: &str) -> Result<(), &'static str>;
}

/// The check of the program folder, as the earlier check did it.
#[cfg(unix)]
pub struct ProgramFolderCheck {
    program_dir: PathBuf,
    /// A development build may skip the rule "owned by root" (a test setup makes the folder as an ordinary user). A release
    /// build ignores this: the field is read only where `debug_assertions` is on.
    any_owner: bool,
    /// macOS: the code requirement that the program of the peer must satisfy.
    #[cfg(target_os = "macos")]
    requirement: String,
}

#[cfg(unix)]
impl ProgramFolderCheck {
    /// The check of a service that runs as root: the helper must sit in `program_dir`, root-owned.
    pub fn new(program_dir: PathBuf) -> ProgramFolderCheck {
        ProgramFolderCheck {
            program_dir,
            any_owner: false,
            #[cfg(target_os = "macos")]
            requirement: helper_requirement(option_env!("PULSE_TEAM_ID")),
        }
    }

    /// A development build only: do not ask that the program folder belongs to root. A release build still asks.
    pub fn any_owner_in_development(mut self) -> ProgramFolderCheck {
        self.any_owner = true;
        self
    }

    /// macOS: use another code requirement (a test setup signs a helper with its own identifier).
    #[cfg(target_os = "macos")]
    pub fn with_requirement(mut self, requirement: &str) -> ProgramFolderCheck {
        self.requirement = requirement.to_string();
        self
    }

    fn root_only(&self, path: &std::path::Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        let Ok(m) = std::fs::metadata(path) else { return false };
        // Nobody but the owner may write it (group and other write bits are clear).
        let closed = m.mode() & 0o022 == 0;
        let owner_ok = m.uid() == 0 || (cfg!(debug_assertions) && self.any_owner);
        closed && owner_ok
    }
}

/// The user id in the `sys_id` of an identity (`501:anna` gives 501).
#[cfg(unix)]
fn uid_of(who: &Identity) -> Option<u32> {
    who.sys_id.split(':').next().and_then(|n| n.parse().ok())
}

#[cfg(unix)]
impl PeerCheck for ProgramFolderCheck {
    fn check(&self, who: &Identity, session_id: &str) -> Result<(), &'static str> {
        let Some(uid) = uid_of(who) else { return Err("peer_uid") };
        if uid == 0 {
            return Err("peer_is_root");
        }
        // The owner of the session.
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::MetadataExt;
            let console = std::fs::metadata("/dev/console").map(|m| m.uid()).map_err(|_| "peer_console")?;
            if console != uid {
                return Err("peer_not_session_owner");
            }
        }
        if session_id != uid.to_string() {
            return Err("peer_not_session_owner");
        }
        let Some(pid) = who.pid else { return Err("peer_pid_unknown") };
        let Some(exe) = crate::os::exe_of_pid(pid) else { return Err("peer_program_unknown") };
        let (Ok(exe), Ok(dir)) = (std::fs::canonicalize(&exe), std::fs::canonicalize(&self.program_dir)) else {
            return Err("peer_program_unknown");
        };
        if !exe.starts_with(&dir) {
            return Err("peer_program_outside");
        }
        if !self.root_only(&exe) || !self.root_only(&dir) || !exe.parent().is_some_and(|p| self.root_only(p)) {
            return Err("peer_program_not_closed");
        }
        #[cfg(target_os = "macos")]
        {
            let Some(token) = who.audit_token else { return Err("peer_token_unknown") };
            if let Err(why) = crate::os::mac_sig::check_code(&token, &self.requirement) {
                eprintln!("pulse-service: the helper's code signature was refused: {why}");
                return Err("peer_signature");
            }
        }
        Ok(())
    }
}

/// The signing identifier of the helper program on macOS (the `-i` of `codesign`). One place for the installer and the check.
pub const HELPER_IDENTIFIER: &str = "com.digitalwellbeingpc.pulse.helper";

/// The code requirement of the helper on macOS. With a team id (build time `PULSE_TEAM_ID`) the code
/// must also come from Apple's chain with that team; with none (test-only signature) only the identifier is asked.
pub fn helper_requirement(team_id: Option<&str>) -> String {
    match team_id.filter(|t| !t.is_empty()) {
        Some(team) => format!("identifier \"{HELPER_IDENTIFIER}\" and anchor apple generic and certificate leaf[subject.OU] = \"{team}\""),
        None => format!("identifier \"{HELPER_IDENTIFIER}\""),
    }
}

/// What a system mode service on a system that has no `peer` proof does: it refuses every `peer` hello.
pub struct NoPeerProof;

impl PeerCheck for NoPeerProof {
    fn check(&self, _who: &Identity, _session_id: &str) -> Result<(), &'static str> {
        Err("peer_proof_not_available")
    }
}

/// The program folder of the service: the folder of its own program file.
pub fn own_program_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from))
}

#[cfg(test)]
mod tests {
    use super::helper_requirement;

    #[test]
    fn the_requirement_asks_for_the_team_only_when_there_is_one() {
        assert_eq!(helper_requirement(None), "identifier \"com.digitalwellbeingpc.pulse.helper\"");
        assert_eq!(helper_requirement(Some("")), "identifier \"com.digitalwellbeingpc.pulse.helper\"");
        assert_eq!(
            helper_requirement(Some("ABCDE12345")),
            "identifier \"com.digitalwellbeingpc.pulse.helper\" and anchor apple generic and certificate leaf[subject.OU] = \"ABCDE12345\""
        );
    }
}
