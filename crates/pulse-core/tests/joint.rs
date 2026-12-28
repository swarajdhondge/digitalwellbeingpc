//! Table tests of the joint totals and the limits across PCs. Each case is worked out by hand and the
//! numbers sit next to it. Times are minutes after the start of day 20000 in UTC (`T0`), turned into ms.

use std::collections::BTreeSet;

use pulse_core::joint::{
    joint_app_ms, joint_screen_day, limit_used_ms, AliasRow, AliasState, Aliases, AppMs, ImpDay, LiveNote, PcSelect, Seg,
    LIVE_NOTE_MS,
};
use pulse_core::time::local_midnight_utc;

mod common;

const DAY: i64 = 20000;
const MIN: i64 = 60_000;
const T0: i64 = DAY * 86_400_000;

fn seg(pc: i64, from_min: i64, to_min: i64) -> Seg {
    Seg { pc, start_ms: T0 + from_min * MIN, end_ms: T0 + to_min * MIN, imported: false }
}

struct Case {
    name: &'static str,
    segs: Vec<Seg>,
    /// Offset in minutes of the PC that looks.
    off: i32,
    select: PcSelect,
    /// The joint screen time in minutes for the chosen PCs.
    want_min: i64,
}

#[test]
fn joint_screen_union_table() {
    let cases = vec![
        Case { name: "one PC: the sum of its rows", segs: vec![seg(1, 0, 30), seg(1, 60, 90)], off: 0, select: PcSelect::This, want_min: 60 },
        Case { name: "two PCs, same 10 minutes: counts once", segs: vec![seg(1, 0, 10), seg(2, 0, 10)], off: 0, select: PcSelect::All, want_min: 10 },
        Case { name: "two PCs, no overlap: adds", segs: vec![seg(1, 0, 10), seg(2, 20, 30)], off: 0, select: PcSelect::All, want_min: 20 },
        Case { name: "two PCs, partial overlap 5 minutes", segs: vec![seg(1, 0, 10), seg(2, 5, 15)], off: 0, select: PcSelect::All, want_min: 15 },
        Case { name: "one row inside another", segs: vec![seg(1, 0, 60), seg(2, 10, 20)], off: 0, select: PcSelect::All, want_min: 60 },
        Case { name: "three PCs chained 0-10, 8-20, 18-25", segs: vec![seg(1, 0, 10), seg(2, 8, 20), seg(3, 18, 25)], off: 0, select: PcSelect::All, want_min: 25 },
        Case { name: "three PCs, two chosen", segs: vec![seg(1, 0, 10), seg(2, 8, 20), seg(3, 18, 25)], off: 0, select: PcSelect::Some(vec![1, 3]), want_min: 17 },
        Case { name: "view of this PC alone ignores the others", segs: vec![seg(1, 0, 10), seg(2, 0, 10)], off: 0, select: PcSelect::This, want_min: 10 },
        // Different time zones: rows are UTC, so a PC in another zone does not change the union. The viewer at
        // +120 starts its day at 22:00 UTC of the day before, so minute -60..0 is in this day (cut at -120).
        Case { name: "viewer zone cuts the day: row from 23 h before UTC midnight", segs: vec![seg(1, -180, -100), seg(2, -150, -100)], off: 120, select: PcSelect::All, want_min: 20 },
        // A PC whose clock is 60 minutes ahead writes its 0-10 as 60-70: the files say no overlap, so the union adds.
        Case { name: "clock wrong by an hour: the union takes what the files say", segs: vec![seg(1, 0, 10), seg(2, 60, 70)], off: 0, select: PcSelect::All, want_min: 20 },
        Case { name: "a row over the end of the day is cut", segs: vec![seg(1, 1430, 1450)], off: 0, select: PcSelect::This, want_min: 10 },
        Case { name: "empty", segs: vec![], off: 0, select: PcSelect::All, want_min: 0 },
    ];
    for c in cases {
        let got = joint_screen_day(DAY, c.off, &c.segs, &[], &c.select, 1);
        assert_eq!(got.screen_ms, c.want_min * MIN, "{}", c.name);
        assert!(!got.about, "{}", c.name);
    }
}

#[test]
fn joint_never_adds_day_totals_of_the_pcs() {
    // Two PCs active in the same 10 minutes: the joint total grows by 10, each PC's own by 10 (the intent check).
    let segs = [seg(1, 0, 10), seg(2, 0, 10)];
    let joint = joint_screen_day(DAY, 0, &segs, &[], &PcSelect::All, 1).screen_ms;
    let one = joint_screen_day(DAY, 0, &segs, &[], &PcSelect::Some(vec![1]), 1).screen_ms;
    let two = joint_screen_day(DAY, 0, &segs, &[], &PcSelect::Some(vec![2]), 1).screen_ms;
    assert_eq!((joint, one, two), (10 * MIN, 10 * MIN, 10 * MIN));
}

