//! The CSV export of the data and the export of the log files (door E.3, `spec/data-format.md` section 13).
//!
//! The service writes as the caller. In user mode the service runs as the caller, so the folder rules are the same
//! code path as in system mode (door E.3): the folder must exist, files are created new and never overwritten, and a
//! folder inside the program folder or the data folder of Pulse is refused.

use super::*;
use super::calls::to_value;
use crate::errors::{CallResult, DoorError};
use pulse_core::time::{floor_div, format_day, MS_PER_DAY};
use pulse_store::UsageTable;
use pulse_types::change::DataExportResult;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

fn local_text(ms: i64, off_min: i32) -> String {
    // 2.x writes `yyyy-MM-ddTHH:mm:ss.fffffff`, with no zone (data-format 13).
    let local = ms + i64::from(off_min) * 60_000;
    let day = floor_div(local, MS_PER_DAY);
    let in_day = local - day * MS_PER_DAY;
    format!(
        "{}T{:02}:{:02}:{:02}.{:07}",
        format_day(day),
        in_day / 3_600_000,
        in_day / 60_000 % 60,
        in_day / 1000 % 60,
        (in_day % 1000) * 10_000
    )
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

/// A name that a person or a program chose (an app, a path, a sound device). A spreadsheet reads a cell that starts with `=`,
/// `+`, `-` or `@` (or a tab or a return) as a formula, so a `'` goes in front. Numbers and times are not
/// names: a negative offset keeps its `-`.
fn csv_name(s: &str) -> String {
    if s.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{s}") } else { s.to_string() }
}

fn csv_line(fields: &[String]) -> String {
    let mut s = fields.iter().map(|f| csv_field(f)).collect::<Vec<_>>().join(",");
    s.push('\n');
    s
}

fn bool_text(b: bool) -> String {
    if b { "True" } else { "False" }.to_string()
}

fn device_type_text(t: Option<i64>) -> &'static str {
    match t {
        Some(1) => "Headphones",
        Some(2) => "Earphones",
        Some(3) => "Headsets",
        Some(4) => "Speakers",
        _ => "Unknown",
    }
}

fn level_text(level: i64) -> &'static str {
    match level {
        1 => "Block",
        2 => "Hide",
        _ => "Warn",
    }
}

/// Create the files new, in the folder, with their text. Nothing is written when one of them exists. It runs on a thread of
/// its own, so it gets the log and not the brain.
pub(super) fn write_new_files(log: &crate::log::Logger, dir: &Path, files: &[(String, Vec<u8>)]) -> Result<(), DoorError> {
    for (name, _) in files {
        if dir.join(name).symlink_metadata().is_ok() {
            return Err(DoorError::bad_params("file_exists"));
        }
    }
    let mut made: Vec<PathBuf> = Vec::new();
    for (name, bytes) in files {
        let path = dir.join(name);
        let opened = OpenOptions::new().write(true).create_new(true).open(&path);
        let result = opened.and_then(|mut f| f.write_all(bytes).and_then(|()| f.flush()));
        match result {
            Ok(()) => made.push(path),
            Err(e) => {
                // Take back what this call made, so that a half export does not stay.
                for p in made {
                    if let Err(re) = std::fs::remove_file(&p) {
                        log.warning(&format!("could not take back an export file: {:?}", re.kind()));
                    }
                }
                return Err(match e.kind() {
                    std::io::ErrorKind::AlreadyExists => DoorError::bad_params("file_exists"),
                    std::io::ErrorKind::PermissionDenied => DoorError::not_allowed("folder_not_writable"),
                    _ => {
                        log.error("could not write an export file", Some(&e));
                        DoorError::internal()
                    }
                });
            }
        }
    }
    Ok(())
}

/// Where the files of an export are made.
pub(crate) enum ExportTarget {
    /// User mode: the service is the caller, so it writes directly into this folder (checked, links resolved).
    Here(PathBuf),
    /// System mode: the folder is named by the caller and is looked at, opened and written only with the rights of the caller
    /// (`export_as`, door E.3 `data.export` steps 1 and 2). Nothing about it is read with the rights of the service.
    AsCaller { folder: String, pulse_folders: Vec<PathBuf> },
}

