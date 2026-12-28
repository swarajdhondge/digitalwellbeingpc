//! The numbers that the intent the earlier check asks for, computed in a way that does not use the importer's own
//! row handling: the day total of every day in the old file(s) against the new file, and the row counts of the new file.

use std::collections::BTreeMap;
use std::fs;

use rusqlite::types::Value;

use super::old;
use super::parse::{T_PERIOD, columns_of, int, text};
use super::{IMPORT_TMP, ImportSource};
use crate::civil::parse_day_text;
use crate::error::{Result, sql};
use crate::store::Store;

/// The day totals of the old folders against `day_total.imp_ms` of the new file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DayProof {
    /// Dates that have a first `ScreenTimePeriod` row in at least one old folder.
    pub days_compared: i64,
    /// Dates that one old folder alone has, and how many of them differ in the new file (must be 0).
    pub single_source_days: i64,
    pub single_source_differ: i64,
    /// Dates that more than one old folder has (data-format 6.6): the new file holds the sum when both folders counted
    /// different parts of the day, one folder's number when the other folder's day was kept aside or merged.
    pub joined_days: i64,
    pub joined_equal_sum: i64,
    pub joined_equal_one_source: i64,
    pub joined_other: i64,
    /// Days of the new file that have screen time from an import and no date in any old folder (must be 0).
    pub extra_days_in_new_file: i64,
    /// For each folder: the rows of its `ScreenTimePeriod` table and the dates among them (numbers, to find a cause).
    pub rows_per_source: Vec<i64>,
    pub dates_per_source: Vec<i64>,
    /// The days that differ, as `(ms in the old folders, ms in the new file)` (at most 20).
    pub differences: Vec<(i64, i64)>,
}

impl DayProof {
    /// Days where the new file does not equal the old folders, not counting the joined days that 6.6 explains.
    pub fn unexplained_differences(&self) -> i64 {
        self.single_source_differ + self.joined_other + self.extra_days_in_new_file
    }
}

impl Store {
    /// Read the old folders again (nothing in them is changed) and compare the day total of every date, as 2.x reads it
    /// (the row with the lowest `Id` of a date), with `day_total.imp_ms` of the new file.
    pub fn prove_day_totals(&self, user: i64, sources: &[ImportSource]) -> Result<DayProof> {
        let scratch = self.dir.join(IMPORT_TMP);
        let mut per_date: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
        let (mut rows_per_source, mut dates_per_source) = (Vec::new(), Vec::new());
        for (i, s) in sources.iter().enumerate() {
            let Some(db) = old::open_old(s.label, &s.dir, &scratch, &format!("proof-{}-{i}", std::process::id()))? else {
                continue;
            };
            let rows: Vec<Vec<Value>> = old::read_table(s.label, &db.conn, T_PERIOD, columns_of(T_PERIOD))?.unwrap_or_default();
            let mut first: BTreeMap<i64, i64> = BTreeMap::new();
            rows_per_source.push(rows.len() as i64);
            for r in &rows {
                if let Some(day) = parse_day_text(&text(&r[1])) {
                    let secs = int(&r[4]).unwrap_or(0);
                    first.entry(day).or_insert(secs); // rows come in Id order: the first row of a date
                }
            }
            dates_per_source.push(first.len() as i64);
            for (day, secs) in first {
                per_date.entry(day).or_default().push(secs * 1000);
            }
            let _ = db.cleanup();
        }
        let _ = fs::remove_dir(&scratch);
        let got: BTreeMap<i64, i64> = self.day_totals(user, i64::MIN / 4, i64::MAX / 4)?.into_iter().map(|t| (t.day, t.imp_ms)).collect();
        let mut p = DayProof { days_compared: per_date.len() as i64, rows_per_source, dates_per_source, ..DayProof::default() };
        for (day, v) in &per_date {
            let have = got.get(day).copied().unwrap_or(0);
            if v.len() == 1 {
                p.single_source_days += 1;
                if have != v[0] {
                    p.single_source_differ += 1;
                    if p.differences.len() < 20 {
                        p.differences.push((v[0], have));
                    }
                }
            } else {
                p.joined_days += 1;
                if have == v.iter().sum::<i64>() {
                    p.joined_equal_sum += 1;
                } else if v.contains(&have) {
                    p.joined_equal_one_source += 1;
                } else {
                    p.joined_other += 1;
                }
            }
        }
        p.extra_days_in_new_file = got.iter().filter(|(d, ms)| **ms > 0 && !per_date.contains_key(d)).count() as i64;
        Ok(p)
    }

    /// The number of rows of every table of the new file (a quick look).
    pub fn table_row_counts(&self) -> Result<BTreeMap<String, i64>> {
        let names: Vec<String> = {
            let mut st = self
                .conn
                .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
                .map_err(sql("list the tables"))?;
            let rows = st.query_map([], |r| r.get::<_, String>(0)).map_err(sql("list the tables"))?;
            rows.collect::<std::result::Result<_, _>>().map_err(sql("list the tables"))?
        };
        let mut out = BTreeMap::new();
        for n in names {
            let c: i64 = self.conn.query_row(&format!("SELECT count(*) FROM \"{n}\""), [], |r| r.get(0)).map_err(sql("count rows"))?;
            out.insert(n, c);
        }
        Ok(out)
    }
}
