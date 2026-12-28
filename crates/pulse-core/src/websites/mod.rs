//! Website time as in 2.x: the site rows (`web_use`) and nothing else. Windows only, opt-in, no extension.
//!
//! A site's time runs only while its browser is the front app and the session is live (not locked, not asleep). As in 2.x
//! there is no idle check: a browser left in front keeps counting (the project notes section 5). The core of the
//! app rows tells this core, after every step, which app is in front (`crate::counting::Core::site_context`), and this core
//! opens a row only when the browser in front is the browser of the last site read.
//!
//! The Windows helper reads the address bar of the front browser every 7 s and reports only the host name, already cut by
//! the 2.x rules ([`host::cut_host`]). A read with no host (no address bar found, an inner page) means "no site now".
//!
//! Like the counting core, this one has no clock, no timer and no thread: every time comes in with the input. It says what to
//! write through [`WebCall`]s. The store adds `day_site` and `day_total.web_ms` when a row closes (data-format 3.6), so no daily
//! call is made here. Rows are cut at local midnight (data-format 4.4), closed at a clock jump or an offset change (4.5) and
//! noted "last seen" every 10 s (4.2): this replaces the 5 minute checkpoint of 2.x, as for the app rows.

pub mod host;

use crate::counting::constants::{CLOCK_JUMP_TOLERANCE_MS, LAST_SEEN_INTERVAL_MS, MAX_SILENCE_MS};
use crate::counting::{flags, AppInfo, Moment, RowRef};
use crate::time::{local_day, local_midnight_utc};
use pulse_types::model::AppKey;

/// What the app core says about the front: the app in front now and whether the person is there. It is made by
/// `Core::site_context` after every step of the counting core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteContext {
    pub at: Moment,
    /// The app in front, or `None` (nothing trackable, locked, or the core is not running).
    pub front: Option<AppInfo>,
    /// The person is there: the session is not locked or asleep, and the person is not away.
    pub active: bool,
    /// The monotonic time at which `active` last went false (the idle notice, never later than `at`). A site row
    /// that ends because the person went away ends here, as the app row does.
    pub end_mono_ms: u64,
}

/// A new site row. `start_ms` is UTC; `off_min` is the offset at the start; `day` is the local day of the start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenWeb {
    pub row: RowRef,
    pub browser: AppInfo,
    pub host: String,
    pub start_ms: i64,
    pub off_min: i32,
    pub day: i64,
}

/// One call for the store, as a value. The daily totals are changed by the store when it closes a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebCall {
    Open(OpenWeb),
    UpdateLastSeen { row: RowRef, end_ms: i64 },
    /// `flags` is zero, `flags::CRASH` or `flags::CLOCK`.
    Close { row: RowRef, end_ms: i64, flags: u32 },
}

/// A site row that a crash left open, as the store reads it at the next start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebStale {
    pub row: RowRef,
    pub start_ms: i64,
    pub last_seen_ms: i64,
}

/// What goes into the site core.
#[derive(Debug, Clone)]
pub enum WebInput {
    /// The front app or the "person is there" state may have changed.
    Context(SiteContext),
    /// The helper read the address bar of a browser. `host` is `None` for "no site".
    Report { at: Moment, browser: AppKey, host: Option<String> },
    /// The setting `track.websites` changed (or the service started).
    SetEnabled { at: Moment, on: bool },
    /// The timer that the core asked for fired.
    Wake(Moment),
    /// The counting core stopped: the open row is closed and nobody is in front until the next `Context`.
    Stop(Moment),
    /// A person deleted today's data. The store deleted the open row; the core opens a new one from now.
    ForgetToday(Moment),
}

/// What comes out of the site core.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WebOutput {
    pub calls: Vec<WebCall>,
    /// The next monotonic moment at which the core must be woken, or `None`.
    pub next_wake_mono_ms: Option<u64>,
}

#[derive(Debug, Clone)]
struct Row {
    row: RowRef,
    browser: AppInfo,
    host: String,
    start_mono: u64,
    start_utc: i64,
    off_min: i32,
    day: i64,
}

impl Row {
    fn end_utc(&self, mono: u64) -> i64 {
        self.start_utc + mono.saturating_sub(self.start_mono) as i64
    }

    fn next_midnight_utc(&self) -> i64 {
        local_midnight_utc(self.day + 1, self.off_min)
    }

    fn cut_mono(&self) -> u64 {
        self.start_mono + (self.next_midnight_utc() - self.start_utc) as u64
    }
}

/// An open row, for tests and the live view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenWebView {
    pub row: RowRef,
    pub browser: AppInfo,
    pub host: String,
    pub start_ms: i64,
    pub off_min: i32,
    pub day: i64,
}