/// Run a job with the rights of the caller, on the thread of the export. A fault is logged with its note and becomes the error of the door.
pub(super) fn run_job_as_caller(
    log: &crate::log::Logger,
    who: Option<crate::os::Identity>,
    program: Option<PathBuf>,
    job: &crate::export_as::Job,
) -> Result<crate::export_as::Done, DoorError> {
    let Some(who) = who else {
        log.error("an export was asked in system mode with no caller known; it is refused", None);
        return Err(DoorError::internal());
    };
    #[cfg(windows)]
    let _ = program;
    #[cfg(windows)]
    let r = crate::export_as::run_as_caller(&who, job);
    #[cfg(unix)]
    let r = match program.or_else(|| std::env::current_exe().ok()) {
        Some(program) => crate::export_as::run_as_caller(&who, &program, job),
        None => Err(crate::export_as::Fault::internal("the program of the service is not known")),
    };
    r.map_err(|f| {
        if f.kind == crate::export_as::FaultKind::Internal {
            log.error(&format!("an export as the caller failed: {}", f.note), None);
        } else if !f.note.is_empty() {
            log.warning(&format!("an export as the caller: {}", f.note));
        }
        f.door()
    })
}

impl Brain {
    /// The folder of a call in user mode: it exists, it is a folder, and it is not inside the folders of Pulse. `backup.create` uses it too; a
    /// backup holds the data and the key of every user, so it is refused in system mode (door E.3, `backup.create`: user mode only).
    pub(super) fn export_folder(&self, folder: &str) -> Result<PathBuf, DoorError> {
        if self.run_mode != RunMode::User {
            self.log.error("a backup was asked in system mode; it is for user mode only, so it is refused", None);
            return Err(DoorError::internal());
        }
        crate::export_as::check_folder(folder, &crate::export_as::pulse_folders(&self.data_dir)).map_err(|f| f.door())
    }

    /// Where the files of `data.export` and `logs.export` go. User mode: the folder is checked here. System mode: only the text of the path is
    /// looked at here; the folder is checked and written as the caller.
    pub(super) fn export_target(&self, folder: &str) -> Result<ExportTarget, DoorError> {
        if self.run_mode == RunMode::User {
            return self.export_folder(folder).map(ExportTarget::Here);
        }
        if !Path::new(folder).is_absolute() {
            return Err(DoorError::bad_params("folder_not_absolute"));
        }
        Ok(ExportTarget::AsCaller { folder: folder.to_string(), pulse_folders: crate::export_as::pulse_folders(&self.data_dir) })
    }

