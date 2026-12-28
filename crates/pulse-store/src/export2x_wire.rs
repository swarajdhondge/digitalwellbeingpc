//! The bytes of an `Export2xInput`, for the short child process that writes the way back as the caller on macOS and Linux (door E.3,
//! `data.export_for_pulse_2`). The service reads the data file with its own rights and sends these bytes down a pipe; the child, which
//! has the rights of the caller and cannot open the data file, reads them and writes into the old folder. Both ends are this crate.
//!
//! Layout: the magic, then the numbers as 8 bytes little endian, texts and lists with a length in front, an optional value with a 0 or 1.

use crate::export2x::Export2xInput;
use crate::types::{AppRow, DayTotalRow, FocusStats, RowId, SoundStats, UsageRow, UsageTable};

const MAGIC: &[u8; 8] = b"P3EXP2\x00\x01";
/// More than this many rows in one list is a wrong input (a year of use is far below it).
const MAX_ROWS: u64 = 50_000_000;

struct W(Vec<u8>);

impl W {
    fn i(&mut self, v: i64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn f(&mut self, v: f64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn b(&mut self, v: bool) {
        self.0.push(u8::from(v));
    }
    fn s(&mut self, v: &str) {
        self.i(v.len() as i64);
        self.0.extend_from_slice(v.as_bytes());
    }
    fn oi(&mut self, v: Option<i64>) {
        self.b(v.is_some());
        if let Some(v) = v {
            self.i(v);
        }
    }
    fn os(&mut self, v: &Option<String>) {
        self.b(v.is_some());
        if let Some(v) = v {
            self.s(v);
        }
    }
}

struct R<'a>(&'a [u8]);

impl R<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], String> {
        if self.0.len() < n {
            return Err("the bytes end too early".to_string());
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn i(&mut self) -> Result<i64, String> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into().map_err(|_| "bad number".to_string())?))
    }
    fn f(&mut self) -> Result<f64, String> {
        Ok(f64::from_le_bytes(self.take(8)?.try_into().map_err(|_| "bad number".to_string())?))
    }
    fn b(&mut self) -> Result<bool, String> {
        Ok(self.take(1)?[0] != 0)
    }
    fn s(&mut self) -> Result<String, String> {
        let n = self.i()?;
        let n = usize::try_from(n).map_err(|_| "bad length".to_string())?;
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| "bad text".to_string())
    }
    fn oi(&mut self) -> Result<Option<i64>, String> {
        if self.b()? { Ok(Some(self.i()?)) } else { Ok(None) }
    }
    fn os(&mut self) -> Result<Option<String>, String> {
        if self.b()? { Ok(Some(self.s()?)) } else { Ok(None) }
    }
    fn count(&mut self) -> Result<usize, String> {
        let n = self.i()?;
        if !(0..=MAX_ROWS as i64).contains(&n) {
            return Err("bad count".to_string());
        }
        Ok(n as usize)
    }
}

fn put_rows(w: &mut W, rows: &[UsageRow]) {
    w.i(rows.len() as i64);
    for r in rows {
        w.i(r.id.dev);
        w.i(r.id.seq);
        w.i(r.user);
        w.i(r.day);
        w.i(r.start_ms);
        w.i(r.end_ms);
        w.i(i64::from(r.off_min));
        w.i(r.flags);
        w.oi(r.app_id);
        w.os(&r.app_key);
        w.os(&r.app_name);
        w.oi(r.site_id);
        w.os(&r.site_host);
        w.oi(r.audio_id);
        w.os(&r.audio_name);
        w.oi(r.audio_type);
        w.b(r.sound.is_some());
        if let Some(s) = r.sound {
            w.f(s.avg_vol);
            w.f(s.max_spl);
            w.i(s.listen_ms);
            w.i(s.harm_ms);
            w.b(s.was_harmful);
        }
        w.b(r.focus.is_some());
        if let Some(f) = r.focus {
            w.i(f.planned_min);
            w.i(f.level);
            w.b(f.completed);
            w.i(f.warnings);
            w.i(f.overrides);
        }
    }
}

fn get_rows(r: &mut R<'_>, table: UsageTable) -> Result<Vec<UsageRow>, String> {
    let n = r.count()?;
    let mut v = Vec::with_capacity(n.min(1 << 16));
    for _ in 0..n {
        let id = RowId { dev: r.i()?, seq: r.i()? };
        let (user, day, start_ms, end_ms) = (r.i()?, r.i()?, r.i()?, r.i()?);
        let off_min = i32::try_from(r.i()?).map_err(|_| "bad offset".to_string())?;
        let flags = r.i()?;
        let (app_id, app_key, app_name) = (r.oi()?, r.os()?, r.os()?);
        let (site_id, site_host) = (r.oi()?, r.os()?);
        let (audio_id, audio_name, audio_type) = (r.oi()?, r.os()?, r.oi()?);
        let sound = if r.b()? {
            Some(SoundStats { avg_vol: r.f()?, max_spl: r.f()?, listen_ms: r.i()?, harm_ms: r.i()?, was_harmful: r.b()? })
        } else {
            None
        };
        let focus = if r.b()? {
            Some(FocusStats { planned_min: r.i()?, level: r.i()?, completed: r.b()?, warnings: r.i()?, overrides: r.i()? })
        } else {
            None
        };
        v.push(UsageRow {
            table,
            id,
            user,
            day,
            start_ms,
            end_ms,
            off_min,
            flags,
            app_id,
            app_key,
            app_name,
            site_id,
            site_host,
            audio_id,
            audio_name,
            audio_type,
            sound,
            focus,
        });
    }
    Ok(v)
}

