//! Sound sessions and the hearing alert (port of `CoreLogic/SoundExposureManager.cs`, the device rules of
//! `Services/SoundMonitoringService.cs`).
//!
//! The helper sends a sound sample every 10 s (`sys.sound`). The engine builds sessions from the samples as 2.x
//! does (the "manager" calls: `handle_device_change`, `handle_volume_change`, `check_playback_activity`;
//! `on_sample` is the "monitor" that calls them in the order of `OnDispatcherTimerTick`):
//!
//! - A sample counts as listening only when the peak is above the gate. The average volume is weighted by the
//!   listening time. The level is estimated as the volume times a base value of the device kind. A sample whose
//!   estimated level is at or above the threshold adds to the harmful time and to the continuous harmful time.
//! - The alert fires once per session, when the continuous harmful time reaches 30 minutes.
//! - A silent sample ends the session. A change of the device ends it and starts a new one.
//! - A session is cut at local midnight (a sample that straddles midnight is split there), and at a clock or zone
//!   change. Both re-arm the alert and reset the continuous time.
//! - The 5 minute chunks of 2.x are not copied: a session is one row, opened when the first listening
//!   comes, noted at every sample (with its numbers, so a crash keeps them) and closed when the session ends.
//!
//! Odd rules of 2.x that this port keeps, each tested:
//! - The continuous harmful time does not reset when the volume drops; only the end of the session, a device
//!   change, midnight or a clock change reset it.
//! - Two peak comparisons: a sample is not listening at `peak <= 0.01`, but a session ends only at `peak < 0.01`.
//! - The device type of a session is fixed when the session starts. The override of the person is read for each
//!   new session.
//! - A silent sample first creates a session (when none exists) and then ends it. 2.x saves an empty row for it
//!   every 10 s of silence (the page "sessions today" counts them). This engine writes no row for a session with no
//!   listening, unless `write_empty_rows` is set (a difference from 2.x that the card report names).
//! - The hearing threshold of 2.x is read once at start; here a change of the setting applies at once.

use super::zone::next_local_minute;
use super::{
    wake_at_utc, AlertDraft, AlertOp, Ctx, Out, RowCall, RowDetail, RuleRow, RuleTable, SoundStats,
};
use crate::counting::Moment;
use crate::time::{local_day, local_midnight_utc};
use pulse_sys::SoundSample;
use pulse_types::change::HearingSetParams;
use pulse_types::model::{AlertKind, ClickTarget, DeviceKind, DeviceKindOverride, HearingSettings};
use std::collections::BTreeMap;

/// A sample is listening above this peak (SEM:97,:156; 2.x compares an `f32`).
pub const PEAK_GATE: f32 = 0.01;
/// `ThresholdTime`: 30 minutes of continuous harmful listening (SEM:24).
pub const THRESHOLD_TIME_MS: i64 = 30 * 60_000;
/// The default `ThresholdDb`: 75 (SEM:23).
pub const DEFAULT_THRESHOLD_DB: f64 = 75.0;
/// The elapsed time of a sample is clamped to 30 s, else 10 s (SMS:99-108, `ConsumeElapsedSinceLastSample`).
pub const MAX_ELAPSED_MS: u64 = 30_000;
pub const FALLBACK_ELAPSED_MS: u64 = 10_000;
/// How long after midnight the backup cut waits, so that a sample that straddles midnight can split itself: one
/// sample period.
pub const ROLLOVER_GRACE_MS: i64 = 10_000;

/// The defaults of 2.x: alerts on, 75 dB, detect the device type.
pub fn default_settings() -> HearingSettings {
    HearingSettings {
        alerts_enabled: true,
        threshold_db: DEFAULT_THRESHOLD_DB,
        device_kind_override: DeviceKindOverride::Auto,
        threshold_min_db: pulse_types::model::HEARING_THRESHOLD_MIN_DB,
        threshold_max_db: pulse_types::model::HEARING_THRESHOLD_MAX_DB,
    }
}

