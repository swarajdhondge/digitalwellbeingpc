//! The real importer behind the door: the import of old Pulse 2.x folders in steps (first start and
//! `import.start`), `import.state` from what it knows and from `import_log`, the way back `data.export_for_pulse_2`
//! (data-format 8) and `data.delete_pulse_2` (data-format 5.5).
//!
//! The import runs as steps of the brain's loop (`Importer::step`): each step reads or writes one old folder, and the
//! brain answers its door between two steps. While it runs, `import.state` says `running`, `status.get` says `importing`
//! and every call that needs the data gets `data_not_ready` (door D).

use crate::config::{ImportEnv, Importer, StepOutcome};
use crate::errors::DoorError;
use pulse_store::import::{ImportJob, ImportParams, ImportSource, JobPhase, find_sources};
use pulse_store::{Export2xParams, StoreError};
use pulse_types::change::{DataExportForPulse2Params, DataExportForPulse2Result, DeletePulse2Report, ImportStartResult};
use pulse_types::events::{ImportPhase, ImportProgress, ImportState, ImportStateResult};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Tells whether Pulse 2.x runs for this person (the mutex of 2.x on Windows). Given the SID.
pub type Pulse2Check = Box<dyn Fn(&str) -> bool + Send>;

/// A `bad_params` error with its reason and a plain sentence (door D: the service may add detail).
pub(crate) fn why(reason: &str) -> DoorError {
    let text = match reason {
        "pulse2_running" => "Pulse 2 is running. Close it and try again. Nothing was written.",
        "no_target" => "Pulse has no earlier import that names the Pulse 2 folder. Name the folder with --to.",
        "file_missing" => "There is no Pulse 2 data file in that folder.",
        "target_not_allowed" => "That folder is not a Pulse 2 data folder.",
        _ => "",
    };
    let mut e = DoorError::bad_params(reason);
    if !text.is_empty() {
        e.detail = Some(text.to_string());
    }
    e
}

/// `data.export_for_pulse_2` in system mode, first half (door E.3): the target, the day and the rows of the person, read with the rights of
/// the service. Nothing about the target folder is looked at here (no `exists`, no `canonicalize`): that is the second half, which runs as the
/// caller (`export_as::run_as_self`), so the service never learns anything about a folder that the caller cannot see, and never writes there.
pub(crate) fn export_job(
    env: &mut ImportEnv<'_>,
    p: &DataExportForPulse2Params,
    pulse2_running: &dyn Fn(&str) -> bool,
    fail_after: Option<u64>,
) -> Result<crate::export_as::Job, DoorError> {
    let target = match &p.to {
        Some(t) => PathBuf::from(t),
        None => match env.store.pulse2_default_target(env.user) {
            Ok(Some(t)) => PathBuf::from(t),
            Ok(None) => return Err(why("no_target")),
            Err(_) => return Err(DoorError::internal()),
        },
    };
    if !target.is_absolute() {
        return Err(DoorError::bad_field("target_not_absolute", "to"));
    }
    let from_day = match &p.from {
        Some(d) => Some(pulse_store::parse_day_text(d.as_str()).ok_or_else(|| DoorError::bad_field("bad_date", "from"))?),
        None => None,
    };
    let dry_run = p.dry_run.unwrap_or(false);
    let running = !dry_run && pulse2_running(env.sys_id);
    let input = env.store.export2x_input(env.user, from_day).map_err(|e| StoreImporter::door_error(&e))?;
    Ok(crate::export_as::Job::Pulse2 {
        to: target,
        data_dir: std::fs::canonicalize(env.data_dir).ok(),
        dry_run,
        pulse2_running: running,
        fail_after,
        input,
    })
}

/// The plain sentence of `import.state` when no old folder could be read (data-format 6.8).
const UNREADABLE_MESSAGE: &str = "Pulse could not read your old Pulse 2 history. The old file was not changed. Pulse started with an empty history. You can import a good copy later.";

pub struct StoreImporter {
    state: ImportState,
    progress: Option<ImportProgress>,
    message: Option<String>,
    skipped: Vec<String>,
    job: Option<ImportJob>,
    first_start: bool,
    /// The folders that were found when the service started.
    sources: Vec<ImportSource>,
    local_app_data: Option<PathBuf>,
    pulse2_running: Pulse2Check,
    /// A test holds the import still while this is true (the door must then answer `importing`).
    hold: Option<Arc<AtomicBool>>,
    /// A test stops the export in the middle after this many rows.
    fail_export_after: Option<u64>,
}

impl Default for StoreImporter {
    fn default() -> Self {
        StoreImporter::new()
    }
}

