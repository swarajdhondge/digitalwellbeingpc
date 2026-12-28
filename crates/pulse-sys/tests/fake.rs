use pulse_sys::fake::script::Script;
use pulse_sys::fake::{FakeSystemPart, Lose};
use pulse_sys::*;
use pulse_types::helper::*;
use pulse_types::model::*;

const BASE: i64 = 1_797_000_000_000;

fn app(id: &str) -> AppKey {
    AppKey::new(id).unwrap()
}

fn drain(f: &mut FakeSystemPart) -> Vec<SysEvent> {
    let mut v = Vec::new();
    while let Some(e) = f.poll_event() {
        v.push(e);
    }
    v
}

fn times(mono: u64, wall: i64, off: i32) -> EventTimes {
    EventTimes { wall: Stamp { utc_ms: wall, offset_min: off }, mono_ms: mono }
}

#[test]
fn every_item_has_an_entry() {
    let mut f = FakeSystemPart::from_text("").unwrap();
    let list = f.start().unwrap();
    for item in SysItem::ALL {
        assert!(list.entries().iter().any(|(i, _)| i == item), "{} has no entry", item.name());
    }
    // A list with a gap cannot be built.
    let mut entries: Vec<_> = SysItem::ALL.iter().map(|i| (*i, Capability::Yes)).collect();
    entries.retain(|(i, _)| *i != SysItem::GreyScreen);
    assert!(CapabilityList::from_entries(entries).unwrap_err().contains("screen_grey is missing"));
    // The door list and this list are the same list: one for one, with the same names.
    let door = list.to_door();
    for item in SysItem::ALL {
        let d = item.door_item();
        assert!(door.iter().any(|e| e.item == d), "{} is not in the door list", item.name());
        assert_eq!(item.name(), d.wire_name());
    }
    assert_eq!(door.len(), SysItem::ALL.len());
    // The door has one item more than the system part: `websites`, which the service answers itself (website time, Windows only).
    assert_eq!(CapabilityItem::ALL.len(), SysItem::ALL.len() + 1);
    for d in CapabilityItem::ALL.iter().filter(|d| **d != CapabilityItem::Websites) {
        assert!(SysItem::ALL.iter().any(|i| i.door_item() == *d), "{} has no item in pulse-sys", d.wire_name());
    }
}

#[test]
fn door_list_carries_reasons() {
    let f = FakeSystemPart::from_text("")
        .unwrap()
        .with_capability(SysItem::FrontAppEvent, Capability::Limited { reason: "The add-on is off.".into(), missing: "the Pulse add-on".into() })
        .with_capability(SysItem::Tray, Capability::No);
    let mut f = f;
    let door = f.start().unwrap().to_door();
    let front = door.iter().find(|e| e.item == CapabilityItem::FrontAppEvents).unwrap();
    assert_eq!(front.state, CapabilityState::Limited);
    assert_eq!(front.reason.as_deref(), Some("The add-on is off."));
    assert_eq!(front.missing.as_deref(), Some("the Pulse add-on"));
    let tray = door.iter().find(|e| e.item == CapabilityItem::Tray).unwrap();
    assert_eq!(tray.state, CapabilityState::No);
    // The contract gives `no` no reason and nothing missing (the service may add a reason later).
    assert!(tray.reason.is_none() && tray.missing.is_none());
}

/// The card test: a script of 120 events replays in order with the given times.
#[test]
fn replays_a_script_of_120_events_in_order() {
    let mut text = String::from("# a generated day\n");
    let mut expected = Vec::new();
    for i in 0..120u64 {
        let mono = 1_000 + i * 7_000;
        let wall = BASE + (mono as i64) + 5_000; // the wall clock is 5 s ahead of the monotonic clock
        let off = 60;
        let head = format!("at {mono} wall {wall} off {off}");
        let at = times(mono, wall, off);
        match i % 4 {
            0 => {
                text += &format!("{head} front app{i} \"App number {i}\"\n");
                expected.push(SysEvent {
                    at,
                    kind: SysEventKind::FrontAppChanged(FrontApp::App {
                        app: app(&format!("app{i}")),
                        name: format!("App number {i}"),
                        fullscreen: false,
                        path: None,
                    }),
                });
            }
            1 => {
                text += &format!("{head} sound 0.5 1 speakers app{}\n", i - 1);
                expected.push(SysEvent {
                    at,
                    kind: SysEventKind::Sound(SoundSample {
                        level: 0.5,
                        playing: true,
                        device_name: "fake speakers".into(),
                        device_kind: DeviceKind::Speakers,
                        playing_apps: vec![app(&format!("app{}", i - 1))],
                    }),
                });
            }
            2 => {
                text += &format!("{head} session locked\n");
                expected.push(SysEvent { at, kind: SysEventKind::Session(SessionKind::Locked) });
            }
            _ => {
                text += &format!("{head} session unlocked\n");
                expected.push(SysEvent { at, kind: SysEventKind::Session(SessionKind::Unlocked) });
            }
        }
    }
    let mut f = FakeSystemPart::from_text(&text).unwrap();
    f.start().unwrap();
    f.advance_to(10_000_000);
    let got = drain(&mut f);
    assert_eq!(got.len(), 120);
    assert_eq!(got, expected);
}