#[test]
fn joint_day_in_two_zones_has_the_same_rows_in_another_window() {
    // PC 1 sits at +0 and PC 2 at +120: the rows are UTC. The viewer at +120 sees the day from 22:00 UTC the day before.
    let from = local_midnight_utc(DAY, 120) - T0; // -120 minutes in ms
    assert_eq!(from, -120 * MIN);
    let segs = [seg(1, -130, -110), seg(2, -125, -115)];
    let got = joint_screen_day(DAY, 120, &segs, &[], &PcSelect::All, 1);
    assert_eq!(got.screen_ms, 10 * MIN, "130..120 is before the window, 120..110 is inside, PC 2 inside it");
}

#[test]
fn joint_imported_days_use_the_largest_and_say_about() {
    let imps = [ImpDay { pc: 1, day: DAY, imp_ms: 7_200_000 }, ImpDay { pc: 2, day: DAY, imp_ms: 3_600_000 }];
    // The imported segment is not counted again; the own segment of 10 minutes is.
    let mut segs = vec![seg(1, 0, 10)];
    segs.push(Seg { imported: true, ..seg(1, 100, 200) });
    let all = joint_screen_day(DAY, 0, &segs, &imps, &PcSelect::All, 1);
    assert_eq!((all.screen_ms, all.about), (7_200_000 + 10 * MIN, true));
    let only2 = joint_screen_day(DAY, 0, &segs, &imps, &PcSelect::Some(vec![2]), 1);
    assert_eq!((only2.screen_ms, only2.about), (3_600_000, true));
    // Another day: no imp, no "about".
    assert!(!joint_screen_day(DAY + 1, 0, &segs, &imps, &PcSelect::All, 1).about);
}

#[test]
fn joint_single_pc_equals_the_sum_of_its_rows() {
    // "must not change: every single-PC number": rows of one PC never overlap, so union equals sum.
    let rows = [seg(1, 0, 45), seg(1, 50, 52), seg(1, 100, 101)];
    let sum: i64 = rows.iter().map(|s| s.end_ms - s.start_ms).sum();
    assert_eq!(joint_screen_day(DAY, 0, &rows, &[], &PcSelect::This, 1).screen_ms, sum);
}

fn alias(key: &str, group: &str, state: AliasState) -> AliasRow {
    AliasRow { app_key: key.into(), group_key: group.into(), state }
}

fn ms(pc: i64, key: &str, minutes: i64) -> AppMs {
    AppMs { pc, app_key: key.into(), ms: minutes * MIN }
}

#[test]
fn joint_app_time_sums_per_app_with_confirmed_aliases() {
    let aliases = Aliases::new(&[
        alias("com.hnc.discord", "com.hnc.discord", AliasState::Confirmed),
        alias("discord", "com.hnc.discord", AliasState::Confirmed),
        alias("discord.desktop", "com.hnc.discord", AliasState::Proposed),
        alias("firefox", "chrome", AliasState::Refused),
    ]);
    let rows = [
        ms(1, "discord", 20),
        ms(2, "com.hnc.discord", 15),
        ms(3, "discord.desktop", 7),
        ms(1, "Discord", 5), // same key without case, same PC: summed
        ms(1, "firefox", 9),
        ms(2, "firefox", 1),
    ];
    let all = joint_app_ms(&rows, &aliases, &PcSelect::All, 1);
    assert_eq!(all["com.hnc.discord"], 40 * MIN, "discord on 1 (two spellings) plus the macOS key");
    assert_eq!(all["discord.desktop"], 7 * MIN, "a proposed alias is not joined");
    assert_eq!(all["firefox"], 10 * MIN, "a refused alias is not joined; the same key on two PCs is summed");
    let this = joint_app_ms(&rows, &aliases, &PcSelect::This, 1);
    assert_eq!(this["com.hnc.discord"], 25 * MIN);
    assert!(!this.contains_key("discord.desktop"));
}

fn others(list: &[i64]) -> BTreeSet<i64> {
    list.iter().copied().collect()
}

#[test]
fn joint_limit_counts_every_linked_pc() {
    let aliases = Aliases::new(&[
        alias("com.hnc.discord", "com.hnc.discord", AliasState::Confirmed),
        alias("discord", "com.hnc.discord", AliasState::Confirmed),
    ]);
    let rows = [ms(2, "com.hnc.discord", 30), ms(3, "discord", 10), ms(4, "discord", 99)];
    let now = T0 + 600 * MIN;
    // This PC used 15 minutes; PC 2 and PC 3 are linked; PC 4 is not (a child's PC, say).
    let u = limit_used_ms("discord", 15 * MIN, &rows, &[], &aliases, &others(&[2, 3]), now, T0);
    assert_eq!(u.used_ms, 55 * MIN, "one hour of games is one hour in total: 15 + 30 + 10");
    assert!(!u.alias_pending);
    assert!(u.may_add_time, "no live note: the linked PCs may add time");
    // One PC alone: the same number as before.
    let alone = limit_used_ms("discord", 15 * MIN, &[], &[], &aliases, &others(&[]), now, T0);
    assert_eq!((alone.used_ms, alone.may_add_time), (15 * MIN, false));
}

