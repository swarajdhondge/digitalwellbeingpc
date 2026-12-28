//! Backup, restore, and the file writes of the exports (door E.3 `backup.create` and `backup.restore`).
//!
//! The file work runs on a thread of its own, never on the thread of the brain (gate: an export to a folder on
//! a hanging network drive must not stop every answer). The call that asks for it is answered when the thread has ended:
//! the call sets `Brain::deferred`, `handle_line` keeps the connection and the call id in `Brain::jobs`, and the thread
//! ends with `Msg::Job`. A restore is the one job that also changes the state of the brain, so its last step (the swap)
//! runs on the brain thread; while the restore runs the service answers `data_not_ready` (door D).

use super::*;
use crate::errors::{CallResult, DoorError};
use crate::msg::{JobDone, JobResult};
use pulse_core::time::{floor_div, format_day, MS_PER_DAY};
use pulse_store::{BackupFault, BackupKind, BackupMeta, StageInput, Staged};
use pulse_types::change::{BackupCreateParams, BackupCreateResult, BackupRestoreParams, BackupRestoreResult};
use pulse_types::confirm::ConfirmAnswerResult;
use pulse_types::envelope::Id;
use pulse_types::read::{BackupInspectParams, BackupInspectResult};
use std::path::Path;
use std::sync::mpsc::Sender;

/// What a running job has to do when it ends.
pub(crate) enum JobKind {
    /// An export: the reply is ready, the thread only writes the files.
    Written { reply: Value },
    /// `data.export_for_pulse_2` in system mode: the reply is made from the report of the job.
    Pulse2 { target: String, dry_run: bool },
    /// `backup.create`.
    Backup { zip: bool, created_at: Stamp, shown: String },
    /// `backup.restore`.
    Restore { path: String, by: CallerKind },
    /// `backup.inspect`.
    Inspect,
}

/// A job that was started by the call that is being handled now. `handle_line` keeps it with the connection and the call id.
pub(crate) struct Deferred {
    pub job: u64,
    pub kind: JobKind,
    /// The call came as `confirm.answer`: the reply is the answer of that call, with this confirm id.
    pub confirm: Option<String>,
}

/// A job that runs: who waits for the answer.
pub(crate) struct Job {
    pub conn: ConnId,
    pub id: Id,
    pub kind: JobKind,
    pub confirm: Option<String>,
}

