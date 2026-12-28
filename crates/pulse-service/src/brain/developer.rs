//! Developer mode and the read keys in the brain (door E.7): `developer.set`, `keys.create`, `keys.list`,
//! `keys.revoke`. The state is in `crate::devkeys`. A key is shown once, in the answer of `keys.create`; it is never written
//! to a log.

use super::calls::{parse, to_value};
use super::*;
use crate::devkeys::MakeError;
use crate::errors::{CallResult, DoorError};
use pulse_types::developer::*;
use serde_json::Value;

impl Brain {
    fn dev_fault(&self, what: &str, why: &str) -> DoorError {
        self.log.error(&format!("{what}: {why}"), None);
        DoorError::internal()
    }

    /// Make the local web address match the file: it runs while developer mode is on and the person switched it on (door E.9).
    /// In system mode it never runs (it would serve one key to every user of the PC).
    pub(crate) fn bridge_sync(&mut self) -> Result<(), String> {
        let want = self.dev.developer() && self.dev.bridge_on() && self.run_mode != RunMode::System;
        let port = self.dev.bridge_port();
        if !want {
            if let Some(b) = self.bridge.take() {
                b.stop();
                self.log.info("the local web address is closed");
            }
            return Ok(());
        }
        if self.bridge.as_ref().is_some_and(|b| b.port() == port) {
            return Ok(());
        }
        if let Some(b) = self.bridge.take() {
            b.stop();
        }
        let Some(to_brain) = self.self_tx.clone() else { return Err("the service has no channel for the web address yet".to_string()) };
        let ctx = crate::bridge::BridgeCtx { data_dir: self.data_dir.clone(), to_brain, identity: self.own_identity.clone(), log: self.log.clone() };
        let b = crate::bridge::Bridge::start(ctx, port)?;
        self.log.info(&format!("the local web address listens on {}", b.address()));
        self.bridge = Some(b);
        Ok(())
    }

    fn bridge_address(&self) -> Option<String> {
        self.bridge.as_ref().map(|b| b.address())
    }

    /// `developer.set`.
    pub(crate) fn developer_set(&mut self, params: Value) -> CallResult {
        let p: DeveloperSetParams = parse(params)?;
        if (p.bridge == Some(true) || p.port.is_some()) && self.run_mode == RunMode::System {
            let mut e = DoorError::new(pulse_types::error::ErrorCode::NotAvailable);
            e.detail = Some("The local web address is not offered when Pulse serves every user of the PC.".to_string());
            return Err(e);
        }
        if p.port.is_some_and(|port| port < 1024) {
            return Err(DoorError::bad_field("port_bad", "port"));
        }
        if let Err(e) = self.dev.set_developer(p.on) {
            return Err(self.dev_fault("could not save developer mode", &e));
        }
        if let Err(e) = self.dev.set_bridge(p.bridge, p.port) {
            return Err(self.dev_fault("could not save the local web address", &e));
        }
        self.log.info(if p.on { "developer mode is on" } else { "developer mode is off" });
        if let Err(e) = self.bridge_sync() {
            // The address could not open (the port is in use). It stays off, and the person is told which field is wrong.
            self.log.warning(&format!("the local web address did not start: {e}"));
            if let Err(e2) = self.dev.set_bridge(Some(false), None) {
                self.log.error(&format!("could not save that the local web address is off: {e2}"), None);
            }
            return Err(DoorError::bad_field("port_busy", "port"));
        }
        to_value(&DeveloperSetResult { on: p.on, address: self.bridge_address() })
    }

    /// `keys.create`.
    pub(crate) fn keys_create(&mut self, params: Value, m: Moment) -> CallResult {
        let p: KeysCreateParams = parse(params)?;
        let made = self.dev.create(&p.label, stamp(m)).map_err(|e| self.dev_fault("could not save the read key", &e))?;
        match made {
            Ok((id, key)) => {
                self.log.info(&format!("a read key was made (id {id})"));
                to_value(&KeysCreateResult { id, label: p.label.trim().to_string(), key, created_at: stamp(m) })
            }
            Err(MakeError::BadLabel) => Err(DoorError::bad_field("bad_label", "label")),
            Err(MakeError::TooMany) => Err(DoorError::bad_params("too_many_keys")),
        }
    }

    /// `keys.list`.
    pub(crate) fn keys_list(&self) -> CallResult {
        to_value(&KeysListResult { developer: self.dev.developer(), keys: self.dev.list(), address: self.bridge_address() })
    }

    /// `keys.revoke`.
    pub(crate) fn keys_revoke(&mut self, params: Value) -> CallResult {
        let p: KeysRevokeParams = parse(params)?;
        match self.dev.revoke(&p.id) {
            Ok(true) => {
                self.log.info(&format!("a read key was removed (id {})", p.id));
                to_value(&KeysRevokeResult { id: p.id })
            }
            Ok(false) => Err(DoorError::bad_params("no_such_key")),
            Err(e) => Err(self.dev_fault("could not save the removal of a read key", &e)),
        }
    }
}
