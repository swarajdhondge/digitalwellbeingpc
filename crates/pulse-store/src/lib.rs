//! The SQLite file: format 2 (`spec/data-format.md`), encrypted with SQLite3 Multiple Ciphers, with daily totals.
//!
//! - `Store::open` makes or opens the data folder for writing (one writer, a lock file). `Reader::open` reads.
//! - `Store::transaction` runs a batch of writes (`Tx`) in one transaction: open a row, note "last seen", close a
//!   row (the daily totals change in the same transaction), settings, categories, limits.
//! - Reads, deletes, retention and the daily safety copy are plain functions of `Reader` and `Store`.
//! - The store has no clock. The caller gives the time (`OpenParams::now_ms`, `When`).
//!
//! `import` reads an old 2.x data folder into the file. `Store::import_user_mode` moves a Pulse 3 user-mode file into
//! the file of the full version (data-format 6.7).

mod backup;
mod civil;
mod delete;
mod error;
mod export2x;
mod export2x_wire;
pub mod import;
mod keyfile;
mod location;
mod lock;
mod read;
mod safety;
mod settings;
mod space;
mod store;
#[doc(hidden)]
pub mod synth;
mod types;
mod write;

#[cfg(test)]
mod tests;

pub use backup::{
    BACKUP_TMP, BEFORE_RESTORE_KEPT, BEFORE_RESTORE_PREFIX, BackupJob, BackupKind, BackupMeta, BackupWritten, MANIFEST_NAME,
    Manifest, RESTORE_TMP, RestoreDone, StageInput, StageJob, StageParams, Staged, Unpacked, read_manifest, remove_scratch_folders, stage_backup,
    unpack_backup,
};
pub use civil::{DAY_MS, civil_from_days, day_text, days_from_civil, local_day, parse_day_text, retention_cutoff_day};
pub use delete::{
    DAY_END_OF_TIME, DeleteReport, REASON_ALL, REASON_RANGE, REASON_RETENTION, REASON_TODAY, RetentionReport,
};
pub use error::{BackupFault, Result, StoreError};
pub use export2x::{
    Export2xInput, Export2xParams, Export2xReport, OldFoldersDeleted, UNDO_COPY_NAME, apply_export_2x, delete_old_folders, old_file_is_locked,
};
pub use keyfile::{KEY_BAK_NAME, KEY_NAME, Key, new_uuid, os_random, random_key, uuid_text};
pub use location::{Place, classify as classify_location};
pub use lock::LOCK_NAME;
pub use space::{LOW_SPACE_BYTES, free_bytes, is_low_on_space};
pub use safety::{COPIES_KEPT, SAFETY_DIR, SafetyCopy, list_copies};
pub use settings::{CATALOGUE, DefaultValue, Scope, SettingDef, SettingType, SettingValue};
pub use store::{DB_NAME, FORMAT_VERSION, OpenParams, OpenReport, Reader, Store};
pub use types::*;
pub use write::Tx;
