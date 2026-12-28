//! Group 3: change calls.

use crate::model::*;

// goal.set: the result is `GoalRule`.
req_struct! {
    pub struct GoalSetParams {
        minutes: u32 ;
        notify: bool,
        remind_every_minutes: u32
    }
}

// limit.put: the result is `LimitRule`.
req_struct! {
    pub struct LimitPutParams {
        app: AppKey, daily_minutes: u32 ;
        name: String,
        enabled: bool,
        schedule: TimeWindow,
        enforcement: Enforcement,
        remind_every_minutes: u32
    }
}

// limit.delete
req_struct! { pub struct LimitDeleteParams { app: AppKey ; } }
params_struct! {
    pub struct LimitDeleteResult {
        pub deleted: bool,
    }
}

// break.set: the result is `BreakRule`.
req_struct! {
    pub struct BreakSetParams { ; enabled: bool, interval_minutes: u32, sound: bool }
}

// break.snooze
params_struct! {
    pub struct BreakSnoozeResult {
        /// False when no snooze is left: the reminder is dismissed instead (2.x rule).
        pub snoozed: bool,
        pub snoozes_left: u32,
        pub until: Option<Stamp>,
    }
}

// break.dismiss: the answer has no data (`Empty`).

// winddown.set: the result is `WindDownRule`.
req_struct! {
    pub struct WindDownSetParams {
        ;
        enabled: bool,
        start_minute: u32,
        end_minute: u32,
        show_notification: bool,
        show_visual_cue: bool,
        visual_style: VisualStyle,
        visual_opacity: f64,
        lock: bool
    }
}

// focus.start
req_struct! { pub struct FocusStartParams { ; minutes: u32, enforcement: Enforcement } }
params_struct! {
    /// The same wrapper that `focus.current` uses.
    pub struct FocusStartResult {
        pub session: FocusNow,
    }
}

// focus.stop
params_struct! {
    pub struct FocusStopResult {
        pub session: FocusSessionRow,
    }
}

// focus.allow_app
req_struct! { pub struct FocusAllowAppParams { app: AppKey ; } }
params_struct! {
    pub struct FocusAllowAppResult {
        pub allowed_apps: Vec<AppKey>,
    }
}

// focus.back_to_work ("Back to work" of 2.x: the app warns again at once)
req_struct! { pub struct FocusBackToWorkParams { app: AppKey ; } }
params_struct! {
    pub struct FocusBackToWorkResult {
        pub app: AppKey,
    }
}
// focus.set: the result is `FocusSettings`.
req_struct! {
    pub struct FocusSetParams {
        ;
        enforcement: Enforcement,
        default_minutes: u32,
        block_entertainment: bool,
        allow_work_apps: bool,
        sound_on_complete: bool,
        os_focus_integration: bool
    }
}
// category.set: the result is `CategoryEntry`.
req_struct! { pub struct CategorySetParams { app: AppKey, category: Category ; } }

// hearing.set: the result is `HearingSettings`.
req_struct! {
    pub struct HearingSetParams {
        ;
        alerts_enabled: bool,
        threshold_db: f64,
        device_kind_override: DeviceKindOverride
    }
}

// settings.set: the result is `Settings`.
req_struct! {
    pub struct SettingsSetParams {
        ;
        theme: Theme,
        launch_at_startup: bool,
        close_to_tray: bool,
        close_to_tray_hint_shown: bool,
        language: String,
        update_mode: UpdateMode,
        website_tracking: bool,
        retention_months: u32,
        first_run_completed: bool,
        window_state: String,
        import_notice_closed: bool
    }
}

// data.delete_range: the result is `DeleteReport`.
req_struct! { pub struct DataDeleteRangeParams { from: LocalDate, to: LocalDate, confirmed: bool ; } }

// data.delete_all and data.forget_today: the result is `DeleteReport`.
req_struct! { pub struct DataDeleteParams { confirmed: bool ; } }

// data.export
req_struct! { pub struct DataExportParams { folder: String ; } }
params_struct! {
    pub struct DataExportResult {
        pub folder: String,
        /// The names of the files written, relative to the folder.
        pub files: Vec<String>,
        pub written_at: Stamp,
    }
}

