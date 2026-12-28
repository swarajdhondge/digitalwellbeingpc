//! The real-data the earlier check (the test script): import a copy of a real 2.x data folder into a new
//! file, and write down NUMBERS ONLY: the counts of every table, the day totals compared, the hashes of the old folders
//! before and after. No row, no name and no path of the data is written. It runs inside Windows Sandbox, on a folder
//! that holds the subfolders `Pulse` and `Digital Wellbeing`, mapped read-only.
//!
//!     import_check --src <folder with Pulse and Digital Wellbeing> --work <empty folder for the new file> --out <results folder>

use pulse_store::import::{
    ImportParams, ImportSource, LABEL_DIGITAL_WELLBEING, LABEL_PULSE, OLD_DB_NAME, hash_folder,
};
use pulse_store::{OpenParams, Store};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn arg(name: &str) -> Option<String> {
    let a: Vec<String> = std::env::args().collect();
    a.iter().position(|x| x == name).and_then(|i| a.get(i + 1)).cloned()
}

fn main() {
    let (Some(src), Some(work), Some(out)) = (arg("--src"), arg("--work"), arg("--out")) else {
        eprintln!("usage: import_check --src <folder> --work <folder> --out <folder>");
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

fn run(src: &Path, work: &Path) -> Result<serde_json::Value, String> {
    // Oldest first (data-format 6.6): `Digital Wellbeing`, then `Pulse`.
    let sources: Vec<ImportSource> = [(LABEL_DIGITAL_WELLBEING, "Digital Wellbeing"), (LABEL_PULSE, "Pulse")]
        .into_iter()
        .map(|(label, sub)| ImportSource { label, dir: src.join(sub) })
        .filter(|s| s.dir.join(OLD_DB_NAME).is_file())
        .collect();
    if sources.is_empty() {
        return Err("no old data folder found under --src".to_string());
    }
    let before: Vec<_> = sources.iter().map(|s| hash_folder(&s.dir).map_err(|e| e.to_string())).collect::<Result<_, _>>()?;
    let now_ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
    let mut store = Store::open(work, &OpenParams::new(now_ms, 1, "import-check")).map_err(|e| e.to_string())?;
    let user = store.user_for_system(1, "S-1-5-21-0-0-0-1001", now_ms).map_err(|e| e.to_string())?.id;
    let offset = pulse_service::os::local_offset_min;
    let ip = ImportParams { user, now_ms, offset_at: &offset };
    let t = Instant::now();
    let report = store.import_2x(&sources, &ip).map_err(|e| e.to_string())?;
    let seconds = t.elapsed().as_secs_f64();
    let after: Vec<_> = sources.iter().map(|s| hash_folder(&s.dir).map_err(|e| e.to_string())).collect::<Result<_, _>>()?;
    let proof = store.prove_day_totals(user, &sources).map_err(|e| e.to_string())?;
    let mismatches = store.totals_mismatches().map_err(|e| e.to_string())?;
    let rows = store.table_row_counts().map_err(|e| e.to_string())?;
    let mut balanced = true;
    let mut per_source = Vec::new();
    for (i, s) in report.sources.iter().enumerate() {
        let mut tables = serde_json::Map::new();
        for (name, c) in s.counts.as_object().expect("counts is an object") {
            let g = |k: &str| c[k].as_i64().unwrap_or(0);
            if g("read") != g("carried") + g("quarantined") + g("merged") + g("dropped_by_design") {
                balanced = false;
            }
            tables.insert(name.clone(), c.clone());
        }
        per_source.push(json!({
            "folder": s.label,
            "files_in_folder": before[i].len(),
            "files_equal_before_and_after": before[i] == after[i],
            "result": s.result,
            "message": s.message,
            "counts": tables,
        }));
    }
    let hashes_equal = before == after;
    let pass = hashes_equal && balanced && proof.unexplained_differences() == 0 && mismatches.is_empty();
    Ok(json!({
        "pass": pass,
        "import_seconds": seconds,
        "hashes_of_the_old_folders_equal_before_and_after": hashes_equal,
        "read_equals_carried_plus_quarantined_plus_merged_plus_dropped": balanced,
        "day_totals": {
            "days_compared": proof.days_compared,
            "days_that_differ": proof.single_source_differ + proof.joined_other + proof.extra_days_in_new_file,
            "single_source_days": proof.single_source_days,
            "single_source_days_that_differ": proof.single_source_differ,
            "joined_days_in_both_folders": proof.joined_days,
            "joined_days_equal_to_the_sum": proof.joined_equal_sum,
            "joined_days_equal_to_one_folder": proof.joined_equal_one_source,
            "joined_days_other": proof.joined_other,
            "days_only_in_the_new_file": proof.extra_days_in_new_file,
            "period_rows_per_folder": proof.rows_per_source,
            "period_dates_per_folder": proof.dates_per_source,
            "differing_days_old_ms_new_ms": proof.differences,
        },
        "totals_of_rows_against_totals_in_new_file_differences": mismatches.len(),
        "rows_in_new_file": rows,
        "folders": per_source,
    }))
}