impl StoreImporter {
    pub fn new() -> StoreImporter {
        StoreImporter {
            state: ImportState::None,
            progress: None,
            message: None,
            skipped: Vec::new(),
            job: None,
            first_start: false,
            sources: Vec::new(),
            local_app_data: None,
            pulse2_running: Box::new(crate::os::pulse2_running),
            hold: None,
            fail_export_after: None,
        }
    }

    /// Where `import.start` and `data.delete_pulse_2` look for the old folders.
    pub fn with_local_app_data(mut self, dir: PathBuf) -> StoreImporter {
        self.local_app_data = Some(dir);
        self
    }

    /// The check that Pulse 2.x runs (a test replaces it).
    pub fn with_pulse2_check(mut self, check: Pulse2Check) -> StoreImporter {
        self.pulse2_running = check;
        self
    }

    /// A test holds every import still while the flag is true.
    #[doc(hidden)]
    pub fn with_hold(mut self, hold: Arc<AtomicBool>) -> StoreImporter {
        self.hold = Some(hold);
        self
    }

    /// A test stops the export in the middle of its transaction.
    #[doc(hidden)]
    pub fn with_export_failure_after(mut self, rows: u64) -> StoreImporter {
        self.fail_export_after = Some(rows);
        self
    }

    /// The old folders of the person now (6.1), or the folders of the start.
    fn current_sources(&self) -> Vec<ImportSource> {
        match &self.local_app_data {
            Some(l) => find_sources(l),
            None => self.sources.iter().filter(|s| s.dir.join(pulse_store::import::OLD_DB_NAME).is_file()).cloned().collect(),
        }
    }

    fn running_now(&self) -> bool {
        self.state == ImportState::Running
    }

    fn begin(&mut self, sources: &[ImportSource], first_start: bool) {
        let job = ImportJob::new(sources);
        self.job = Some(if first_start { job.for_first_start() } else { job });
        self.first_start = first_start;
        self.state = ImportState::Running;
        self.progress = Some(ImportProgress { phase: ImportPhase::Reading, done_rows: 0, total_rows: 0 });
        self.message = None;
    }

    /// The one plain sentence for the person: what each folder said, and the folders that were skipped.
    fn message_of(job: &ImportJob) -> (String, Vec<String>) {
        let report = job.report();
        let mut parts: Vec<String> = report.sources.iter().map(|s| s.message.clone()).collect();
        let skipped: Vec<String> = report.skipped.iter().map(|s| s.label.clone()).collect();
        for s in &skipped {
            parts.push(format!("The old folder \"{s}\" could not be read and was skipped."));
        }
        if parts.is_empty() {
            parts.push("There was no old Pulse 2 data to import.".to_string());
        }
        (parts.join(" "), skipped)
    }

    fn door_error(e: &StoreError) -> DoorError {
        match e {
            StoreError::Pulse2Running { .. } => why("pulse2_running"),
            StoreError::Pulse2FileMissing { .. } => why("file_missing"),
            StoreError::BadArgument(_) => why("target_not_allowed"),
            _ => DoorError::internal(),
        }
    }
}

impl Importer for StoreImporter {
    fn state(&self) -> ImportStateResult {
        ImportStateResult {
            state: self.state,
            progress: if self.running_now() { self.progress.clone() } else { None },
            message: self.message.clone(),
            skipped: if self.skipped.is_empty() { None } else { Some(self.skipped.clone()) },
            pulse2_present: !self.current_sources().is_empty(),
        }
    }

    fn start(&mut self) -> ImportStartResult {
        if self.running_now() {
            return ImportStartResult { sources_found: 0, started: false };
        }
        let sources = self.current_sources();
        if sources.is_empty() {
            return ImportStartResult { sources_found: 0, started: false };
        }
        let n = sources.len() as u32;
        self.begin(&sources, false);
        ImportStartResult { sources_found: n, started: true }
    }

    fn begin_first_start(&mut self, sources: Vec<ImportSource>) -> bool {
        self.sources = sources.clone();
        if sources.is_empty() {
            return false;
        }
        self.begin(&sources, true);
        true
    }

    fn set_sources(&mut self, sources: Vec<ImportSource>) {
        self.sources = sources;
    }

    fn remember_last(&mut self, last: Option<(i64, String)>, skipped: Vec<String>) {
        if let Some((result, message)) = last {
            self.state = if result == 2 { ImportState::Failed } else { ImportState::Done };
            self.message = Some(message);
        }
        self.skipped = skipped;
    }