// logs.export: the same parameters and result as `data.export` (the files are the log files).

// backup.create (`spec/data-format.md` section 5.7)
req_struct! { pub struct BackupCreateParams { folder: String ; zip: bool } }
params_struct! {
    pub struct BackupCreateResult {
        /// The new zip file, or the new backup folder, inside `folder`.
        pub path: String,
        /// True: one zip file. False: a plain folder.
        pub zip: bool,
        /// The names of the files inside: the entries of the zip, or the files of the folder.
        pub files: Vec<String>,
        /// The size of the backup in bytes.
        pub bytes: u64,
        pub created_at: Stamp,
        /// The format number of the data file inside (the backup of a newer format is refused by an older Pulse).
        pub format: u32,
    }
}

// backup.restore: the data of a backup replaces the data of the user (`spec/data-format.md` section 5.7)
req_struct! { pub struct BackupRestoreParams { path: String ; } }
params_struct! {
    pub struct BackupRestoreResult {
        /// The path that was restored.
        pub restored_from: String,
        /// True when the backup was made by Pulse 2.x (its data was copied by the importer into a new file).
        pub from_pulse_2: bool,
        /// How many days hold a total after the restore.
        pub days: u32,
        /// The name of the safety copy of the data from before the restore (`safety/<name>` in the data folder).
        pub kept_copy: String,
        pub done_at: Stamp,
    }
}

// data.export_for_pulse_2 (`pulse export --for-pulse-2`, spec/data-format.md section 8)
req_struct! { pub struct DataExportForPulse2Params { ; to: String, from: LocalDate, dry_run: bool } }
params_struct! {
    pub struct DataExportForPulse2Result {
        /// The 2.x data folder that was written (or would be written, for a dry run).
        pub target: String,
        pub dry_run: bool,
        pub written: u64,
        pub skipped_overlap: u64,
        pub not_written: u64,
        /// The undo copy `digital_wellbeing.db.before-pulse3`. null for a dry run, or when nothing was written.
        pub undo_copy: Option<String>,
    }
}

// import.start (stage 2 shows it in the settings screen)
params_struct! {
    pub struct ImportStartResult {
        /// How many old data folders were found for this user and not yet imported.
        pub sources_found: u32,
        /// False when there is nothing to import.
        pub started: bool,
    }
}

// import.light (the move from the light version to the full version, spec/data-format.md section 6.7)
// `move_token`: the one-time token that the elevated install of the move made (`installer/windows/Pulse.wxs`, the property `PULSE_MOVE_TOKEN`). Only a
// call that presents it may let the service remove its own install after a failed move. It is used once and never logged.
req_struct! { pub struct ImportLightParams { ; move_token: String } }

params_struct! {
    pub struct ImportLightResult {
        /// True when the data of the light version is in the file of this PC and every day total was compared and is the same.
        pub moved: bool,
        /// Usage rows that were written.
        pub rows: u64,
        /// Days (one device each) whose totals were compared.
        pub days_compared: u64,
        /// Why not, as one word: `not_full_version` (this service is not the full version), `no_light_data` (no light data
        /// file of the caller was found), `totals_differ` (a day total was not the same, so nothing was moved) or `failed`. null
        /// when `moved` is true.
        pub reason: Option<String>,
        /// One plain sentence in English for the log; the screen has its own texts.
        pub message: String,
    }
}

// data.delete_pulse_2 ("also delete my Pulse 2 data", spec/data-format.md section 5.5)
req_struct! { pub struct DataDeletePulse2Params { confirmed: bool ; } }
params_struct! {
    pub struct DeletePulse2Report {
        pub folders_deleted: u32,
        pub files_deleted: u64,
    }
}

// data.doctor (`pulse doctor`, spec/data-format.md section 3.6)
params_struct! {
    pub struct DoctorCheck {
        /// A short word for the check, for example `quick_check` or `day_totals`.
        pub name: String,
        pub ok: bool,
        /// A short fault text. It never holds an app name, a site or a time of use.
        pub detail: Option<String>,
    }
}
params_struct! {
    pub struct DoctorResult {
        pub ok: bool,
        pub checks: Vec<DoctorCheck>,
    }
}
