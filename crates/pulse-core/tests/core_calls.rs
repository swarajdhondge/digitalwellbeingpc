//! Checks of the calls and of the wake that the core gives, which the old tests cannot show because the old code had
//! no such outputs.

mod common;

mod counting {
    use crate::common::*;
    use pulse_core::counting::constants::{LAST_SEEN_INTERVAL_MS, SAFETY_CHECK_INTERVAL_MS};
    use pulse_core::counting::{Core, Input, RowRef, RowTable, SinkCall, StaleRow, TrackingState};
    use pulse_types::model::AppKey;

    /// A start while the user is idle makes no screen row at all: the row that would open and close at the same
    /// moment is never sent to the store.
    #[test]
    fn start_while_idle_sends_no_row_to_the_store() {
        let lines = [line(hms(9, 50, 0), "input")];
        let mut r = Rig::with_anchor(&script(&lines), &[]);
        r.start(mo(hms(10, 0, 0)));
        assert_eq!(r.core.state(), TrackingState::Idle);
        assert!(r.sink.rows.is_empty(), "no row: {:?}", r.sink.rows);
        assert_eq!(r.sink.counts, [0, 0, 0, 0]);
    }

    /// The core asks to be woken at the first of: the safety check (5 s, no app row yet), the "last seen" note (10 s)
    /// and the next midnight. With an app row open the check is not needed, so the note is next.
    #[test]
    fn the_next_wake_is_the_earliest_reason() {
        let mut core = Core::new();
        let start = mo(hms(23, 59, 58));
        let out = core.step(Input::Start(start));
        assert!(out.query_front);
        // Midnight is 2 s away: it comes before the check (5 s) and the note (10 s).
        assert_eq!(out.next_wake_mono_ms, Some(mono(DAY_MS)));
        let mut core = Core::new();
        let start = mo(hms(12, 0, 0));
        let out = core.step(Input::Start(start));
        assert_eq!(out.next_wake_mono_ms, Some(start.mono_ms + SAFETY_CHECK_INTERVAL_MS));
        assert!(SAFETY_CHECK_INTERVAL_MS < LAST_SEEN_INTERVAL_MS);
    }

    /// `recover` closes a row that a crash left open at its last seen time, with the crash flag, and adds that time
    /// to the daily totals. An end before the start becomes the start.
    #[test]
    fn recover_closes_open_rows_at_last_seen() {
        let mut core = Core::new();
        let stale = [
            StaleRow {
                row: RowRef(7),
                table: RowTable::AppUse,
                app: Some(AppKey::new("code").unwrap()),
                day: DAY0,
                start_ms: utc(hms(9, 0, 0)),
                last_seen_ms: utc(hms(9, 0, 40)),
            },
            StaleRow {
                row: RowRef(8),
                table: RowTable::ScreenSeg,
                app: None,
                day: DAY0,
                start_ms: utc(hms(9, 0, 0)),
                last_seen_ms: utc(hms(8, 59, 0)), // a damaged row: the end is before the start
            },
        ];
        let out = core.recover(&stale);
        assert_eq!(out.calls.len(), 4);
        assert_eq!(
            out.calls[0],
            SinkCall::CloseRow { row: RowRef(7), end_ms: utc(hms(9, 0, 40)), flags: pulse_core::counting::flags::CRASH }
        );
        assert_eq!(
            out.calls[2],
            SinkCall::CloseRow { row: RowRef(8), end_ms: utc(hms(9, 0, 0)), flags: pulse_core::counting::flags::CRASH }
        );
        // The next row of this run does not take a name that a stale row had.
        let out = core.step(Input::Start(mo(hms(9, 5, 0))));
        let SinkCall::OpenRow(o) = &out.calls[0] else { panic!("expected an open row") };
        assert!(o.row.0 > 8);
    }
}