fn idle_script() -> String {
    format!(
        "at 10000 wall {w0} off 60 input\n\
         at 700000 wall {w1} off 60 input\n",
        w0 = BASE + 10_000,
        w1 = BASE + 700_000
    )
}

#[test]
fn idle_notices_come_from_input_and_thresholds() {
    let mut f = FakeSystemPart::from_text(&idle_script()).unwrap();
    f.start().unwrap();
    f.register_idle_thresholds(&[300, 600]).unwrap();
    f.advance_to(309_999);
    assert!(drain(&mut f).is_empty());
    f.advance_to(800_000);
    assert_eq!(
        drain(&mut f),
        vec![
            SysEvent { at: times(310_000, BASE + 310_000, 60), kind: SysEventKind::IdleThresholdPassed { seconds: 300 } },
            SysEvent { at: times(610_000, BASE + 610_000, 60), kind: SysEventKind::IdleThresholdPassed { seconds: 600 } },
            SysEvent { at: times(700_000, BASE + 700_000, 60), kind: SysEventKind::InputReturned },
        ]
    );
}

#[test]
fn idle_input_before_a_threshold_gives_no_notice() {
    let text = format!(
        "at 10000 wall {} off 0 input\nat 200000 wall {} off 0 input\n",
        BASE + 10_000,
        BASE + 200_000
    );
    let mut f = FakeSystemPart::from_text(&text).unwrap();
    f.register_idle_thresholds(&[300]).unwrap();
    f.advance_to(499_999);
    assert!(drain(&mut f).is_empty()); // the second input moved the threshold to 500 s
    f.advance_to(500_000);
    assert_eq!(drain(&mut f).len(), 1);
}

#[test]
fn thresholds_registered_late_still_give_the_right_notices() {
    let mut f = FakeSystemPart::from_text(&idle_script()).unwrap();
    f.advance_to(650_000); // the input at 10 s is long past; nobody registered a threshold
    assert!(drain(&mut f).is_empty());
    f.register_idle_thresholds(&[300, 600, 900]).unwrap();
    let got = drain(&mut f);
    assert_eq!(
        got,
        vec![
            SysEvent { at: times(310_000, BASE + 310_000, 60), kind: SysEventKind::IdleThresholdPassed { seconds: 300 } },
            SysEvent { at: times(610_000, BASE + 610_000, 60), kind: SysEventKind::IdleThresholdPassed { seconds: 600 } },
        ]
    );
    // Registering again (a service that restarted) sends the notices that are due again.
    f.register_idle_thresholds(&[300, 600, 900]).unwrap();
    assert_eq!(drain(&mut f), got);
    f.advance_to(800_000);
    let rest = drain(&mut f);
    assert_eq!(rest.len(), 1); // input returned at 700 s; 900 never passed
    assert_eq!(rest[0].kind, SysEventKind::InputReturned);
}

#[test]
fn queries_between_two_lines_give_the_earlier_state() {
    let text = format!(
        "at 1000 wall {a} off 60 front code \"Visual Studio Code\"\n\
         at 5000 wall {b} off 60 front none\n\
         at 9000 wall {c} off 120 front chrome \"Chrome\" fullscreen\n",
        a = BASE + 1000,
        b = BASE + 5000,
        c = BASE + 9000
    );
    let mut f = FakeSystemPart::from_text(&text).unwrap();
    f.advance_to(3_000);
    let q = f.front_app_now().unwrap();
    assert_eq!(q.at, times(3_000, BASE + 3_000, 60));
    assert_eq!(
        q.value,
        FrontApp::App { app: app("code"), name: "Visual Studio Code".into(), fullscreen: false, path: None }
    );
    f.advance_to(8_999);
    assert_eq!(f.front_app_now().unwrap().value, FrontApp::Nothing);
    f.advance_to(9_000);
    assert!(matches!(f.front_app_now().unwrap().value, FrontApp::App { fullscreen: true, .. }));
    // The local offset for a UTC moment comes from the line before it.
    assert_eq!(f.local_offset(BASE + 4_000).unwrap(), 60);
    assert_eq!(f.local_offset(BASE + 9_500).unwrap(), 120);
    assert_eq!(f.local_offset(BASE - 1).unwrap(), 60);
}