/// `GetBaseSPL`: Headphones 100, Earphones 102, Headsets 98, Speakers 90, anything else 95.
pub fn base_spl(kind: DeviceKind) -> f64 {
    match kind {
        DeviceKind::Headphones => 100.0,
        DeviceKind::Earphones => 102.0,
        DeviceKind::Headsets => 98.0,
        DeviceKind::Speakers => 90.0,
        _ => 95.0,
    }
}

/// The word of 2.x for a device kind ("Unknown" for the others).
pub fn device_label(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Headphones => "Headphones",
        DeviceKind::Earphones => "Earphones",
        DeviceKind::Headsets => "Headsets",
        DeviceKind::Speakers => "Speakers",
        _ => "Unknown",
    }
}

/// `IdentifyDeviceType`: a manual override always wins; otherwise the kind is guessed from the friendly name
/// (SMS:182-204). `Other` is "Unknown".
pub fn guess_device_kind(friendly_name: &str, manual: DeviceKindOverride) -> DeviceKind {
    match manual {
        DeviceKindOverride::Headphones => return DeviceKind::Headphones,
        DeviceKindOverride::Earphones => return DeviceKind::Earphones,
        DeviceKindOverride::Headsets => return DeviceKind::Headsets,
        DeviceKindOverride::Speakers => return DeviceKind::Speakers,
        _ => {}
    }
    let name = friendly_name.to_lowercase();
    if name.contains("headphone") || name.contains("beats") || name.contains(" wh-") || name.starts_with("wh-") {
        DeviceKind::Headphones
    } else if name.contains("earphone")
        || name.contains("earbud")
        || name.contains("airpods")
        || name.contains("buds")
        || name.contains(" wf-")
        || name.starts_with("wf-")
    {
        DeviceKind::Earphones
    } else if name.contains("headset") {
        DeviceKind::Headsets
    } else if name.contains("speaker") || name.contains("soundbar") {
        DeviceKind::Speakers
    } else {
        DeviceKind::Other
    }
}

#[derive(Debug, Clone)]
struct Session {
    row: Option<RuleRow>,
    start_mono: u64,
    start_utc: i64,
    off_min: i32,
    day: i64,
    device_name: String,
    device_kind: DeviceKind,
    avg_volume: f64,
    est_max_spl: f64,
    was_harmful: bool,
    harmful_ms: i64,
    listening_ms: i64,
}

impl Session {
    fn end_utc(&self, mono: u64) -> i64 {
        self.start_utc + mono.saturating_sub(self.start_mono) as i64
    }

    fn stats(&self) -> SoundStats {
        SoundStats {
            avg_vol: self.avg_volume,
            max_spl: self.est_max_spl,
            listen_ms: self.listening_ms,
            harm_ms: self.harmful_ms,
            was_harmful: self.was_harmful,
        }
    }
}

/// The session now, for the hearing page and the daily numbers (`SoundExposureManager.CurrentSession`).
#[derive(Debug, Clone, PartialEq)]
pub struct SessionView {
    pub start_utc_ms: i64,
    pub device_name: String,
    pub device_kind: DeviceKind,
    pub stats: SoundStats,
}

#[derive(Debug)]
pub struct Sound {
    hearing: HearingSettings,
    session: Option<Session>,
    alert_raised: bool,
    continuous_ms: i64,
    /// `ThresholdTime`. A field, because the old tests could set it.
    pub threshold_time_ms: i64,
    /// Write a row for a session with no listening, as 2.x does. Off.
    pub write_empty_rows: bool,
    last_sample_mono: Option<u64>,
    last_device: Option<String>,
    next_row: u64,
}

impl Sound {
    pub fn new(hearing: HearingSettings) -> Sound {
        Sound {
            hearing,
            session: None,
            alert_raised: false,
            continuous_ms: 0,
            threshold_time_ms: THRESHOLD_TIME_MS,
            write_empty_rows: false,
            last_sample_mono: None,
            last_device: None,
            next_row: 1,
        }
    }

    pub fn settings(&self) -> &HearingSettings {
        &self.hearing
    }

    /// `hearing.set`.
    pub fn set(&mut self, p: &HearingSetParams) -> HearingSettings {
        if let Some(v) = p.alerts_enabled {
            self.hearing.alerts_enabled = v;
        }
        if let Some(v) = p.threshold_db {
            self.hearing.threshold_db = v;
        }
        if let Some(v) = p.device_kind_override {
            self.hearing.device_kind_override = v;
        }
        self.hearing.clone()
    }