    /// `data.export`: the four CSV files of 2.x.
    pub(crate) fn export_data(&mut self, folder: &str, m: Moment) -> CallResult {
        let dir = self.export_target(folder)?;
        let uid = self.user.store_id;
        let read = |what: &str, e: pulse_store::StoreError| {
            self.log.error(what, Some(&e));
            DoorError::internal()
        };
        const BOM: &[u8] = b"\xEF\xBB\xBF";
        let apps = self.store.apps().map_err(|e| read("could not read the apps", e))?;
        let all_days = (-1_000_000i64, 4_000_000i64);

        // ScreenTimePeriods.csv: one line for each day.
        let mut screen = String::from("Id,SessionDate,AccumulatedActiveSeconds\n");
        let totals = self.store.day_totals(uid, all_days.0, all_days.1).map_err(|e| read("could not read the daily totals", e))?;
        for (i, r) in totals.iter().enumerate() {
            screen.push_str(&csv_line(&[(i + 1).to_string(), format_day(r.day), (r.screen_ms / 1000).to_string()]));
        }

        let mut app = String::from("Id,AppName,ExecutablePath,StartTime,EndTime,OffsetMinutes\n");
        for r in self
            .store
            .rows_for_range(UsageTable::AppUse, uid, all_days.0, all_days.1)
            .map_err(|e| read("could not read the app rows", e))?
        {
            if r.is_open() {
                continue;
            }
            let path = apps.iter().find(|a| Some(a.id) == r.app_id).map_or("", |a| a.path.as_str());
            app.push_str(&csv_line(&[
                r.id.to_string(),
                csv_name(&r.app_key.clone().unwrap_or_default()),
                csv_name(path),
                local_text(r.start_ms, r.off_min),
                local_text(r.end_ms, r.off_min),
                r.off_min.to_string(),
            ]));
        }

        let mut sound = String::from(
            "Id,StartTime,EndTime,ActualListeningSeconds,HarmfulSeconds,AvgVolume,EstimatedMaxSPL,DeviceName,DeviceType,WasHarmful,OffsetMinutes\n",
        );
        for r in self
            .store
            .rows_for_range(UsageTable::SoundUse, uid, all_days.0, all_days.1)
            .map_err(|e| read("could not read the sound rows", e))?
        {
            let (true, Some(s)) = (!r.is_open(), r.sound) else { continue };
            sound.push_str(&csv_line(&[
                r.id.to_string(),
                local_text(r.start_ms, r.off_min),
                local_text(r.end_ms, r.off_min),
                (s.listen_ms / 1000).to_string(),
                (s.harm_ms / 1000).to_string(),
                format!("{:.4}", s.avg_vol),
                format!("{:.1}", s.max_spl),
                csv_name(&r.audio_name.clone().unwrap_or_default()),
                device_type_text(r.audio_type).to_string(),
                bool_text(s.was_harmful),
                r.off_min.to_string(),
            ]));
        }

        let mut focus = String::from(
            "Id,SessionDate,StartTime,EndTime,PlannedDurationMinutes,EnforcementLevel,Completed,DistractionWarnings,DistractionOverrides,OffsetMinutes\n",
        );
        for r in self
            .store
            .rows_for_range(UsageTable::FocusSession, uid, all_days.0, all_days.1)
            .map_err(|e| read("could not read the focus rows", e))?
        {
            let (true, Some(f)) = (!r.is_open(), r.focus) else { continue };
            focus.push_str(&csv_line(&[
                r.id.to_string(),
                format_day(r.day),
                local_text(r.start_ms, r.off_min),
                local_text(r.end_ms, r.off_min),
                f.planned_min.to_string(),
                level_text(f.level).to_string(),
                bool_text(f.completed),
                f.warnings.to_string(),
                f.overrides.to_string(),
                r.off_min.to_string(),
            ]));
        }

        let files: Vec<(String, Vec<u8>)> = [
            ("ScreenTimePeriods.csv", screen),
            ("AppUsageSessions.csv", app),
            ("SoundUsageSessions.csv", sound),
            ("FocusSessions.csv", focus),
        ]
        .into_iter()
        .map(|(n, text)| {
            let mut bytes = BOM.to_vec();
            bytes.extend_from_slice(text.as_bytes());
            (n.to_string(), bytes)
        })
        .collect();
        let reply = DataExportResult { folder: folder.to_string(), files: files.iter().map(|(n, _)| n.clone()).collect(), written_at: super::stamp(m) };
        self.write_files_later(dir, files, to_value(&reply)?)
    }

    /// `logs.export`: the log files of the last 7 days.
    pub(crate) fn export_logs(&mut self, folder: &str, m: Moment) -> CallResult {
        let dir = self.export_target(folder)?;
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        for p in self.log.files() {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match std::fs::read(&p) {
                Ok(bytes) => files.push((name, bytes)),
                Err(e) => {
                    self.log.error("could not read a log file for the export", Some(&e));
                    return Err(DoorError::internal());
                }
            }
        }
        let reply = DataExportResult { folder: folder.to_string(), files: files.iter().map(|(n, _)| n.clone()).collect(), written_at: super::stamp(m) };
        self.write_files_later(dir, files, to_value(&reply)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// a name that a spreadsheet would read as a formula gets a `'` in front; the other fields stay.
    #[test]
    fn a_name_that_starts_like_a_formula_is_marked() {
        for bad in ["=1+1", "+cmd", "-2", "@SUM(A1)", "\tx", "\rx"] {
            assert_eq!(csv_name(bad), format!("'{bad}"));
        }
        assert_eq!(csv_name("Discord"), "Discord");
        assert_eq!(csv_name(r"C:\Apps\a.exe"), r"C:\Apps\a.exe");
        assert_eq!(csv_name(""), "");
        let line = csv_line(&["7".to_string(), csv_name("=HYPERLINK(\"x\",\"y\")"), "-300".to_string()]);
        assert_eq!(line, "7,\"'=HYPERLINK(\"\"x\"\",\"\"y\"\")\",-300\n");
    }
}