#[test]
fn idle_seconds_query_counts_from_the_last_input() {
    let mut f = FakeSystemPart::from_text(&idle_script()).unwrap();
    f.advance_to(75_500);
    assert_eq!(f.idle_seconds_now().unwrap().value, 65);
    let mut f = FakeSystemPart::from_text(&idle_script()).unwrap().with_capability(SysItem::IdleSecondsQuery, Capability::No);
    f.advance_to(75_500);
    assert_eq!(f.idle_seconds_now().unwrap_err(), SysError::NotSupported(SysItem::IdleSecondsQuery));
}

fn three_front_lines() -> String {
    format!(
        "at 1000 wall {a} off 0 front a \"A\"\n\
         at 2000 wall {b} off 0 front b \"B\"\n\
         at 3000 wall {c} off 0 front c \"C\"\n",
        a = BASE + 1000,
        b = BASE + 2000,
        c = BASE + 3000
    )
}

#[test]
fn lose_switch_drops_exactly_the_named_event() {
    let mut f = FakeSystemPart::from_text(&three_front_lines()).unwrap();
    f.lose(Lose::Line(2));
    f.advance_to(3_000);
    let got = drain(&mut f);
    let names: Vec<_> = got
        .iter()
        .map(|e| match &e.kind {
            SysEventKind::FrontAppChanged(FrontApp::App { app, .. }) => app.as_str().to_string(),
            _ => "other".to_string(),
        })
        .collect();
    assert_eq!(names, vec!["a", "c"]);
    assert_eq!(f.lost_events().len(), 1);
    // The world still changed: the query tells the truth.
    assert!(matches!(f.front_app_now().unwrap().value, FrontApp::App { ref app, .. } if app.as_str() == "c"));

    // `Next(kind)` drops one event and then stops.
    let mut f = FakeSystemPart::from_text(&three_front_lines()).unwrap();
    f.lose(Lose::Next(EventKind::FrontApp));
    f.advance_to(3_000);
    assert_eq!(drain(&mut f).len(), 2);
    assert_eq!(f.lost_events().len(), 1);

    // Losing an idle notice leaves the other one and the return.
    let mut f = FakeSystemPart::from_text(&idle_script()).unwrap();
    f.register_idle_thresholds(&[300, 600]).unwrap();
    f.lose(Lose::Next(EventKind::IdleThreshold));
    f.advance_to(800_000);
    let got = drain(&mut f);
    assert_eq!(got.len(), 2);
    assert_eq!(got[0].kind, SysEventKind::IdleThresholdPassed { seconds: 600 });
    assert_eq!(got[1].kind, SysEventKind::InputReturned);
}

#[test]
fn stop_answering_gives_timeout_and_does_not_hang() {
    let mut f = FakeSystemPart::from_text(&three_front_lines()).unwrap();
    f.advance_to(2_000);
    f.set_answering(false);
    assert_eq!(f.front_app_now().unwrap_err(), SysError::Timeout);
    assert_eq!(f.local_offset(BASE).unwrap_err(), SysError::Timeout);
    assert_eq!(f.idle_seconds_now().unwrap_err(), SysError::Timeout);
    // Events still flow, and the queries are recorded.
    assert_eq!(drain(&mut f).len(), 2);
    assert_eq!(f.recorded().len(), 3);
    f.set_answering(true);
    assert!(f.front_app_now().is_ok());
}