    /// A sound session exists now: `SoundExposureMgr.CurrentSession != null`. This is what 2.x calls
    /// `IsAudioCurrentlyPlaying`, the passive-use rule of screen time (`ActivityDetector`). A session exists from
    /// the first sample with sound (or a device change) until the next silent sample.
    pub fn has_session(&self) -> bool {
        self.session.is_some()
    }

    /// `CurrentSession`, for the hearing page and `GetTodaySoundTotals`.
    pub fn current_session(&self) -> Option<SessionView> {
        self.session.as_ref().map(|s| SessionView {
            start_utc_ms: s.start_utc,
            device_name: s.device_name.clone(),
            device_kind: s.device_kind,
            stats: s.stats(),
        })
    }

    /// The service starts: the first sample counts its time from here (`_lastVolumeSampleTime = Now`).
    pub fn start(&mut self, ctx: &Ctx) {
        self.last_sample_mono = Some(ctx.now.mono_ms);
    }

    // ---- the monitor (SoundMonitoringService) ---------------------------------------------------------------

    /// `OnDispatcherTimerTick` for one sample of the system part.
    pub fn on_sample(&mut self, ctx: &Ctx, s: &SoundSample) -> Out {
        let mut out = Out::default();
        let mut kind = guess_device_kind(&s.device_name, self.hearing.device_kind_override);
        if kind == DeviceKind::Other && self.hearing.device_kind_override == DeviceKindOverride::Auto {
            // Where the system itself knows the kind (macOS, Linux) and the name says nothing, trust the system.
            kind = s.device_kind;
        }
        if self.last_device.as_deref() != Some(s.device_name.as_str()) {
            self.last_device = Some(s.device_name.clone());
            out.merge(self.handle_device_change(ctx, &s.device_name, kind));
        }
        let elapsed = self.consume_elapsed(ctx.now.mono_ms);
        let peak = if s.playing { 1.0 } else { 0.0 };
        out.merge(self.handle_volume_change(ctx, s.level, &s.device_name, kind, peak, elapsed as i64));
        out.merge(self.check_playback_activity(ctx, peak));
        out.next_wake_mono_ms = self.next_wake(ctx);
        out
    }

    /// `ConsumeElapsedSinceLastSample`: the real time since the last sample, 10 s when it is not between 0 and 30 s
    /// (sleep, or the first sample with no start).
    fn consume_elapsed(&mut self, now_mono: u64) -> u64 {
        let elapsed = self.last_sample_mono.map(|l| now_mono.saturating_sub(l));
        self.last_sample_mono = Some(now_mono);
        match elapsed {
            Some(e) if e > 0 && e <= MAX_ELAPSED_MS => e,
            _ => FALLBACK_ELAPSED_MS,
        }
    }

    // ---- the manager (SoundExposureManager) ----------------------------------------------------------------

    /// `HandleDeviceChange`: end the session and start a new one for the new device, with the alert armed.
    pub fn handle_device_change(&mut self, ctx: &Ctx, device_name: &str, kind: DeviceKind) -> Out {
        let mut out = Out::default();
        self.end_current(ctx, &mut out);
        self.session = Some(self.fresh(ctx.now, device_name, kind));
        self.alert_raised = false;
        out
    }

    fn fresh(&self, now: Moment, device_name: &str, kind: DeviceKind) -> Session {
        Session {
            row: None,
            start_mono: now.mono_ms,
            start_utc: now.utc_ms,
            off_min: now.offset_min,
            day: local_day(now.utc_ms, now.offset_min),
            device_name: device_name.to_string(),
            device_kind: kind,
            avg_volume: 0.0,
            est_max_spl: 0.0,
            was_harmful: false,
            harmful_ms: 0,
            listening_ms: 0,
        }
    }