impl Export2xInput {
    /// The bytes for the child process.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut w = W(MAGIC.to_vec());
        w.i(self.dev);
        w.oi(self.from_day);
        w.i(self.apps.len() as i64);
        for a in &self.apps {
            w.i(a.id);
            w.s(&a.key);
            w.s(&a.name);
            w.s(&a.path);
        }
        for rows in [&self.app, &self.seg, &self.web, &self.sound, &self.focus] {
            put_rows(&mut w, rows);
        }
        w.i(self.totals.len() as i64);
        for t in &self.totals {
            for v in [t.user, t.day, t.dev, t.screen_ms, t.imp_ms, t.segs, t.app_ms, t.web_ms, t.listen_ms, t.harm_ms, t.focus_n, t.focus_ms] {
                w.i(v);
            }
        }
        w.0
    }

    /// Read the bytes of [`Export2xInput::to_bytes`]. A wrong or cut input is an error, never a half input.
    pub fn from_bytes(bytes: &[u8]) -> Result<Export2xInput, String> {
        let mut r = R(bytes);
        if r.take(MAGIC.len())? != MAGIC {
            return Err("these are not the bytes of an export".to_string());
        }
        let dev = r.i()?;
        let from_day = r.oi()?;
        let n = r.count()?;
        let mut apps = Vec::with_capacity(n.min(1 << 16));
        for _ in 0..n {
            apps.push(AppRow { id: r.i()?, key: r.s()?, name: r.s()?, path: r.s()? });
        }
        let app = get_rows(&mut r, UsageTable::AppUse)?;
        let seg = get_rows(&mut r, UsageTable::ScreenSeg)?;
        let web = get_rows(&mut r, UsageTable::WebUse)?;
        let sound = get_rows(&mut r, UsageTable::SoundUse)?;
        let focus = get_rows(&mut r, UsageTable::FocusSession)?;
        let n = r.count()?;
        let mut totals = Vec::with_capacity(n.min(1 << 16));
        for _ in 0..n {
            totals.push(DayTotalRow {
                user: r.i()?,
                day: r.i()?,
                dev: r.i()?,
                screen_ms: r.i()?,
                imp_ms: r.i()?,
                segs: r.i()?,
                app_ms: r.i()?,
                web_ms: r.i()?,
                listen_ms: r.i()?,
                harm_ms: r.i()?,
                focus_n: r.i()?,
                focus_ms: r.i()?,
            });
        }
        if !r.0.is_empty() {
            return Err("the bytes go on after the end".to_string());
        }
        Ok(Export2xInput { dev, from_day, apps, app, seg, web, sound, focus, totals })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(table: UsageTable, seq: i64) -> UsageRow {
        UsageRow {
            table,
            id: RowId { dev: 3, seq },
            user: 1,
            day: 20_000,
            start_ms: 1_700_000_000_000,
            end_ms: 1_700_000_060_000,
            off_min: -330,
            flags: 4,
            app_id: Some(7),
            app_key: Some("chrome".to_string()),
            app_name: Some("Chrome".to_string()),
            site_id: None,
            site_host: Some("example.org".to_string()),
            audio_id: Some(2),
            audio_name: Some("Speakers (é)".to_string()),
            audio_type: Some(4),
            sound: Some(SoundStats { avg_vol: 0.25, max_spl: 71.5, listen_ms: 5000, harm_ms: 100, was_harmful: true }),
            focus: Some(FocusStats { planned_min: 25, level: 1, completed: true, warnings: 2, overrides: 1 }),
        }
    }

    #[test]
    fn the_input_goes_through_the_bytes_and_back() {
        let input = Export2xInput {
            dev: 3,
            from_day: Some(19_990),
            apps: vec![AppRow { id: 7, key: "chrome".to_string(), name: "Chrome".to_string(), path: r"C:\a\chrome.exe".to_string() }],
            app: vec![row(UsageTable::AppUse, 1), row(UsageTable::AppUse, 2)],
            seg: vec![row(UsageTable::ScreenSeg, 3)],
            web: vec![],
            sound: vec![row(UsageTable::SoundUse, 4)],
            focus: vec![row(UsageTable::FocusSession, 5)],
            totals: vec![DayTotalRow { user: 1, day: 20_000, dev: 3, screen_ms: 9, imp_ms: 8, segs: 7, app_ms: 6, web_ms: 5, listen_ms: 4, harm_ms: 3, focus_n: 2, focus_ms: 1 }],
        };
        let bytes = input.to_bytes();
        assert_eq!(Export2xInput::from_bytes(&bytes).unwrap(), input);
        // A cut input and one with extra bytes are refused.
        assert!(Export2xInput::from_bytes(&bytes[..bytes.len() - 1]).is_err());
        let mut more = bytes.clone();
        more.push(0);
        assert!(Export2xInput::from_bytes(&more).is_err());
        assert!(Export2xInput::from_bytes(b"nonsense").is_err());
    }
}