#[test]
fn clock_jump_changes_later_wall_clocks_and_not_the_monotonic_time() {
    // At mono 100 s the clock jumps forward one hour. The idle notice after it carries the new wall clock.
    let jump = 3_600_000;
    let text = format!(
        "at 10000 wall {a} off 0 input\n\
         at 100000 wall {b} off 0 clockjump {nb}\n\
         at 120000 wall {nc} off 0 front x \"X\"\n",
        a = BASE + 10_000,
        b = BASE + 100_000,
        nb = BASE + 100_000 + jump,
        nc = BASE + 120_000 + jump
    );
    let mut f = FakeSystemPart::from_text(&text).unwrap();
    f.register_idle_thresholds(&[150]).unwrap();
    f.advance_to(200_000);
    let got = drain(&mut f);
    assert_eq!(got.len(), 3);
    assert_eq!(
        got[0],
        SysEvent {
            at: times(100_000, BASE + 100_000 + jump, 0),
            kind: SysEventKind::Session(SessionKind::ClockChanged { delta_ms: Some(jump) })
        }
    );
    assert_eq!(got[1].at, times(120_000, BASE + 120_000 + jump, 0));
    // The notice at mono 160 s: monotonic time is plain, the wall clock follows the jump.
    assert_eq!(got[2].at, times(160_000, BASE + 160_000 + jump, 0));
    assert_eq!(got[2].kind, SysEventKind::IdleThresholdPassed { seconds: 150 });
    // The query also follows the jump.
    assert_eq!(f.front_app_now().unwrap().at, times(200_000, BASE + 200_000 + jump, 0));
}

fn alert(id: u64) -> DoShowAlert {
    DoShowAlert {
        command_id: id,
        alert_id: "7".to_string(),
        kind: AlertKind::Goal,
        title: "Goal".into(),
        body: "You made it".into(),
        click: ClickTarget::Today,
        sound: true,
        buttons: Vec::new(),
    }
}