    /// `HandleVolumeChange`. `elapsed_ms` is the real time since the last sample.
    pub fn handle_volume_change(
        &mut self,
        ctx: &Ctx,
        volume: f64,
        device_name: &str,
        kind: DeviceKind,
        peak: f32,
        elapsed_ms: i64,
    ) -> Out {
        let mut out = Out::default();
        if self.session.is_none() {
            out.merge(self.handle_device_change(ctx, device_name, kind));
        }
        // Only count listening time when audio is actually playing.
        if peak <= PEAK_GATE {
            return out;
        }
        let now = ctx.now;
        let mut remaining = elapsed_ms.max(0);
        let today = local_day(now.utc_ms, now.offset_min);
        let started_day = self.session.as_ref().map(|s| s.day);
        if started_day != Some(today) {
            // A sample can straddle midnight: the part before midnight goes to the old day, the rest to the new.
            let boundary = local_midnight_utc(today, now.offset_min);
            let sample_start = now.utc_ms - remaining;
            let before = if boundary > sample_start { boundary - sample_start } else { 0 }.min(remaining);
            self.apply_sample(volume, before, &mut out);
            self.split_current(ctx, boundary, boundary, true, &mut out);
            remaining -= before;
        }
        self.apply_sample(volume, remaining, &mut out);
        self.note(ctx.now, &mut out);
        out
    }

    /// `ApplyListeningSample`.
    fn apply_sample(&mut self, volume: f64, elapsed_ms: i64, out: &mut Out) {
        if elapsed_ms <= 0 {
            return;
        }
        let Some(s) = self.session.as_mut() else { return };
        let prior = s.listening_ms as f64 / 1000.0;
        let added = elapsed_ms as f64 / 1000.0;
        s.avg_volume = if prior <= 0.0 { volume } else { (s.avg_volume * prior + volume * added) / (prior + added) };
        s.listening_ms += elapsed_ms;
        if s.row.is_none() {
            let row = RuleRow { table: RuleTable::SoundUse, n: self.next_row };
            self.next_row += 1;
            s.row = Some(row);
            out.rows.push(open_call(row, s));
        }
        let estimated = volume * base_spl(s.device_kind);
        s.est_max_spl = s.est_max_spl.max(estimated);
        // Harmful: at or above the threshold (`estimatedSPL < ThresholdDb` returns).
        if estimated < self.hearing.threshold_db {
            return;
        }
        s.was_harmful = true;
        s.harmful_ms += elapsed_ms;
        // The continuous time does not reset when the volume drops (odd rule of 2.x).
        self.continuous_ms += elapsed_ms;
        if !self.alert_raised && self.continuous_ms >= self.threshold_time_ms {
            self.alert_raised = true;
            // The alert is shown only if the person has hearing alerts on (`OnHearingThresholdExceeded`).
            if self.hearing.alerts_enabled {
                out.alerts.push(AlertOp::Raise(AlertDraft {
                    kind: AlertKind::Hearing,
                    title_key: "Notify_HearingAlertTitle",
                    body_key: "Notify_HearingAlertBody",
                    args: BTreeMap::new(),
                    click: ClickTarget::Sound,
                    toast: true,
                    sound: true,
                    buttons: Vec::new(),
                }));
            }
        }
    }

    /// Note "last seen" and the numbers of the open row.
    fn note(&self, now: Moment, out: &mut Out) {
        if let Some(s) = &self.session {
            if let Some(row) = s.row {
                out.rows.push(RowCall::Note { row, end_ms: s.end_utc(now.mono_ms), sound: Some(s.stats()), focus: None });
            }
        }
    }

    /// `CheckPlaybackActivity`: a silent sample (`peak < 0.01`) ends the session.
    pub fn check_playback_activity(&mut self, ctx: &Ctx, peak: f32) -> Out {
        let mut out = Out::default();
        if self.session.is_some() && peak < PEAK_GATE {
            self.end_current(ctx, &mut out);
        }
        out
    }

    /// `CheckDayRolloverLocked`: a session that started on an earlier day is cut at local midnight.
    pub fn check_day_rollover(&mut self, ctx: &Ctx) -> Out {
        let mut out = Out::default();
        let today = local_day(ctx.now.utc_ms, ctx.now.offset_min);
        if self.session.as_ref().is_some_and(|s| s.day != today) {
            let boundary = local_midnight_utc(today, ctx.now.offset_min);
            self.split_current(ctx, boundary, boundary, true, &mut out);
        }
        out
    }

