//! The real-data the earlier check (the test script): make a Pulse 2.x backup zip from a copy of a real 2.x
//! data folder, restore it into a new Pulse 3 file the way `backup.restore` does, and write down NUMBERS ONLY: the days
//! compared and the days that differ. No row, no name and no path of the data is written. It runs inside Windows Sandbox on a
//! folder that holds the subfolder `Pulse`, mapped read-only.
//!
//! The zip is made as 2.x makes it (`BackupService.CreateBackup`): the database through SQLite's online backup call, the
//! `settings.json` when it is there, and a `manifest.json` with `AppVersion` and `CreatedUtc`, in one zip with the three names
//! at the top. It is made by this program, not by the 2.x application.
//!
//!     restore_check --src <folder with Pulse> --work <empty folder> --out <results folder>

use pulse_store::import::{ImportSource, LABEL_PULSE, OLD_DB_NAME, hash_folder};
use pulse_store::{BackupKind, OpenParams, Store};
use rusqlite::{Connection, OpenFlags, backup};
use serde_json::json;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const KEY: [u8; 32] = [0x5a; 32];

fn arg(name: &str) -> Option<String> {
    let a: Vec<String> = std::env::args().collect();
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1)).cloned()
}

fn main() {
    let (Some(src), Some(work), Some(out)) = (arg("--src"), arg("--work"), arg("--out")) else {
        eprintln!("usage: restore_check --src <folder> --work <folder> --out <folder>");
        std::process::exit(2);
    };
    let (src, work, out) = (PathBuf::from(src), PathBuf::from(work), PathBuf::from(out));
    std::fs::create_dir_all(&out).expect("make the results folder");
    let result = run(&src, &work);
    let text = match &result {
        Ok(v) => serde_json::to_string_pretty(v).expect("json"),
        Err(e) => json!({ "pass": false, "error": e }).to_string(),
    };
    std::fs::write(out.join("result.json"), format!("{text}\n")).expect("write the result");
    println!("{text}");
    std::process::exit(if result.is_ok() { 0 } else { 1 });
}

/// The ISO text of a UTC moment, as.NET writes `DateTime.UtcNow` into JSON.
fn iso_utc(ms: i64) -> String {
    let (y, m, d) = pulse_store::civil_from_days(ms.div_euclid(86_400_000));
    let t = ms.rem_euclid(86_400_000);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:07}Z", t / 3_600_000, t / 60_000 % 60, t / 1000 % 60, (t % 1000) * 10_000)
}

/// What `BackupService.CreateBackup` does with a 2.x folder: the zip next to `work`.
fn make_2x_backup(old: &Path, work: &Path, now_ms: i64) -> Result<PathBuf, String> {
    let e = |what: &str, x: &dyn std::fmt::Display| format!("{what}: {x}");
    // The old folder is read-only: SQLite works on a private copy of the file and its side files, as the importer does.
    let copy = work.join("old-copy");
    std::fs::create_dir_all(&copy).map_err(|x| e("make the copy folder", &x))?;
    for entry in std::fs::read_dir(old).map_err(|x| e("read the old folder", &x))? {
        let entry = entry.map_err(|x| e("read the old folder", &x))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(OLD_DB_NAME) || name == "settings.json" {
            std::fs::copy(entry.path(), copy.join(&name)).map_err(|x| e("copy an old file", &x))?;
        }
    }
    let staging = work.join("staging");
    std::fs::create_dir_all(&staging).map_err(|x| e("make the staging folder", &x))?;
    {
        let from = Connection::open_with_flags(copy.join(OLD_DB_NAME), OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|x| e("open the old file", &x))?;
        let mut to = Connection::open(staging.join(OLD_DB_NAME)).map_err(|x| e("make the backup file", &x))?;
        let bk = backup::Backup::new(&from, &mut to).map_err(|x| e("start the backup", &x))?;
        bk.run_to_completion(256, Duration::from_millis(0), None).map_err(|x| e("run the backup", &x))?;
    }
    let settings = copy.join("settings.json");
    let manifest = format!("{{\"AppVersion\":\"2.6.0.0\",\"CreatedUtc\":\"{}\"}}", iso_utc(now_ms));
    let zip_path = work.join("pulse-backup-2.x.zip");
    let mut zw = ZipWriter::new(std::fs::File::create(&zip_path).map_err(|x| e("make the zip", &x))?);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    zw.start_file(OLD_DB_NAME, opts).map_err(|x| e("zip the database", &x))?;
    zw.write_all(&std::fs::read(staging.join(OLD_DB_NAME)).map_err(|x| e("read the backup file", &x))?).map_err(|x| e("zip the database", &x))?;
    if settings.is_file() {
        zw.start_file("settings.json", opts).map_err(|x| e("zip the settings", &x))?;
        zw.write_all(&std::fs::read(&settings).map_err(|x| e("read the settings", &x))?).map_err(|x| e("zip the settings", &x))?;
    }
    zw.start_file("manifest.json", opts).map_err(|x| e("zip the manifest", &x))?;
    zw.write_all(manifest.as_bytes()).map_err(|x| e("zip the manifest", &x))?;
    zw.finish().map_err(|x| e("finish the zip", &x))?;
    Ok(zip_path)
}