/// The name of this PC, for the manifest of a backup.
fn pc_name() -> String {
    for var in ["COMPUTERNAME", "HOSTNAME"] {
        if let Some(v) = std::env::var_os(var).map(|v| v.to_string_lossy().trim().to_string()).filter(|v| !v.is_empty()) {
            return v;
        }
    }
    if let Ok(t) = std::fs::read_to_string("/etc/hostname") {
        let t = t.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    "unknown".to_string()
}

/// `yyyy-MM-dd_HHmmss` of a local moment (the name of a backup).
fn stamp_text(m: Moment) -> String {
    let local = m.utc_ms + i64::from(m.offset_min) * 60_000;
    let day = floor_div(local, MS_PER_DAY);
    let t = local - day * MS_PER_DAY;
    format!("{}_{:02}{:02}{:02}", format_day(day), t / 3_600_000, t / 60_000 % 60, t / 1000 % 60)
}

/// The size of a backup: the file of a zip, or the files of a backup folder. 0 when it is not there.
fn backup_size(path: &Path) -> u64 {
    match std::fs::metadata(path) {
        Ok(m) if m.is_file() => m.len(),
        Ok(m) if m.is_dir() => std::fs::read_dir(path)
            .map(|d| d.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum())
            .unwrap_or(0),
        _ => 0,
    }
}

/// What a backup says about itself (`backup.inspect`): the manifest, the size and whether a restore would take it.
fn inspect_backup(path: &str, offset_at: &dyn Fn(i64) -> i32) -> BackupInspectResult {
    let p = Path::new(path);
    let mut r = BackupInspectResult {
        path: path.to_string(),
        valid: false,
        reason: None,
        created_at: None,
        app_version: None,
        from_pulse_2: false,
        size_bytes: backup_size(p),
    };
    if p.symlink_metadata().is_err() {
        r.reason = Some("backup_missing".to_string());
        return r;
    }
    let Some(manifest) = pulse_store::read_manifest(p) else {
        r.reason = Some("backup_not_a_backup".to_string());
        return r;
    };
    r.created_at = Some(Stamp { utc_ms: manifest.created_ms, offset_min: offset_at(manifest.created_ms) });
    r.app_version = Some(manifest.app_version.clone());
    r.from_pulse_2 = manifest.format == 1;
    if manifest.format > pulse_store::FORMAT_VERSION {
        r.reason = Some("backup_newer_format".to_string());
    } else {
        r.valid = true;
    }
    r
}

impl Brain {
    /// The sender for a job, and its number.
    fn new_job_slot(&mut self) -> Result<(Sender<Msg>, u64), DoorError> {
        let Some(tx) = self.self_tx.clone() else {
            self.log.error("a job was asked for, but the brain has no sender to itself", None);
            return Err(DoorError::internal());
        };
        self.next_job += 1;
        Ok((tx, self.next_job))
    }

    fn spawn_job(&self, name: &str, work: impl FnOnce() + Send + 'static) -> Result<(), DoorError> {
        std::thread::Builder::new().name(name.to_string()).spawn(work).map(|_| ()).map_err(|e| {
            self.log.error("cannot start the thread of a job", Some(&e));
            DoorError::internal()
        })
    }

    /// The files of an export are written on a thread of their own. The answer is `reply`, sent when they are written.
    pub(crate) fn write_files_later(&mut self, target: super::export::ExportTarget, files: Vec<(String, Vec<u8>)>, reply: Value) -> CallResult {
        use super::export::ExportTarget;
        let (tx, job) = self.new_job_slot()?;
        let log = self.log.clone();
        let (who, program) = (self.call_identity.clone(), self.export_child.clone());
        self.spawn_job("pulse-export", move || {
            let r = match target {
                ExportTarget::Here(dir) => super::export::write_new_files(&log, &dir, &files),
                // System mode: every file call is made with the rights of the caller (door E.3, `data.export`, steps 1 and 2).
                ExportTarget::AsCaller { folder, pulse_folders } => {
                    let job = crate::export_as::Job::Files { folder, pulse_folders, files };
                    super::export::run_job_as_caller(&log, who, program, &job).map(|_| ())
                }
            };
            // The brain has ended when the send fails: nobody waits for the answer any more.
            let _ = tx.send(Msg::Job(Box::new(JobDone { job, result: JobResult::Written(r) })));
        })?;
        self.deferred = Some(Deferred { job, kind: JobKind::Written { reply }, confirm: None });
        Ok(Value::Null)
    }

    /// `data.export_for_pulse_2` in system mode: the job (the rows of the person and the old folder) runs on a thread of its own, as the caller.
    pub(crate) fn pulse2_as_caller(&mut self, job: crate::export_as::Job) -> CallResult {
        let crate::export_as::Job::Pulse2 { to, dry_run, .. } = &job else {
            self.log.error("the way back was asked with a job of another kind", None);
            return Err(DoorError::internal());
        };
        let (target, dry_run) = (to.to_string_lossy().into_owned(), *dry_run);
        let (tx, id) = self.new_job_slot()?;
        let log = self.log.clone();
        let (who, program) = (self.call_identity.clone(), self.export_child.clone());
        self.spawn_job("pulse-export-pulse2", move || {
            let r = super::export::run_job_as_caller(&log, who, program, &job).and_then(|done| match done {
                crate::export_as::Done::Pulse2(report) => Ok(report),
                crate::export_as::Done::Files => {
                    log.error("the way back ended with the result of an export of files", None);
                    Err(DoorError::internal())
                }
            });
            let _ = tx.send(Msg::Job(Box::new(JobDone { job: id, result: JobResult::Pulse2(r) })));
        })?;
        self.deferred = Some(Deferred { job: id, kind: JobKind::Pulse2 { target, dry_run }, confirm: None });
        Ok(Value::Null)
    }

    /// `backup.create`.
    pub(crate) fn backup_create(&mut self, p: BackupCreateParams, m: Moment) -> CallResult {
        let dir = self.export_folder(&p.folder)?;
        let zip = p.zip.unwrap_or(true);
        let stem = format!("pulse-backup-{}", stamp_text(m));
        let name = if zip { format!("{stem}.zip") } else { stem };
        // The file is written in the folder as it was checked (links resolved); the answer names it as the caller wrote the folder.
        let shown = Path::new(&p.folder).join(&name).to_string_lossy().into_owned();
        let target = dir.join(&name);
        if target.symlink_metadata().is_ok() {
            return Err(DoorError::bad_params("file_exists"));
        }
        let backup = self.store.backup_job().map_err(|e| self.store_fault("could not start the backup", &e))?;
        let meta = BackupMeta { created_ms: m.utc_ms, app_version: self.service_version.clone(), pc_name: pc_name() };
        let (tx, job) = self.new_job_slot()?;
        self.spawn_job("pulse-backup", move || {
            let r = if zip { backup.write_zip(&target, &meta) } else { backup.write_folder(&target, &meta) };
            let _ = tx.send(Msg::Job(Box::new(JobDone { job, result: JobResult::Backup(r) })));
        })?;
        self.deferred = Some(Deferred { job, kind: JobKind::Backup { zip, created_at: super::stamp(m), shown }, confirm: None });
        Ok(Value::Null)
    }

    /// `backup.restore`: the check of the backup and the new file are made on a thread of their own; the swap is in
    /// `finish_restore`. From here to the answer the service answers `data_not_ready`.
    pub(crate) fn backup_restore(&mut self, p: BackupRestoreParams, by: CallerKind) -> CallResult {
        if !Path::new(&p.path).is_absolute() {
            return Err(DoorError::bad_params("path_not_absolute"));
        }
        let (tx, job) = self.new_job_slot()?;
        let stage = self.store.stage_job();
        let (zone, kind, id, version) = (self.zone_src, self.own_sys.0, self.own_sys.1.clone(), self.service_version.clone());
        let now_ms = self.clock.utc_ms();
        let path = p.path.clone();
        self.spawn_job("pulse-restore", move || {
            let zone = zone.make();
            let offset_at = |ms: i64| zone.offset_min(ms);
            let input = StageInput { sys_kind: kind, sys_id: &id, now_ms, os: crate::os::os_code(), app_version: &version, offset_at: &offset_at };
            let r = stage.run(Path::new(&path), &input);
            let _ = tx.send(Msg::Job(Box::new(JobDone { job, result: JobResult::Staged(r) })));
        })?;
        self.restoring = true;
        self.deferred = Some(Deferred { job, kind: JobKind::Restore { path: p.path, by }, confirm: None });
        Ok(Value::Null)
    }

    /// `backup.inspect`: read the manifest of a backup on a thread of its own (the path may be on a slow network drive) and
    /// say what it holds. Nothing is changed, and nothing but the manifest and the size is read.
    pub(crate) fn backup_inspect(&mut self, p: BackupInspectParams) -> CallResult {
        if !Path::new(&p.path).is_absolute() {
            return Err(DoorError::bad_params("path_not_absolute"));
        }
        let (tx, job) = self.new_job_slot()?;
        let zone = self.zone_src;
        self.spawn_job("pulse-backup-inspect", move || {
            let zone = zone.make();
            let r = inspect_backup(&p.path, &|ms| zone.offset_min(ms));
            let _ = tx.send(Msg::Job(Box::new(JobDone { job, result: JobResult::Inspected(r) })));
        })?;
        self.deferred = Some(Deferred { job, kind: JobKind::Inspect, confirm: None });
        Ok(Value::Null)
    }

    /// `handle_line` keeps a deferred job with the connection and the call id that wait for its answer.
    pub(crate) fn register_job(&mut self, conn: ConnId, id: Id, d: Deferred) {
        self.jobs.insert(d.job, Job { conn, id, kind: d.kind, confirm: d.confirm });
    }

    /// The answer of a job, with the answer of `confirm.answer` around it when the call came that way.
    fn job_reply(&mut self, job: &Job, result: CallResult) {
        let result = match (result, &job.confirm) {
            (Ok(v), Some(cid)) => super::calls::to_value(&ConfirmAnswerResult {
                confirm_id: cid.clone(),
                outcome: ConfirmOutcome::Approved,
                result: Some(v),
            }),
            (r, _) => r,
        };
        match result {
            Ok(v) => self.reply_ok(job.conn, job.id.clone(), v),
            Err(e) => self.reply_error(job.conn, Some(job.id.clone()), e),
        }
    }

    /// A thread has ended.
    pub(crate) fn job_done(&mut self, d: JobDone) {
        let Some(job) = self.jobs.remove(&d.job) else {
            self.log.error("a job ended that nobody waits for", None);
            return;
        };
        let m = self.now();
        let result = match (&job.kind, d.result) {
            (JobKind::Written { reply }, JobResult::Written(r)) => r.map(|()| reply.clone()),
            (JobKind::Pulse2 { target, dry_run }, JobResult::Pulse2(r)) => r.and_then(|rep| {
                super::calls::to_value(&pulse_types::change::DataExportForPulse2Result {
                    target: target.clone(),
                    dry_run: *dry_run,
                    written: rep.written,
                    skipped_overlap: rep.skipped_overlap,
                    not_written: rep.not_written,
                    undo_copy: rep.undo_copy,
                })
            }),
            (JobKind::Inspect, JobResult::Inspected(r)) => super::calls::to_value(&r),
            (JobKind::Backup { zip, created_at, shown }, JobResult::Backup(r)) => self.backup_made(*zip, created_at.clone(), shown, r),
            (JobKind::Restore { path, by }, JobResult::Staged(r)) => {
                let out = self.finish_restore(path, *by, r, m);
                self.restoring = false;
                for note in pulse_store::remove_scratch_folders(&self.data_dir) {
                    self.log.warning(&note);
                }
                out
            }
            _ => {
                self.log.error("a job ended with a result of another kind", None);
                if matches!(job.kind, JobKind::Restore { .. }) {
                    self.restoring = false;
                }
                Err(DoorError::internal())
            }
        };
        // The answer comes first, then the events that the change caused (door E).
        self.job_reply(&job, result);
        self.flush_events();
    }

    fn backup_made(&mut self, zip: bool, created_at: Stamp, shown: &str, r: Result<pulse_store::BackupWritten, StoreError>) -> CallResult {
        match r {
            Ok(w) => {
                for n in &w.notes {
                    self.log.warning(n);
                }
                // The time of the last backup that the person made, for `settings.get`. A fault is logged: the backup
                // itself is done.
                let (uid, at) = (self.user.store_id, created_at.utc_ms);
                if let Err(e) = self.store.transaction(|t| t.set_setting(uid, "device.backup.last_made_ms", Some(pulse_store::SettingValue::Int(at)), at)) {
                    self.log.error("could not save the time of the backup", Some(&e));
                }
                super::calls::to_value(&BackupCreateResult {
                    path: shown.to_string(),
                    zip,
                    files: w.files,
                    bytes: w.bytes,
                    created_at,
                    format: pulse_store::FORMAT_VERSION as u32,
                })
            }
            Err(StoreError::Io { source, .. }) if source.kind() == std::io::ErrorKind::AlreadyExists => Err(DoorError::bad_params("file_exists")),
            Err(StoreError::Io { source, .. }) if source.kind() == std::io::ErrorKind::PermissionDenied => {
                Err(DoorError::not_allowed("folder_not_writable"))
            }
            Err(e) => Err(self.store_fault("could not write the backup", &e)),
        }
    }

    /// The door's word for a backup that cannot be used, and a log line that says why (never data of the person).
    fn restore_error(&self, e: StoreError) -> DoorError {
        match e {
            StoreError::Backup { fault, detail } => {
                self.log.warning(&format!("a restore was refused: {} ({detail})", fault.text()));
                DoorError::bad_params(match fault {
                    BackupFault::Missing => "backup_missing",
                    BackupFault::NotABackup => "backup_not_a_backup",
                    BackupFault::Damaged => "backup_damaged",
                    BackupFault::NewerFormat => "backup_newer_format",
                })
            }
            other => self.store_fault("could not check the backup", &other),
        }
    }

    /// The last steps of a restore, on the thread of the brain: keep the current data, put the new file in place, and
    /// let the core, the engines and the faces see the new data. Until the swap nothing of the data has changed.
    fn finish_restore(&mut self, path: &str, by: CallerKind, staged: Result<Staged, StoreError>, m: Moment) -> CallResult {
        let staged = staged.map_err(|e| self.restore_error(e))?;
        let kept = self
            .store
            .keep_before_restore(m.utc_ms)
            .map_err(|e| self.store_fault("could not keep the data as a safety copy before the restore", &e))?;
        let done = match self.store.restore_staged(&staged.path, &self.service_version) {
            Ok(d) => d,
            Err(e) => return Err(self.restore_error(e)),
        };
        self.log.info(&format!("a backup was restored: {} days; the data from before is kept as safety/{kept}", done.days));
        self.after_restore(&done.open_rows_dropped, m, by)?;
        super::calls::to_value(&BackupRestoreResult {
            restored_from: path.to_string(),
            from_pulse_2: staged.kind == BackupKind::Pulse2,
            days: done.days,
            kept_copy: kept,
            done_at: super::stamp(m),
        })
    }

    /// The file has other data now: find the person again, make the core forget its open rows, make the rule engines
    /// again from the new rules, and keep the three events (`rules.changed`, `settings.changed`, `usage.changed`).
    /// Build the rule engines again from the data file: after a restore, and after a bundle from another PC changed a rule.
    pub(crate) fn reload_engines(&mut self, person_id: i64, m: Moment) -> Result<(), DoorError> {
        let loaded = super::rulesdb::load(&self.store, person_id, &*self.zone).map_err(|e| self.store_fault("could not read the rules", &e))?;
        let snap = super::reads::Snap::empty();
        let ctx = Ctx { now: m, zone: &*self.zone, usage: &snap };
        let mut engines = Engines::new(&loaded.rules, loaded.last_goal_reminder_ms, loaded.categories, Box::new(crate::ids::RandomAlertIds), &ctx);
        engines.limits.restore_more_time(&loaded.more_time);
        let started = engines.start(&ctx);
        self.user.engines = engines;
        self.apply_engine_out(started, m);
        self.suggest_categories(m);
        Ok(())
    }

    fn after_restore(&mut self, dropped: &[pulse_store::RowRef], m: Moment, by: CallerKind) -> Result<(), DoorError> {
        let (sys_kind, sys_id) = (self.own_sys.0, self.own_sys.1.clone());
        let person = self.store.user_for_system(sys_kind, &sys_id, m.utc_ms).map_err(|e| self.store_fault("could not find the person after the restore", &e))?;
        let user_id = UserId::new(&person.uuid_text()).map_err(|e| {
            self.log.error(&format!("the person of the restored data has a bad id: {e}"), None);
            DoorError::internal()
        })?;
        self.user.store_id = person.id;
        self.user.id = user_id;
        self.user.persist.rows_deleted(dropped);
        // Family mode is part of the data of the person (`device.family.*`): the restored file says what it was then. Only a PIN
        // session can restore (`backup.restore` has the family lock).
        self.load_family();
        let counting_rows_gone = dropped.iter().any(|r| matches!(r.table, pulse_store::UsageTable::AppUse | pulse_store::UsageTable::ScreenSeg));
        let web_rows_gone = dropped.iter().any(|r| matches!(r.table, pulse_store::UsageTable::WebUse));
        if self.user.counting_on && counting_rows_gone {
            let out = self.user.core.step(Input::ForgetToday(m));
            self.apply_core_out(out, m);
        }
        if self.user.counting_on && web_rows_gone {
            self.forget_today_web(m);
        }
        self.reload_engines(person.id, m)?;
        let by = if by == CallerKind::Unknown { CallerKind::OsUser } else { by };
        let rules = self.rules_at(m);
        self.emit(Topic::RulesChanged, &RulesChanged { rules, changed_by: by });
        let settings = super::rulesdb::load_settings(&self.store, person.id, &*self.zone).map_err(|e| self.store_fault("could not read the settings after the restore", &e))?;
        self.set_web_enabled(settings.website_tracking, m);
        self.sync_os_focus_watch(m);
        self.update_mode = settings.update_mode;
        self.emit(Topic::SettingsChanged, &SettingsChanged { settings, changed_by: by });
        self.usage_sent = None;
        self.maybe_usage_changed(m, true);
        Ok(())
    }
}
