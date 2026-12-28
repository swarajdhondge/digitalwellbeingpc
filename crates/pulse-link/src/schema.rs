//! The link tables of spec/linking.md section 2 and the outbox triggers. Made by `enable`, never before: a file of
//! a person who never links has none of it, so format 2 and every single-PC test stay as they are (`user_version` stays 2).
//!
//! The link tables name the local person by `user.uuid`. The tables that hold data (`config_tombstone`, `app_alias`,
//! `link_imported_day`) use the local `user_id`, as `setting` and `app_limit` do.

use rusqlite::Connection;

/// A member that did not ack for this many days gets `needs_resync`.
pub const AWAY_DAYS: i64 = 30;

const TABLES: &str = "
CREATE TABLE IF NOT EXISTS link_self (
  user_uuid BLOB NOT NULL PRIMARY KEY,
  member_id BLOB NOT NULL,
  suite INTEGER NOT NULL,
  sign_sk BLOB NOT NULL,
  sign_pk BLOB NOT NULL,
  kem_sk BLOB NOT NULL,
  kem_pk BLOB NOT NULL,
  presence BLOB NOT NULL,
  label TEXT NOT NULL,
  created_ms INTEGER NOT NULL,
  leaving_until_ms INTEGER
) STRICT;
CREATE TABLE IF NOT EXISTS link_member (
  member_id BLOB NOT NULL PRIMARY KEY,
  user_uuid BLOB NOT NULL,
  kind INTEGER NOT NULL,
  state INTEGER NOT NULL,
  sign_pk BLOB NOT NULL,
  kem_pk BLOB NOT NULL,
  presence BLOB NOT NULL,
  suite INTEGER NOT NULL,
  ways TEXT NOT NULL DEFAULT '[]',
  family_on INTEGER NOT NULL DEFAULT 0,
  label TEXT NOT NULL DEFAULT '',
  os TEXT NOT NULL DEFAULT '',
  introduced_by BLOB,
  confirmed INTEGER NOT NULL DEFAULT 1,
  first_sync INTEGER NOT NULL DEFAULT 0,
  added_ms INTEGER NOT NULL,
  removed_ms INTEGER,
  last_seen_ms INTEGER NOT NULL DEFAULT 0,
  last_direct_ack_ms INTEGER NOT NULL DEFAULT 0,
  acked_upto INTEGER NOT NULL DEFAULT 0,
  acked_extra TEXT NOT NULL DEFAULT '[]',
  needs_resync INTEGER NOT NULL DEFAULT 0,
  local_user_uuid BLOB NOT NULL,
  reach TEXT NOT NULL DEFAULT '[]'
) STRICT;
CREATE TABLE IF NOT EXISTS link_device (
  dev INTEGER NOT NULL PRIMARY KEY REFERENCES device(dev),
  member_id BLOB NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS link_way (
  user_uuid BLOB NOT NULL,
  way INTEGER NOT NULL,
  on_ INTEGER NOT NULL,
  config TEXT NOT NULL DEFAULT '',
  PRIMARY KEY (user_uuid, way)
) STRICT, WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS link_seen (
  msg_id BLOB NOT NULL PRIMARY KEY,
  seen_ms INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS link_control (
  n INTEGER PRIMARY KEY AUTOINCREMENT,
  control_id BLOB NOT NULL UNIQUE,
  to_member BLOB NOT NULL,
  env BLOB NOT NULL,
  made_ms INTEGER NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS link_rule_stamp (
  rule TEXT NOT NULL PRIMARY KEY,
  made_ms INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS link_server_map (
  member_id BLOB NOT NULL PRIMARY KEY,
  device_id TEXT NOT NULL
) STRICT;
CREATE TABLE IF NOT EXISTS link_control_note (
  control_id BLOB NOT NULL PRIMARY KEY,
  note INTEGER NOT NULL
) STRICT, WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS link_part (
  from_member BLOB NOT NULL,
  bundle_id BLOB NOT NULL,
  part INTEGER NOT NULL,
  parts INTEGER NOT NULL,
  bytes BLOB NOT NULL,
  got_ms INTEGER NOT NULL,
  PRIMARY KEY (from_member, bundle_id, part)
) STRICT, WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS link_imported_day (
  user_id INTEGER NOT NULL,
  dev INTEGER NOT NULL,
  day INTEGER NOT NULL,
  imp_ms INTEGER NOT NULL,
  PRIMARY KEY (user_id, dev, day)
) STRICT, WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS config_tombstone (
  user_id INTEGER NOT NULL,
  tbl INTEGER NOT NULL,
  key TEXT NOT NULL,
  changed_ms INTEGER NOT NULL,
  changed_dev INTEGER NOT NULL,
  PRIMARY KEY (user_id, tbl, key)
) STRICT, WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS app_alias (
  user_id INTEGER NOT NULL,
  app_id INTEGER NOT NULL REFERENCES app(id),
  group_key TEXT NOT NULL,
  state INTEGER NOT NULL,
  changed_ms INTEGER NOT NULL,
  changed_dev INTEGER NOT NULL,
  PRIMARY KEY (user_id, app_id)
) STRICT, WITHOUT ROWID;
";

/// Outbox codes (data-format 3.4 `outbox`, spec/linking.md section 2).
pub mod code {
    pub const TBL_SETTING: i64 = 6;
    pub const TBL_CATEGORY: i64 = 7;
    pub const TBL_LIMIT: i64 = 8;
    pub const TBL_TOMBSTONE: i64 = 9;
    pub const TBL_ALIAS: i64 = 11;
    pub const TBL_CONFIG_TOMBSTONE: i64 = 13;
    pub const TBL_IMPORTED: i64 = 14;
}

fn triggers() -> String {
    let mut s = String::new();
    for (name, tbl) in [("app_use", 1), ("screen_seg", 2), ("web_use", 3), ("sound_use", 4), ("focus_session", 5)] {
        s.push_str(&format!(
            "CREATE TRIGGER IF NOT EXISTS link_ob_{name}_ins AFTER INSERT ON {name} WHEN NEW.flags & 1 = 0 BEGIN \
               INSERT INTO outbox(made_ms, kind, tbl, row_dev, row_seq) VALUES (NEW.end_ms, 2, {tbl}, NEW.dev, NEW.seq); END;\n\
             CREATE TRIGGER IF NOT EXISTS link_ob_{name}_upd AFTER UPDATE ON {name} WHEN OLD.flags & 1 = 1 AND NEW.flags & 1 = 0 BEGIN \
               INSERT INTO outbox(made_ms, kind, tbl, row_dev, row_seq) VALUES (NEW.end_ms, 2, {tbl}, NEW.dev, NEW.seq); END;\n"
        ));
    }
    for ev in ["INSERT", "UPDATE"] {
        let l = ev.to_lowercase();
        s.push_str(&format!(
            "CREATE TRIGGER IF NOT EXISTS link_ob_tombstone_{l} AFTER {ev} ON tombstone BEGIN \
               INSERT INTO outbox(made_ms, kind, tbl, row_dev, row_seq) VALUES (NEW.made_ms, 3, 9, NEW.dev, NEW.seq); END;\n\
             CREATE TRIGGER IF NOT EXISTS link_ob_setting_{l} AFTER {ev} ON setting WHEN NEW.user_id != 0 AND NEW.key NOT LIKE 'device.%' BEGIN \
               INSERT INTO outbox(made_ms, kind, tbl, cfg_user, cfg_key) VALUES (NEW.changed_ms, 4, 6, NEW.user_id, NEW.key); END;\n\
             CREATE TRIGGER IF NOT EXISTS link_ob_category_{l} AFTER {ev} ON app_category BEGIN \
               INSERT INTO outbox(made_ms, kind, tbl, cfg_user, cfg_key) VALUES (NEW.changed_ms, 4, 7, NEW.user_id, (SELECT key FROM app WHERE id = NEW.app_id)); END;\n\
             CREATE TRIGGER IF NOT EXISTS link_ob_limit_{l} AFTER {ev} ON app_limit BEGIN \
               INSERT INTO outbox(made_ms, kind, tbl, cfg_user, cfg_key) VALUES (NEW.changed_ms, 4, 8, NEW.user_id, (SELECT key FROM app WHERE id = NEW.app_id)); END;\n\
             CREATE TRIGGER IF NOT EXISTS link_ob_alias_{l} AFTER {ev} ON app_alias BEGIN \
               INSERT INTO outbox(made_ms, kind, tbl, cfg_user, cfg_key) VALUES (NEW.changed_ms, 4, 11, NEW.user_id, (SELECT key FROM app WHERE id = NEW.app_id)); END;\n\
             CREATE TRIGGER IF NOT EXISTS link_ob_cfgtomb_{l} AFTER {ev} ON config_tombstone BEGIN \
               INSERT INTO outbox(made_ms, kind, tbl, cfg_user, cfg_key) VALUES (NEW.changed_ms, 4, 13, NEW.user_id, NEW.tbl || ':' || NEW.key); END;\n\
             CREATE TRIGGER IF NOT EXISTS link_ob_imported_{l} AFTER {ev} ON link_imported_day BEGIN \
               INSERT INTO outbox(made_ms, kind, tbl, row_dev, row_seq, cfg_user) VALUES (0, 4, 14, NEW.dev, NEW.day, NEW.user_id); END;\n"
        ));
    }
    s
}

/// Make the link tables and the triggers that fill the outbox (no change when they exist).
pub fn create(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(TABLES)?;
    conn.execute_batch(&triggers())
}

pub fn exists(conn: &Connection) -> bool {
    conn.query_row("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'link_self'", [], |r| r.get::<_, i64>(0)).is_ok()
}