/// The site state machine. See the module text.
#[derive(Debug)]
pub struct WebCore {
    next_ref: u64,
    enabled: bool,
    row: Option<Row>,
    last: Option<Moment>,
    last_note_mono: Option<u64>,
    front: Option<AppInfo>,
    active: bool,
    end_mono: u64,
    /// The last site report of each browser: the browser and the host of its front tab.
    reports: Vec<(AppKey, String)>,
}

impl Default for WebCore {
    fn default() -> Self {
        WebCore::new()
    }
}

impl WebCore {
    /// A new core. Website tracking is off until `WebInput::SetEnabled` says so (2.x has it off by default).
    pub fn new() -> WebCore {
        WebCore {
            next_ref: 1,
            enabled: false,
            row: None,
            last: None,
            last_note_mono: None,
            front: None,
            active: false,
            end_mono: 0,
            reports: Vec::new(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// The open row, if one runs.
    pub fn open_row(&self) -> Option<OpenWebView> {
        self.row.as_ref().map(|r| OpenWebView {
            row: r.row,
            browser: r.browser.clone(),
            host: r.host.clone(),
            start_ms: r.start_utc,
            off_min: r.off_min,
            day: r.day,
        })
    }

    /// Close the rows that a crash left open, each at its last seen time, with the CRASH flag (data-format 4.3).
    pub fn recover(&mut self, rows: &[WebStale]) -> WebOutput {
        let mut out = WebOutput::default();
        for r in rows {
            self.next_ref = self.next_ref.max(r.row.0 + 1);
            out.calls.push(WebCall::Close { row: r.row, end_ms: r.last_seen_ms.max(r.start_ms), flags: flags::CRASH });
        }
        out
    }

    pub fn step(&mut self, input: WebInput) -> WebOutput {
        let mut out = WebOutput::default();
        match input {
            WebInput::Context(c) => {
                let (now, _) = self.advance(c.at, &mut out);
                self.front = c.front;
                self.active = c.active;
                self.end_mono = c.end_mono_ms.min(now.mono_ms);
                self.reconcile(now, &mut out);
            }
            WebInput::Report { at, browser, host } => {
                let (now, _) = self.advance(at, &mut out);
                self.reports.retain(|(b, _)| *b != browser);
                if let Some(h) = host {
                    self.reports.push((browser, h));
                }
                self.end_mono = now.mono_ms;
                self.reconcile(now, &mut out);
            }
            WebInput::SetEnabled { at, on } => {
                let (now, _) = self.advance(at, &mut out);
                self.enabled = on;
                self.end_mono = now.mono_ms;
                self.reconcile(now, &mut out);
            }
            WebInput::Wake(m) => {
                let (now, _) = self.advance(m, &mut out);
                self.reconcile(now, &mut out);
            }
            WebInput::Stop(m) => {
                // The counting core stopped (or the helper left): nobody is in front. The reports stay.
                let (now, _) = self.advance(m, &mut out);
                self.front = None;
                self.active = false;
                self.end_mono = now.mono_ms;
                self.reconcile(now, &mut out);
            }
            WebInput::ForgetToday(m) => {
                let (now, _) = self.advance(m, &mut out);
                // The store deleted the open row with the day: open a new one from now, with no close.
                if let Some(r) = self.row.take() {
                    let row = self.open(r.browser, r.host, now, &mut out);
                    self.row = Some(row);
                    self.last_note_mono = Some(now.mono_ms);
                }
            }
        }
        out.calls = elide_zero_rows(std::mem::take(&mut out.calls));
        out.next_wake_mono_ms = self.next_wake();
        out
    }

    /// The site that should be counting now: all of these must hold.
    fn target(&self) -> Option<(AppInfo, String)> {
        if !self.enabled || !self.active {
            return None;
        }
        let front = self.front.as_ref()?;
        let (_, host) = self.reports.iter().find(|(b, _)| *b == front.key)?;
        Some((front.clone(), host.clone()))
    }

    /// Make the open row match the target.
    fn reconcile(&mut self, now: Moment, out: &mut WebOutput) {
        let target = self.target();
        let same = match (&self.row, &target) {
            (Some(r), Some((b, h))) => r.browser.key == b.key && r.host == *h,
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        if let Some(r) = self.row.take() {
            // The person went away: end where the app row ends. Any other reason: now.
            let end = if self.active { now.mono_ms } else { self.end_mono.max(r.start_mono) };
            self.close(r, end, 0, out);
        }
        if let Some((b, h)) = target {
            let row = self.open(b, h, now, out);
            self.row = Some(row);
            self.last_note_mono = Some(now.mono_ms);
        } else {
            self.last_note_mono = None;
        }
    }

    /// Bring the core to `m`: the silence rule, the midnight cut, a clock jump or an offset change, "last seen".
    fn advance(&mut self, m: Moment, out: &mut WebOutput) -> (Moment, bool) {
        let now = match self.last {
            Some(l) if m.mono_ms < l.mono_ms => l,
            _ => m,
        };
        let mut restarted = false;
        if let Some(r) = self.row.take() {
            let last_mono = self.last.map_or(now.mono_ms, |l| l.mono_ms);
            let mut r = r;
            if now.mono_ms.saturating_sub(last_mono) > MAX_SILENCE_MS {
                // A freeze or a sleep that no event told of: the row ends at the last input, a new one starts now
                // (the same rule as the app row).
                r = self.cut_at_midnight(r, last_mono, out);
                let (b, h) = (r.browser.clone(), r.host.clone());
                self.close(r, last_mono, flags::CLOCK, out);
                r = self.open(b, h, now, out);
                restarted = true;
            }
            r = self.cut_at_midnight(r, now.mono_ms, out);
            if !restarted {
                let drift = match self.last {
                    Some(l) => (now.utc_ms - l.utc_ms) - (now.mono_ms as i64 - l.mono_ms as i64),
                    None => 0,
                };
                if drift.abs() > CLOCK_JUMP_TOLERANCE_MS || r.off_min != now.offset_min {
                    let (b, h) = (r.browser.clone(), r.host.clone());
                    self.close(r, now.mono_ms, flags::CLOCK, out);
                    r = self.open(b, h, now, out);
                    restarted = true;
                }
            }
            if restarted {
                self.last_note_mono = Some(now.mono_ms);
            }
            self.row = Some(r);
        }
        if let (Some(r), Some(n)) = (&self.row, self.last_note_mono) {
            if now.mono_ms >= n + LAST_SEEN_INTERVAL_MS {
                out.calls.push(WebCall::UpdateLastSeen { row: r.row, end_ms: r.end_utc(now.mono_ms) });
                self.last_note_mono = Some(now.mono_ms);
            }
        }
        self.last = Some(now);
        (now, restarted)
    }

    fn cut_at_midnight(&mut self, mut r: Row, now_mono: u64, out: &mut WebOutput) -> Row {
        while r.cut_mono() <= now_mono {
            let cut = r.cut_mono();
            let midnight = r.next_midnight_utc();
            let next = Row {
                row: RowRef(self.next_ref),
                browser: r.browser.clone(),
                host: r.host.clone(),
                start_mono: cut,
                start_utc: midnight,
                off_min: r.off_min,
                day: r.day + 1,
            };
            self.next_ref += 1;
            self.close(r, cut, 0, out);
            out.calls.push(WebCall::Open(OpenWeb {
                row: next.row,
                browser: next.browser.clone(),
                host: next.host.clone(),
                start_ms: next.start_utc,
                off_min: next.off_min,
                day: next.day,
            }));
            r = next;
        }
        r
    }

    fn next_wake(&self) -> Option<u64> {
        let r = self.row.as_ref()?;
        let note = self.last_note_mono.map(|n| n + LAST_SEEN_INTERVAL_MS);
        Some(note.map_or(r.cut_mono(), |n| n.min(r.cut_mono())))
    }

    fn open(&mut self, browser: AppInfo, host: String, at: Moment, out: &mut WebOutput) -> Row {
        let row = RowRef(self.next_ref);
        self.next_ref += 1;
        let day = local_day(at.utc_ms, at.offset_min);
        out.calls.push(WebCall::Open(OpenWeb { row, browser: browser.clone(), host: host.clone(), start_ms: at.utc_ms, off_min: at.offset_min, day }));
        Row { row, browser, host, start_mono: at.mono_ms, start_utc: at.utc_ms, off_min: at.offset_min, day }
    }

    fn close(&mut self, r: Row, end_mono: u64, flags: u32, out: &mut WebOutput) {
        let end = r.end_utc(end_mono.max(r.start_mono));
        out.calls.push(WebCall::Close { row: r.row, end_ms: end, flags });
    }
}

/// A row that opens and closes inside one output with no time between never existed for the store: drop its calls.
/// (The same rule as the counting core.)
fn elide_zero_rows(calls: Vec<WebCall>) -> Vec<WebCall> {
    let mut drop = vec![false; calls.len()];
    for (i, c) in calls.iter().enumerate() {
        let WebCall::Open(o) = c else { continue };
        let close = calls.iter().enumerate().skip(i + 1).find_map(|(j, c2)| match c2 {
            WebCall::Close { row, end_ms, .. } if *row == o.row && *end_ms == o.start_ms => Some(j),
            _ => None,
        });
        if let Some(j) = close {
            drop[i] = true;
            drop[j] = true;
            for (k, c3) in calls.iter().enumerate() {
                if matches!(c3, WebCall::UpdateLastSeen { row, .. } if *row == o.row) {
                    drop[k] = true;
                }
            }
        }
    }
    calls.into_iter().zip(drop).filter(|(_, d)| !d).map(|(c, _)| c).collect()
}
