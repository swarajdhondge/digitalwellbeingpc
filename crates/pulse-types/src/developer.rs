//! Developer mode and read keys (stage 6): `developer.set`, `keys.create`, `keys.list`, `keys.revoke`.
//! `spec/door.md` E.7. The local web address (the bridge, door E.9) that uses the keys is switched by `developer.set` too.

use crate::model::*;

req_struct! {
    /// `on`: developer mode. `bridge`: the local web address (door E.9); it runs only while developer mode is on. `port`: the port of
    /// the local web address, 1024 or more; the default is 47821.
    pub struct DeveloperSetParams {
        on: bool ;
        bridge: bool, port: u16
    }
}

params_struct! {
    /// The answer of `developer.set`: the mode now, and the address that listens (`127.0.0.1:<port>`), left out when none does.
    pub struct DeveloperSetResult {
        pub on: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub address: Option<String>,
    }
}

req_struct! {
    pub struct KeysCreateParams {
        label: String ;
    }
}

params_struct! {
    /// The answer of `keys.create`. `key` is the only time that the key is shown: the service keeps only a hash.
    pub struct KeysCreateResult {
        pub id: String,
        pub label: String,
        pub key: String,
        pub created_at: Stamp,
    }
}

params_struct! {
    /// One read key as `keys.list` shows it. It never holds the key.
    pub struct KeyInfo {
        pub id: String,
        pub label: String,
        pub created_at: Stamp,
    }
}

params_struct! {
    pub struct KeysListResult {
        /// Developer mode now.
        pub developer: bool,
        pub keys: Vec<KeyInfo>,
        /// The local web address that listens now (`127.0.0.1:<port>`), left out when none does.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub address: Option<String>,
    }
}

req_struct! {
    pub struct KeysRevokeParams {
        id: String ;
    }
}

params_struct! {
    pub struct KeysRevokeResult {
        pub id: String,
    }
}
