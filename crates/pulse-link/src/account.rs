//! The account of the paid sync, kept in the data file (`spec/sync-server.md` section 3, `spec/data-format.md`).
//!
//! One row per Pulse user: the server address, the `device_id`, the token of this PC, the inbox cursor and the last plan the
//! server showed. The table is made the first time a person signs in (a file of a person who never signs in has none of it).
//! The token never goes into a backup or an import: `pulse-store` drops this table from every copy it makes (`backup.rs`).

use pulse_store::Store;
use rusqlite::{OptionalExtension, params};

use crate::error::{LinkError, Result, q, qe};

const TABLE: &str = "CREATE TABLE IF NOT EXISTS server_account (
  user_uuid BLOB NOT NULL PRIMARY KEY,
  server TEXT NOT NULL,
  device_id TEXT NOT NULL,
  token TEXT NOT NULL,
  cursor INTEGER NOT NULL DEFAULT 0,
  plan_state TEXT NOT NULL DEFAULT 'none',
  plan_until_s INTEGER,
  added_ms INTEGER NOT NULL
) STRICT;";

/// The sign-in of one person on this PC. The token is a secret: `Debug` hides it.
#[derive(Clone, PartialEq, Eq)]
pub struct Account {
    pub server: String,
    pub device_id: String,
    pub token: String,
    pub cursor: u64,
    pub plan_state: String,
    pub plan_until_s: Option<i64>,
    pub added_ms: i64,
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Account {{ server: {}, device_id: {}, token: <hidden>, cursor: {}, plan: {} }}", self.server, self.device_id, self.cursor, self.plan_state)
    }
}

fn exists(store: &Store) -> bool {
    store.conn().query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'server_account'", [], |r| r.get::<_, i64>(0)).is_ok()
}

/// The account of this person, or `None` when they never signed in (or signed out).
pub fn load(store: &Store, user_uuid: &[u8; 16]) -> Result<Option<Account>> {
    if !exists(store) {
        return Ok(None);
    }
    qe(
        store
            .conn()
            .query_row(
                "SELECT server, device_id, token, cursor, plan_state, plan_until_s, added_ms FROM server_account WHERE user_uuid = ?1",
                [user_uuid.as_slice()],
                |r| {
                    Ok(Account {
                        server: r.get(0)?,
                        device_id: r.get(1)?,
                        token: r.get(2)?,
                        cursor: u64::try_from(r.get::<_, i64>(3)?).unwrap_or(0),
                        plan_state: r.get(4)?,
                        plan_until_s: r.get(5)?,
                        added_ms: r.get(6)?,
                    })
                },
            )
            .optional(),
        "read the account",
    )
}

/// Keep a new sign-in (replaces an older one of the same person).
pub fn save(store: &mut Store, user_uuid: &[u8; 16], a: &Account) -> Result<()> {
    qe(store.conn().execute_batch(TABLE), "make the account table")?;
    if a.token.is_empty() || a.device_id.is_empty() {
        return Err(LinkError::Bad("an account needs a token and a device id".into()));
    }
    store.transaction(|t| {
        q(
            t.raw().execute(
                "INSERT INTO server_account(user_uuid, server, device_id, token, cursor, plan_state, plan_until_s, added_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
                 ON CONFLICT(user_uuid) DO UPDATE SET server = excluded.server, device_id = excluded.device_id, token = excluded.token, \
                   cursor = excluded.cursor, plan_state = excluded.plan_state, plan_until_s = excluded.plan_until_s, added_ms = excluded.added_ms",
                params![user_uuid.as_slice(), a.server, a.device_id, a.token, i64::try_from(a.cursor).unwrap_or(i64::MAX), a.plan_state, a.plan_until_s, a.added_ms],
            ),
            "save the account",
        )?;
        Ok(())
    })?;
    Ok(())
}

/// The inbox cursor and the plan changed: keep them (no write when nothing changed).
pub fn update_state(store: &mut Store, user_uuid: &[u8; 16], cursor: u64, plan_state: &str, plan_until_s: Option<i64>) -> Result<()> {
    if !exists(store) {
        return Ok(());
    }
    let cursor = i64::try_from(cursor).unwrap_or(i64::MAX);
    store.transaction(|t| {
        q(
            t.raw().execute(
                "UPDATE server_account SET cursor = ?2, plan_state = ?3, plan_until_s = ?4 \
                 WHERE user_uuid = ?1 AND (cursor != ?2 OR plan_state != ?3 OR plan_until_s IS NOT ?4)",
                params![user_uuid.as_slice(), cursor, plan_state, plan_until_s],
            ),
            "save the account state",
        )?;
        Ok(())
    })?;
    Ok(())
}

/// Sign out here: the token is deleted. All data stays.
pub fn clear(store: &mut Store, user_uuid: &[u8; 16]) -> Result<()> {
    if !exists(store) {
        return Ok(());
    }
    store.transaction(|t| {
        q(t.raw().execute("DELETE FROM server_account WHERE user_uuid = ?1", [user_uuid.as_slice()]), "delete the account")?;
        Ok(())
    })?;
    Ok(())
}