#[test]
fn joint_limit_with_a_proposed_alias_counts_per_pc_and_says_so() {
    let aliases = Aliases::new(&[alias("discord", "com.hnc.discord", AliasState::Proposed), alias("com.hnc.discord", "com.hnc.discord", AliasState::Proposed)]);
    let rows = [ms(2, "com.hnc.discord", 30)];
    let u = limit_used_ms("discord", 15 * MIN, &rows, &[], &aliases, &others(&[2]), T0 + 600 * MIN, T0);
    assert_eq!(u.used_ms, 15 * MIN, "the macOS key is not the same app yet");
    assert!(u.alias_pending);
}

#[test]
fn joint_limit_live_notes_add_the_open_minutes_and_expire() {
    let aliases = Aliases::new(&[]);
    let now = T0 + 600 * MIN;
    let note = |received: i64, start: i64| LiveNote {
        pc: 2,
        app_key: "game".into(),
        start_ms: T0 + start * MIN,
        seen_ms: T0 + 600 * MIN,
        received_ms: received,
    };
    let fresh = limit_used_ms("game", 0, &[], &[note(now - 60_000, 590)], &aliases, &others(&[2]), now, T0);
    assert_eq!((fresh.used_ms, fresh.may_add_time), (10 * MIN, false));
    let old = limit_used_ms("game", 0, &[], &[note(now - LIVE_NOTE_MS - 1, 590)], &aliases, &others(&[2]), now, T0);
    assert_eq!((old.used_ms, old.may_add_time), (0, true), "after 3 minutes a note counts for nothing");
    // A row that started before midnight counts only from the start of the day.
    let over = limit_used_ms("game", 0, &[], &[note(now - 1, -30)], &aliases, &others(&[2]), now, T0);
    assert_eq!(over.used_ms, 600 * MIN);
}

mod limits_across_pcs {
    use crate::common::*;
    use pulse_core::rules::limits::Limits;
    use pulse_core::rules::zone::FixedZone;
    use pulse_core::rules::{Ctx, UsageView};
    use pulse_types::change::LimitPutParams;
    use pulse_types::model::AppKey;

    struct View {
        own: i64,
        other: Vec<(AppKey, i64)>,
        groups: Vec<pulse_core::joint::AliasRow>,
    }

    impl UsageView for View {
        fn screen_ms_today(&self) -> i64 {
            0
        }
        fn screen_counting(&self) -> bool {
            true
        }
        fn app_ms_today(&self, _app: &AppKey) -> i64 {
            self.own
        }
        fn current_app(&self) -> Option<(AppKey, String)> {
            None
        }
        fn other_pcs_apps_ms_today(&self) -> Vec<(AppKey, i64)> {
            self.other.clone()
        }
        fn aliases(&self) -> pulse_core::joint::Aliases {
            pulse_core::joint::Aliases::new(&self.groups)
        }
    }

    #[test]
    fn joint_limit_of_one_hour_is_reached_by_use_on_two_pcs() {
        let game = AppKey::new("game").unwrap();
        let zone = FixedZone(OFF);
        let at = |view: &View| {
            let mut limits = Limits::new(Vec::new());
            let ctx = Ctx { now: mo(hms(20, 0, 0)), zone: &zone, usage: view };
            let p = LimitPutParams {
                app: game.clone(),
                daily_minutes: 60,
                name: None,
                enabled: None,
                schedule: None,
                enforcement: None,
                remind_every_minutes: None,
            };
            limits.put(&p, "Game", &ctx).unwrap();
            limits.status(&game, &ctx).0
        };
        let min = 60_000;
        assert!(!at(&View { own: 40 * min, other: vec![], groups: vec![] }), "40 minutes on this PC alone: not reached");
        assert!(at(&View { own: 40 * min, other: vec![(game.clone(), 20 * min)], groups: vec![] }), "40 + 20 on the other PC: one hour in total");
        assert!(!at(&View { own: 40 * min, other: vec![(AppKey::new("other").unwrap(), 90 * min)], groups: vec![] }), "another app does not count");
        // The same app under another key on the other system counts only once the person confirmed the group (spec/linking.md 10).
        let other = vec![(AppKey::new("com.hnc.game").unwrap(), 20 * min)];
        let group = |state| {
            ["game", "com.hnc.game"]
                .iter()
                .map(|k| pulse_core::joint::AliasRow { app_key: k.to_string(), group_key: "game".to_string(), state })
                .collect::<Vec<_>>()
        };
        assert!(!at(&View { own: 40 * min, other: other.clone(), groups: vec![] }), "two keys, no group: two apps");
        assert!(!at(&View { own: 40 * min, other: other.clone(), groups: group(pulse_core::joint::AliasState::Proposed) }), "a proposal is not a group");
        assert!(at(&View { own: 40 * min, other, groups: group(pulse_core::joint::AliasState::Confirmed) }), "a confirmed group: one app, one hour in total");
    }
}
