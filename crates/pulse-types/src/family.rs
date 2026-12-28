//! Family mode (stage 5): `pin.open`, `pin.close`, `family.set`, and the state that `status.get` carries.
//! `spec/door.md` E.7 and `spec/data-format.md` 3.5 (the settings `device.family.*`).

req_struct! {
    pub struct PinOpenParams {
        pin: String ;
    }
}

params_struct! {
    /// The answer of `pin.open`: the PIN session is open for this connection.
    pub struct PinOpenResult {
        /// The session ends this many seconds after `pin.open`, whatever the calls. 0: it ends only when the parent locks it again
        /// (`pin.close`), when the screen locks or the person signs out, or when the connection ends (the family unlock time is
        /// "until I lock it").
        pub expires_after_seconds: u32,
        /// The wrong PINs typed since the last right one (before this right one). 0: none. The count is read here once, and
        /// this right PIN sets it back to 0.
        pub wrong_tries: u32,
        /// When the last of those wrong PINs was typed (UTC milliseconds). 0: there was none.
        pub last_wrong_ms: i64,
    }
}

req_struct! {
    pub struct FamilySetParams {
        on: bool ;
        pin: String,
        user: String,
        unlock_minutes: u32
    }
}

params_struct! {
    /// Family mode as the caller sees it. `status.get` carries it as `family`; `family.set` answers with it.
    pub struct FamilyState {
        /// Family mode is on for this user.
        pub on: bool,
        /// The light version: the service runs as the child, so family mode cannot hold and `family.set` is refused.
        pub light: bool,
        /// The account of the caller is an administrator, so family mode cannot hold on it (full install, family mode off).
        pub child_is_admin: bool,
        /// This connection holds an open PIN session.
        pub pin_session: bool,
        /// After many wrong PINs: the seconds until the next try is allowed. 0: no wait.
        pub wait_seconds: u32,
        /// How long a PIN session lasts after the PIN: one of `PIN_UNLOCK_CHOICES`. 0: until the parent locks it again.
        pub unlock_minutes: u32,
    }
}

params_struct! {
    /// One account that an administrator may turn family mode on for (`family.users`).
    pub struct FamilyUser {
        /// What to give in `family.set` `user`: the whole system id of the account. The screen never shows it.
        pub user: String,
        /// The name of the account, for a person to read: the user name on macOS and Linux, the account name on Windows.
        pub name: String,
        /// Family mode is on for this account now.
        pub on: bool,
    }
}

params_struct! {
    /// The answer of `family.users`.
    pub struct FamilyUsersResult {
        pub users: Vec<FamilyUser>,
    }
}

/// How long a PIN session lasts after `pin.open` when the parent chose nothing, in seconds.
pub const PIN_SESSION_SECONDS: u32 = 600;
/// The default unlock time of family mode, in minutes.
pub const PIN_UNLOCK_DEFAULT_MINUTES: u32 = 10;
/// The unlock times that a parent may choose, in minutes. 0 is "until I lock it".
pub const PIN_UNLOCK_CHOICES: [u32; 4] = [5, 10, 30, 0];
/// The wrong tries in a row that are allowed before the wait starts.
pub const PIN_FREE_TRIES: u32 = 5;
/// The wait after the fifth wrong try, in seconds. Each further wrong try doubles it, up to `PIN_WAIT_MAX_SECONDS`.
pub const PIN_WAIT_FIRST_SECONDS: u32 = 60;
/// The longest wait, in seconds (one hour).
pub const PIN_WAIT_MAX_SECONDS: u32 = 3_600;
