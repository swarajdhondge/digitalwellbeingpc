//!: the helper reads the optional menu fields of `do.tray_state`, and a command without them still parses.

use pulse_helper::wire::{parse_incoming, Command, Incoming};

fn state(line: &str) -> pulse_types::helper::DoTrayState {
    match parse_incoming(line).expect("a good line") {
        Incoming::Command(Command::TrayState(s)) => s,
        _ => panic!("not a do.tray_state"),
    }
}

#[test]
fn tray_state_menu_fields_are_read() {
    let s = state(
        r#"{"jsonrpc":"2.0","method":"do.tray_state","params":{"command_id":3,"status":"recording","tooltip":"Pulse: 1h today","focus_running":true,"break_pending":true,"confirms":[{"confirm_id":"c1","summary":"Set a limit."}]}}"#,
    );
    assert!(s.focus_running && s.break_pending);
    assert_eq!(s.confirms.len(), 1);
    assert_eq!(s.confirms[0].confirm_id, "c1");
}

#[test]
fn tray_state_without_menu_fields_means_none() {
    let s = state(r#"{"jsonrpc":"2.0","method":"do.tray_state","params":{"command_id":4,"status":"paused","tooltip":"x"}}"#);
    assert!(!s.focus_running && !s.break_pending && s.confirms.is_empty());
}