    fn step(&mut self, env: &mut ImportEnv<'_>) -> StepOutcome {
        if !self.running_now() {
            return StepOutcome::Idle;
        }
        if self.hold.as_ref().is_some_and(|h| h.load(Ordering::SeqCst)) {
            return StepOutcome::Waiting;
        }
        let Some(job) = self.job.as_mut() else {
            self.state = ImportState::None;
            return StepOutcome::Idle;
        };
        let zone = env.zone;
        let offset = |ms: i64| zone.offset_min(ms);
        let ip = ImportParams { user: env.user, now_ms: env.now_ms, offset_at: &offset };
        let first_start = self.first_start;
        match job.step(env.store, &ip) {
            Ok(JobPhase::Finished) => {
                let (message, skipped) = StoreImporter::message_of(job);
                self.message = Some(message);
                self.skipped = skipped;
                self.state = ImportState::Done;
                self.progress = None;
                self.job = None;
                StepOutcome::Done { first_start }
            }
            Ok(phase) => {
                let (done, total) = job.rows();
                let phase = if phase == JobPhase::Reading { ImportPhase::Reading } else { ImportPhase::Converting };
                self.progress = Some(ImportProgress { phase, done_rows: done, total_rows: total });
                StepOutcome::More
            }
            Err(e) => {
                let error = e.to_string();
                let disk_full = e.is_disk_full_at(env.data_dir);
                let unreadable = job.all_unreadable();
                self.skipped = job.report().skipped.iter().map(|s| s.label.clone()).collect();
                self.message = Some(if unreadable { UNREADABLE_MESSAGE.to_string() } else { error.clone() });
                self.state = ImportState::Failed;
                self.progress = None;
                self.job = None;
                StepOutcome::Failed { first_start, unreadable, disk_full, error }
            }
        }
    }

    fn export_for_pulse_2(&mut self, env: &mut ImportEnv<'_>, p: &DataExportForPulse2Params) -> Result<DataExportForPulse2Result, DoorError> {
        let target = match &p.to {
            Some(t) => PathBuf::from(t),
            None => match env.store.pulse2_default_target(env.user) {
                Ok(Some(t)) => PathBuf::from(t),
                Ok(None) => return Err(why("no_target")),
                Err(_) => return Err(DoorError::internal()),
            },
        };
        if !target.is_absolute() {
            return Err(DoorError::bad_field("target_not_absolute", "to"));
        }
        // The data folder of Pulse 3 is never a target.
        let same = |a: &Path, b: &Path| std::fs::canonicalize(a).ok().zip(std::fs::canonicalize(b).ok()).is_some_and(|(x, y)| x == y);
        if same(&target, env.data_dir) || target.join(pulse_store::DB_NAME).exists() {
            return Err(why("target_not_allowed"));
        }
        let from_day = match &p.from {
            Some(d) => Some(pulse_store::parse_day_text(d.as_str()).ok_or_else(|| DoorError::bad_field("bad_date", "from"))?),
            None => None,
        };
        let dry_run = p.dry_run.unwrap_or(false);
        if !target.join(pulse_store::import::OLD_DB_NAME).is_file() {
            return Err(why("file_missing"));
        }
        if !dry_run && (self.pulse2_running)(env.sys_id) {
            return Err(why("pulse2_running"));
        }
        let mut params = Export2xParams::new(env.user, target.clone());
        params.from_day = from_day;
        params.dry_run = dry_run;
        params.fail_after_rows = self.fail_export_after;
        match env.store.export_for_pulse_2(&params) {
            Ok(r) => Ok(DataExportForPulse2Result {
                target: target.to_string_lossy().into_owned(),
                dry_run,
                written: r.written,
                skipped_overlap: r.skipped_overlap,
                not_written: r.not_written,
                undo_copy: r.undo_copy,
            }),
            Err(e) => Err(StoreImporter::door_error(&e)),
        }
    }

    fn export_for_pulse_2_job(&mut self, env: &mut ImportEnv<'_>, p: &DataExportForPulse2Params) -> Result<crate::export_as::Job, DoorError> {
        export_job(env, p, &*self.pulse2_running, self.fail_export_after)
    }

    fn delete_pulse_2(&mut self, env: &mut ImportEnv<'_>) -> Result<DeletePulse2Report, DoorError> {
        let folders: Vec<PathBuf> = self.current_sources().into_iter().map(|s| s.dir).collect();
        if folders.is_empty() {
            return Ok(DeletePulse2Report { folders_deleted: 0, files_deleted: 0 });
        }
        if (self.pulse2_running)(env.sys_id) || folders.iter().any(|f| pulse_store::old_file_is_locked(f)) {
            return Err(why("pulse2_running"));
        }
        match pulse_store::delete_old_folders(&folders, env.data_dir) {
            Ok(d) => Ok(DeletePulse2Report { folders_deleted: d.folders, files_deleted: d.files }),
            Err(e) => Err(StoreImporter::door_error(&e)),
        }
    }
}