#[test]
fn every_command_is_recorded_with_its_time_and_parameters() {
    let mut f = FakeSystemPart::from_text(&idle_script()).unwrap();
    f.advance_to(1_000);
    f.register_idle_thresholds(&[300]).unwrap();
    f.advance_to(2_000);
    f.front_app_now().unwrap();
    f.local_offset(BASE).unwrap();
    f.idle_seconds_now().unwrap();
    f.advance_to(3_000);
    f.show_alert(alert(1)).unwrap();
    f.clear_alert(DoClearAlert { command_id: 2, alert_id: "7".to_string() }).unwrap();
    f.minimize_app(DoMinimizeApp { command_id: 3, app: app("game") }).unwrap();
    f.close_app(DoCloseApp { command_id: 4, app: app("game"), force: true }).unwrap();
    f.set_tray(DoTrayState { command_id: 5, status: TrayStatus::Paused, tooltip: "paused".into(), language: String::new(), focus_running: false, break_pending: false, confirms: vec![] }).unwrap();
    f.screen_action(DoScreenAction { command_id: 6, action: ScreenAction::GreyOn }).unwrap();
    let at: Vec<u64> = f.recorded().iter().map(|r| r.at_mono_ms).collect();
    assert_eq!(at, vec![1_000, 2_000, 2_000, 2_000, 3_000, 3_000, 3_000, 3_000, 3_000, 3_000]);
    let cmds: Vec<&SysCommand> = f.recorded().iter().map(|r| &r.command).collect();
    assert_eq!(cmds[0], &SysCommand::RegisterIdleThresholds(vec![300]));
    assert_eq!(cmds[1], &SysCommand::FrontAppNow);
    assert_eq!(cmds[2], &SysCommand::LocalOffset { utc_ms: BASE });
    assert_eq!(cmds[3], &SysCommand::IdleSecondsNow);
    assert_eq!(cmds[4], &SysCommand::ShowAlert(alert(1)));
    assert_eq!(cmds[5], &SysCommand::ClearAlert(DoClearAlert { command_id: 2, alert_id: "7".to_string() }));
    assert_eq!(cmds[6], &SysCommand::MinimizeApp(DoMinimizeApp { command_id: 3, app: app("game") }));
    assert_eq!(cmds[7], &SysCommand::CloseApp(DoCloseApp { command_id: 4, app: app("game"), force: true }));
    assert!(matches!(cmds[8], SysCommand::SetTray(t) if t.status == TrayStatus::Paused));
    assert_eq!(cmds[9], &SysCommand::ScreenAction(DoScreenAction { command_id: 6, action: ScreenAction::GreyOn }));
    // Each command with an id gets a result event at the time it was sent.
    let results: Vec<_> = drain(&mut f)
        .into_iter()
        .filter_map(|e| match e.kind {
            SysEventKind::CommandResult { command_id, outcome, .. } => Some((command_id, outcome, e.at.mono_ms)),
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 6);
    assert!(results.iter().all(|r| r.1 == CommandOutcome::Done && r.2 == 3_000));
}

#[test]
fn a_command_to_a_no_item_is_refused_and_still_recorded() {
    let mut f = FakeSystemPart::from_text("").unwrap().with_capability(SysItem::GreyScreen, Capability::No);
    let r = f.screen_action(DoScreenAction { command_id: 9, action: ScreenAction::GreyOn });
    assert_eq!(r.unwrap_err(), SysError::NotSupported(SysItem::GreyScreen));
    assert_eq!(f.recorded().len(), 1);
    let e = f.poll_event().unwrap();
    assert!(matches!(e.kind, SysEventKind::CommandResult { command_id: 9, outcome: CommandOutcome::NotSupported, .. }));
    // Lock is a different item and still works.
    f.screen_action(DoScreenAction { command_id: 10, action: ScreenAction::Lock }).unwrap();
}

#[test]
fn the_fake_works_as_a_trait_object() {
    let mut f: Box<dyn SystemPart> = Box::new(FakeSystemPart::from_text("").unwrap());
    assert!(f.start().unwrap().get(SysItem::Alerts).is_yes());
    assert!(f.poll_event().is_none());
}

#[test]
fn parser_errors_name_the_line() {
    let cases: &[(&str, usize, &str)] = &[
        ("at 1 wall 2 off 0 input\nat x wall 2 off 0 input\n", 2, "a monotonic time"),
        ("# c\n\nat 1 wall 2 off 0 dance\n", 3, "a step name"),
        ("at 1 wall 2 off 0 front\n", 1, "an app id"),
        ("at 1 wall 2 off 0 front a \"A\n", 1, "never closed"),
        ("at 1 wall 2 off 0 input extra\n", 1, "end of the line"),
        ("at 5 wall 2 off 0 input\nat 4 wall 2 off 0 input\n", 2, "line 1"),
        ("at 1 wall 2 off 0 sound 2 1 speakers\n", 1, "level"),
        ("at 1 wall 2 off 0 sound 0.5 1 tin-can\n", 1, "device kind"),
        ("at 1 wall 2 off 0 session napping\n", 1, "locked"),
        ("at 1 wall 2 off 0 error nothing \"x\"\n", 1, "item name"),
        ("wall 1\n", 1, "`at`"),
    ];
    for (text, line, want) in cases {
        let err = Script::parse(text).unwrap_err();
        assert_eq!(err.line, *line, "{text:?}: {err}");
        assert!(err.message.contains(want), "{text:?}: {err}");
        assert!(err.to_string().starts_with(&format!("script line {line}:")));
    }
}

#[test]
fn parser_reads_every_verb() {
    let text = "# all verbs\n\
        at 1 wall 100 off 60 front code \"Visual Studio Code\" fullscreen\n\
        at 2 wall 101 off 60 front none\n\
        at 3 wall 102 off 60 input\n\
        at 4 wall 103 off 60 session remote_on\n\
        at 5 wall 104 off 60 clockjump 5000\n\
        at 6 wall 105 off 60 sound 0.25 0 headsets a b\n\
        at 7 wall 106 off 60 alertclick 42 limit limits\n\
        at 8 wall 107 off 60 error show_alert \"toast failed\"\n";
    let s = Script::parse(text).unwrap();
    assert_eq!(s.steps.len(), 8);
    assert_eq!(s.steps[0].line, 2);
    let mut f = FakeSystemPart::new(s);
    f.advance_to(10);
    let got = drain(&mut f);
    assert_eq!(got.len(), 7); // `input` makes no event when the user was not idle
    assert!(matches!(&got[5].kind, SysEventKind::AlertClicked { alert_id, kind: AlertKind::Limit, click: ClickTarget::Limits, button: None } if alert_id == "42"));
    assert!(matches!(&got[6].kind, SysEventKind::Error { item: SysItem::Alerts, text } if text == "toast failed"));
}

#[test]
fn capabilities_changed_is_an_event() {
    let mut f = FakeSystemPart::from_text("").unwrap();
    let mut list = f.start().unwrap();
    list.set(SysItem::FrontAppEvent, Capability::No);
    f.set_capabilities(list.clone());
    let e = f.poll_event().unwrap();
    assert_eq!(e.kind, SysEventKind::CapabilitiesChanged(list));
}