fn run(src: &Path, work: &Path) -> Result<serde_json::Value, String> {
    let old = src.join("Pulse");
    if !old.join(OLD_DB_NAME).is_file() {
        return Err("no Pulse folder with a 2.x database under --src".to_string());
    }
    let before = hash_folder(&old).map_err(|e| e.to_string())?;
    let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let zip = make_2x_backup(&old, work, now_ms)?;
    let zip_bytes = std::fs::metadata(&zip).map(|m| m.len()).unwrap_or(0);

    // A live file with a day of its own and a fixed key (the same for the zip step: only the key of the live file is used).
    let live = work.join("live");
    let params = OpenParams::new(now_ms, 1, "restore-check").with_fixed_key(KEY);
    let mut store = Store::open(&live, &params).map_err(|e| e.to_string())?;
    let sys_id = "S-1-5-21-0-0-0-1001";
    store.user_for_system(1, sys_id, now_ms).map_err(|e| e.to_string())?;
    let manifest = pulse_store::read_manifest(&zip).ok_or("the manifest of the zip does not read")?;

    let offset = pulse_service::os::local_offset_min;
    let job = store.stage_job();
    let input = pulse_store::StageInput { sys_kind: 1, sys_id, now_ms, os: 1, app_version: "restore-check", offset_at: &offset };
    let staged = job.run(&zip, &input).map_err(|e| e.to_string())?;
    if staged.kind != BackupKind::Pulse2 {
        return Err("the zip was not read as a Pulse 2.x backup".to_string());
    }
    store.keep_before_restore(now_ms + 1).map_err(|e| e.to_string())?;
    let done = store.restore_staged(&staged.path, "restore-check").map_err(|e| e.to_string())?;
    let user_after = store.user_for_system(1, sys_id, now_ms + 2).map_err(|e| e.to_string())?.id;
    // The days of the restored file against the day rows of the 2.x database inside the zip (the importer's own proof).
    let proof_source = ImportSource { label: LABEL_PULSE, dir: work.join("staging") };
    let proof = store.prove_day_totals(user_after, &[proof_source]).map_err(|e| e.to_string())?;
    let mismatches = store.totals_mismatches().map_err(|e| e.to_string())?;
    let after = hash_folder(&old).map_err(|e| e.to_string())?;
    let differ = proof.single_source_differ + proof.joined_other + proof.extra_days_in_new_file;
    let pass = before == after && proof.unexplained_differences() == 0 && differ == 0 && mismatches.is_empty() && done.days > 0;
    Ok(json!({
        "pass": pass,
        "zip_bytes": zip_bytes,
        "manifest_read": { "format": manifest.format, "version": manifest.app_version },
        "days_in_restored_file": done.days,
        "day_totals": {
            "days_compared": proof.days_compared,
            "days_that_differ": differ,
            "unexplained_differences": proof.unexplained_differences(),
        },
        "totals_of_rows_against_totals_in_new_file_differences": mismatches.len(),
        "hashes_of_the_old_folder_equal_before_and_after": before == after,
    }))
}
