//! `pulse-service --family-reset <user>`: a parent who forgot the PIN of family mode asks an
//! administrator of the PC to reset it. The word works on the data file, not through the door, so the service must be stopped
//! (the file is held by one writer). It needs an administrator (an elevated token on Windows, root on macOS and Linux). It switches
//! family mode off for that user and removes the PIN, as `family.set` with `on` false does; the rules stay. The reset is written
//! in the log of the service. Then a parent sets a new PIN in Pulse.

use crate::log::Logger;
use crate::os::Identity;
use pulse_store::{OpenParams, SettingValue, Store, StoreError, DB_NAME};
use std::path::Path;

/// The settings of family mode (the same keys as `brain/family.rs`; `device.family.set_by` stays, the rules stay).
const KEYS_OFF: [(&str, i64); 4] =
    [("device.family.on", 0), ("device.family.wrong", 0), ("device.family.wait_until_ms", 0), ("device.family.last_wrong_ms", 0)];
const KEY_PIN: &str = "device.family.pin";
const KEY_ON: &str = "device.family.on";

#[derive(Debug)]
pub enum Fault {
    /// The program does not run as an administrator.
    NotAdmin,
    /// The service holds the data file.
    ServiceRuns,
    /// There is no data file in the folder.
    NoData,
    /// No person of the data file has this name.
    UnknownUser(String),
    Store(StoreError),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Done {
    /// Family mode was on: it is off now and the PIN is gone.
    Reset,
    /// Family mode was off for this user: nothing changed.
    WasOff,
}

/// Is `name` this system user? `501:anna` on macOS and Linux (the name, or the whole text), the SID or the account name on Windows.
fn is_user(sys_id: &str, name: &str) -> bool {
    if sys_id == name {
        return true;
    }
    #[cfg(windows)]
    {
        crate::os::sid_of_account(name).is_some_and(|sid| sid == sys_id)
    }
    #[cfg(not(windows))]
    {
        sys_id.split_once(':').is_some_and(|(_, n)| n == name)
    }
}

/// Reset family mode of `user`. `who` is the person who runs the word. `open_log` is called only when family mode was reset, and
/// the log gets one line; a refusal makes no log folder.
pub fn reset(data_dir: &Path, user: &str, who: &Identity, params: &OpenParams, open_log: impl FnOnce() -> Logger) -> Result<Done, Fault> {
    if !who.admin {
        return Err(Fault::NotAdmin);
    }
    // `Store::open` would make a new data file in an empty folder: never here.
    if !data_dir.join(DB_NAME).is_file() {
        return Err(Fault::NoData);
    }
    let mut store = match Store::open(data_dir, params) {
        Ok(s) => s,
        Err(StoreError::AlreadyOpen { .. }) => return Err(Fault::ServiceRuns),
        Err(e) => return Err(Fault::Store(e)),
    };
    let done = reset_in(&mut store, user, params.now_ms);
    // A clean close, also after a fault, so that the next start does not see a crash.
    let closed = store.close();
    let done = done?;
    closed.map_err(Fault::Store)?;
    if done == Done::Reset {
        open_log().info(&format!("family mode was reset for the user {user} by the administrator {} (the PIN is removed)", who.sys_id));
    }
    Ok(done)
}

fn reset_in(store: &mut Store, user: &str, now: i64) -> Result<Done, Fault> {
    let users = store.users().map_err(Fault::Store)?;
    let Some((id, _)) = users.into_iter().find(|(_, sys_id)| is_user(sys_id, user)) else {
        return Err(Fault::UnknownUser(user.to_string()));
    };
    if store.setting_int(id, KEY_ON).map_err(Fault::Store)?.unwrap_or(0) == 0 {
        return Ok(Done::WasOff);
    }
    store
        .transaction(|t| {
            for (key, v) in KEYS_OFF {
                t.set_setting(id, key, Some(SettingValue::Int(v)), now)?;
            }
            t.set_setting(id, KEY_PIN, Some(SettingValue::Text(String::new())), now)
        })
        .map_err(Fault::Store)?;
    Ok(Done::Reset)
}
