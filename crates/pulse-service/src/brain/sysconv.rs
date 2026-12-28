//! The calls of the helper (`sys.*`) as events of the system part contract (`pulse-sys`), and back. The counting
//! core and the rule engines take `SysEvent`; the door speaks JSON.

use pulse_sys::{EventTimes, FrontApp, SessionKind, SoundSample, SysEvent, SysEventKind};
use pulse_types::helper::*;
use pulse_types::model::*;

pub fn times(at: &Stamp, mono_ms: u64) -> EventTimes {
    EventTimes { wall: at.clone(), mono_ms }
}

fn front_of(report: &Option<FrontAppReport>) -> FrontApp {
    match report {
        None => FrontApp::Nothing,
        Some(f) => FrontApp::App { app: f.app.clone(), name: f.name.clone(), fullscreen: f.fullscreen, path: f.path.clone() },
    }
}

pub fn front_app(p: &SysFrontAppParams) -> SysEvent {
    SysEvent { at: times(&p.at, p.mono_ms), kind: SysEventKind::FrontAppChanged(front_of(&p.front_app)) }
}

pub fn front_from_safety_check(p: &SysSafetyCheckParams) -> pulse_sys::Timed<FrontApp> {
    pulse_sys::Timed { at: times(&p.at, p.mono_ms), value: front_of(&p.front_app) }
}

pub fn idle_notice(p: &SysIdleNoticeParams) -> Option<SysEvent> {
    let kind = match p.state {
        IdleState::Idle => SysEventKind::IdleThresholdPassed { seconds: p.threshold_s },
        IdleState::Active => SysEventKind::InputReturned,
        _ => return None,
    };
    Some(SysEvent { at: times(&p.at, p.mono_ms), kind })
}

pub fn session(p: &SysSessionParams) -> Option<SysEvent> {
    let kind = match p.event {
        SessionEvent::Lock => SessionKind::Locked,
        SessionEvent::Unlock => SessionKind::Unlocked,
        SessionEvent::Sleep => SessionKind::GoingToSleep,
        SessionEvent::Wake => SessionKind::WokeUp,
        SessionEvent::SignOut => SessionKind::SigningOut,
        SessionEvent::ClockChange => SessionKind::ClockChanged { delta_ms: p.clock_delta_ms },
        SessionEvent::ZoneChange => SessionKind::TimeZoneChanged,
        SessionEvent::RemoteConnect => SessionKind::RemoteConnected,
        SessionEvent::RemoteDisconnect => SessionKind::RemoteDisconnected,
        _ => return None,
    };
    Some(SysEvent { at: times(&p.at, p.mono_ms), kind: SysEventKind::Session(kind) })
}

pub fn sound(p: &SysSoundParams) -> SysEvent {
    SysEvent {
        at: times(&p.at, p.mono_ms),
        kind: SysEventKind::Sound(SoundSample {
            level: p.level,
            playing: p.playing,
            device_name: p.device_name.clone(),
            device_kind: p.device_kind,
            playing_apps: p.playing_apps.clone(),
        }),
    }
}

pub fn alert_clicked(p: &SysAlertClickedParams) -> SysEvent {
    SysEvent {
        at: times(&p.at, p.mono_ms),
        kind: SysEventKind::AlertClicked { alert_id: p.alert_id.clone(), kind: p.kind, click: p.click, button: p.button.clone() },
    }
}