    /// `FlushCurrentSession`: a clock or zone change closes the session and starts a new one for the same device at
    /// the new time, so one session cannot straddle two local days.
    pub fn flush_current_session(&mut self, ctx: &Ctx) -> Out {
        let mut out = Out::default();
        if let Some(s) = &self.session {
            let end = s.end_utc(ctx.now.mono_ms);
            self.split_current(ctx, end, ctx.now.utc_ms, true, &mut out);
        }
        out
    }

    /// `Dispose`: the service stops, the session ends.
    pub fn stop(&mut self, ctx: &Ctx) -> Out {
        let mut out = Out::default();
        self.end_current(ctx, &mut out);
        out
    }

    /// `EndCurrentSessionLocked`.
    fn end_current(&mut self, ctx: &Ctx, out: &mut Out) {
        if let Some(s) = self.session.take() {
            let end = s.end_utc(ctx.now.mono_ms);
            self.close_rows(&s, end, out);
            self.alert_raised = false;
            self.continuous_ms = 0;
        }
    }

    /// `SplitCurrentSessionLocked`: close the session at `end_ms` and continue on the same device from
    /// `new_start_utc_ms`.
    fn split_current(&mut self, ctx: &Ctx, end_ms: i64, new_start_utc_ms: i64, reset: bool, out: &mut Out) {
        let Some(prior) = self.session.take() else { return };
        self.close_rows(&prior, end_ms, out);
        let now = ctx.now;
        let mut next = self.fresh(now, &prior.device_name, prior.device_kind);
        next.start_utc = new_start_utc_ms;
        next.start_mono = now.mono_ms.saturating_sub((now.utc_ms - new_start_utc_ms).max(0) as u64);
        next.day = local_day(new_start_utc_ms, now.offset_min);
        self.session = Some(next);
        if reset {
            self.alert_raised = false;
            self.continuous_ms = 0;
        }
    }

    fn close_rows(&mut self, s: &Session, end_ms: i64, out: &mut Out) {
        let end_ms = end_ms.max(s.start_utc);
        match s.row {
            Some(row) => out.rows.push(RowCall::Close { row, end_ms, flags: 0, sound: Some(s.stats()), focus: None }),
            None if self.write_empty_rows => {
                let row = RuleRow { table: RuleTable::SoundUse, n: self.next_row };
                self.next_row += 1;
                out.rows.push(open_call(row, s));
                out.rows.push(RowCall::Close { row, end_ms, flags: 0, sound: Some(s.stats()), focus: None });
            }
            None => {}
        }
    }

    /// The backup cut at midnight, and the answer for the next wake. Call it at every step of the service.
    pub fn evaluate(&mut self, ctx: &Ctx) -> Out {
        let mut out = Out::default();
        if let Some(s) = &self.session {
            let boundary = local_midnight_utc(local_day(ctx.now.utc_ms, ctx.now.offset_min), ctx.now.offset_min);
            if s.day != local_day(ctx.now.utc_ms, ctx.now.offset_min) && ctx.now.utc_ms >= boundary + ROLLOVER_GRACE_MS {
                out.merge(self.check_day_rollover(ctx));
            }
        }
        out.next_wake_mono_ms = self.next_wake(ctx);
        out
    }

    fn next_wake(&self, ctx: &Ctx) -> Option<u64> {
        let s = self.session.as_ref()?;
        let today = local_day(ctx.now.utc_ms, ctx.now.offset_min);
        let cut = if s.day != today {
            // The cut is waiting for the grace time of today's midnight.
            local_midnight_utc(today, ctx.now.offset_min) + ROLLOVER_GRACE_MS
        } else {
            next_local_minute(ctx.now.utc_ms, ctx.zone, 0) + ROLLOVER_GRACE_MS
        };
        Some(wake_at_utc(ctx.now, cut))
    }
}

fn open_call(row: RuleRow, s: &Session) -> RowCall {
    RowCall::Open {
        row,
        start_ms: s.start_utc,
        off_min: s.off_min,
        day: s.day,
        detail: RowDetail::Sound { device_name: s.device_name.clone(), device_kind: s.device_kind },
    }
}
