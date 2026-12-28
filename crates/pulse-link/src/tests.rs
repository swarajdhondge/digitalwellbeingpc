//! Tests of the sync core: two or three stores in one process, messages passed by hand.
//! Every test ends with the same check: the row counts, the delete records, the config and every day total are equal.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use pulse_store::{Key, NewDetail, NewRow, OpenParams, SettingValue, Store, When, LimitRow};

use crate::*;

const KEY: Key = [7; 32];
const DAY_MS: i64 = 86_400_000;
const HOUR: i64 = 3_600_000;
const DAY0: i64 = 20_800;

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Dir {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::SeqCst);
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tmp/link-tests").join(format!("{name}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&p).expect("make the test folder");
        Dir(p)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Pc {
    store: Store,
    _dir: Dir,
    user: [u8; 16],
    uid: i64,
    id: [u8; 16],
    card: Card,
}

fn day_start(d: i64) -> i64 {
    (DAY0 + d) * DAY_MS
}
fn now_of(d: i64) -> i64 {
    day_start(d) + 12 * HOUR
}

impl Pc {
    fn new(name: &str, os: i64) -> Pc {
        let dir = Dir::new(name);
        let mut store = Store::open(&dir.0, &OpenParams::new(now_of(0), os, "test").with_fixed_key(KEY)).expect("open");
        let u = store.user_for_system(1, "S-1-5-21-1-2-3-1001", now_of(0)).expect("person");
        let card = enable(&mut store, &u.uuid, name, now_of(0)).expect("enable");
        Pc { store, _dir: dir, user: u.uuid, uid: u.id, id: card.member_id, card }
    }

    fn app_row(&mut self, key: &str, start: i64, ms: i64) {
        let uid = self.uid;
        self.store
            .transaction(|t| {
                let app = t.app_id(key, key, "")?;
                t.save_closed_row(&NewRow { user: uid, start_ms: start, off_min: 0, detail: NewDetail::App { app_id: app } }, start + ms, 0, None, None)?;
                t.save_closed_row(&NewRow { user: uid, start_ms: start, off_min: 0, detail: NewDetail::Screen }, start + ms, 0, None, None)?;
                Ok(())
            })
            .expect("write rows");
    }

    fn setting(&mut self, key: &str, v: i64, now: i64) -> i64 {
        crate::set_setting(&mut self.store, self.uid, key, Some(SettingValue::Int(v)), now).expect("setting")
    }

    fn limit(&mut self, app: &str, min: i64, now: i64) -> i64 {
        let uid = self.uid;
        let a = self.store.app_id(app, app, "").unwrap();
        crate::set_limit(&mut self.store, &LimitRow::new(uid, a, min), now).expect("limit")
    }

    fn unlimit(&mut self, app: &str, now: i64) {
        let uid = self.uid;
        let a = self.store.app_id(app, app, "").unwrap();
        crate::remove_limit(&mut self.store, uid, a, now).expect("remove limit");
    }
}

fn link_all(pcs: &mut [Pc]) {
    let cards: Vec<Card> = pcs.iter().map(|p| p.card.clone()).collect();
    for (i, p) in pcs.iter_mut().enumerate() {
        for (j, c) in cards.iter().enumerate() {
            if i != j {
                add_member(&mut p.store, &p.user, c, Kind::SelfLink, now_of(0)).expect("add member");
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Order {
    Fifo,
    Lifo,
    Shuffle(u64),
}

struct Net {
    queue: Vec<(usize, Vec<u8>)>,
    held: Vec<(usize, Vec<u8>)>,
    ids: Vec<[u8; 16]>,
    reports: Vec<ApplyReport>,
}

impl Net {
    fn new(pcs: &[Pc]) -> Net {
        Net { queue: vec![], held: vec![], ids: pcs.iter().map(|p| p.id).collect(), reports: vec![] }
    }
    fn idx(&self, env: &[u8]) -> usize {
        let to = crate::crypto::envelope_to(env).expect("an envelope");
        self.ids.iter().position(|i| *i == to).expect("a known member")
    }
    fn push_all(&mut self, envs: Vec<Vec<u8>>) {
        for e in envs {
            let t = self.idx(&e);
            self.queue.push((t, e));
        }
    }
    /// Every listed PC builds its pending bundles.
    fn send(&mut self, pcs: &mut [Pc], who: &[usize], now: i64) {
        for &w in who {
            let out = send_pending(&mut pcs[w].store, &pcs[w].user.clone(), now).expect("send_pending");
            self.push_all(out.into_iter().map(|(_, e)| e).collect());
        }
    }
    fn request(&mut self, pcs: &mut [Pc], from: usize, to: usize, now: i64) {
        let e = request_resync(&pcs[from].store, &pcs[from].user, &pcs[to].id, "new_link", 0, now).expect("request");
        self.push_all(vec![e]);
    }
    /// Pass everything in the queue. A PC in `offline` gets nothing: its messages are held. `dup` delivers each twice.
    fn run(&mut self, pcs: &mut [Pc], order: Order, dup: bool, offline: &[usize], now: i64, today: i64) {
        let mut seed = match order {
            Order::Shuffle(s) => s,
            _ => 1,
        };
        while !self.queue.is_empty() {
            let k = match order {
                Order::Fifo => 0,
                Order::Lifo => self.queue.len() - 1,
                Order::Shuffle(_) => {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    ((seed >> 33) as usize) % self.queue.len()
                }
            };
            let (to, env) = self.queue.remove(k);
            if offline.contains(&to) {
                self.held.push((to, env));
                continue;
            }
            for _ in 0..(if dup { 2 } else { 1 }) {
                let user = pcs[to].user;
                match receive(&mut pcs[to].store, &user, now, today, &env).expect("receive") {
                    Received::Applied { report, replies } => {
                        self.reports.push(report);
                        self.push_all(replies);
                    }
                    Received::ResyncAnswered { replies } => self.push_all(replies),
                    Received::Acked => {}
                    Received::Control { .. } => panic!("no control is sent in this test"),
                    Received::Note { .. } => panic!("no note is sent in this test"),
                    Received::Event { .. } => panic!("no event is sent in this test"),
                    Received::Dropped("repeat") if dup => {}
                    Received::Dropped(why) => panic!("a good message was dropped: {why}"),
                }
            }
        }
    }
    fn release(&mut self, to: usize) {
        let held = std::mem::take(&mut self.held);
        for (t, e) in held {
            if t == to {
                self.queue.push((t, e));
            } else {
                self.held.push((t, e));
            }
        }
    }
}

/// Everything that must be equal after a sync, with local numbers turned into uuids and names.
fn dump(pc: &Pc) -> Vec<String> {
    let c = pc.store.conn();
    let mut out = Vec::new();
    let mut run = |label: &str, sql: &str| {
        let mut st = c.prepare(sql).expect(sql);
        let n = st.column_count();
        let rows = st
            .query_map([], |r| {
                let mut s = String::from(label);
                for i in 0..n {
                    let v: rusqlite::types::Value = r.get(i)?;
                    s.push('|');
                    s.push_str(&format!("{v:?}"));
                }
                Ok(s)
            })
            .unwrap();
        for r in rows {
            out.push(r.unwrap());
        }
    };
    run("app_use", "SELECT hex(d.uuid), u.seq, a.key, u.start_ms, u.end_ms, u.flags FROM app_use u JOIN device d ON d.dev = u.dev JOIN app a ON a.id = u.app_id ORDER BY 1, 2");
    run("screen", "SELECT hex(d.uuid), u.seq, u.start_ms, u.end_ms, u.flags FROM screen_seg u JOIN device d ON d.dev = u.dev ORDER BY 1, 2");
    run("day_total", "SELECT hex(d.uuid), t.day, t.screen_ms, t.imp_ms, t.segs, t.app_ms, t.web_ms, t.listen_ms, t.harm_ms, t.focus_n, t.focus_ms FROM day_total t JOIN device d ON d.dev = t.dev ORDER BY 1, 2");
    run("day_app", "SELECT hex(d.uuid), t.day, a.key, t.ms, t.n FROM day_app t JOIN device d ON d.dev = t.dev JOIN app a ON a.id = t.app_id ORDER BY 1, 2, 3");
    run("tombstone", "SELECT hex(d.uuid), t.seq, t.scope_dev = 0, (SELECT hex(uuid) FROM device WHERE dev = t.scope_dev), t.kind, t.tbl, t.day_from, t.day_to, t.made_ms, t.reason FROM tombstone t JOIN device d ON d.dev = t.dev ORDER BY 1, 2");
    run("setting", "SELECT s.key, s.value, s.changed_ms, hex(d.uuid) FROM setting s JOIN device d ON d.dev = s.changed_dev WHERE s.user_id != 0 AND s.key NOT LIKE 'device.%' ORDER BY 1");
    run("limit", "SELECT a.key, l.enabled, l.daily_min, l.changed_ms, hex(d.uuid) FROM app_limit l JOIN app a ON a.id = l.app_id JOIN device d ON d.dev = l.changed_dev ORDER BY 1");
    run("cfgtomb", "SELECT t.tbl, t.key, t.changed_ms, hex(d.uuid) FROM config_tombstone t JOIN device d ON d.dev = t.changed_dev ORDER BY 1, 2");
    out
}

fn assert_equal(pcs: &[Pc]) {
    let first = dump(&pcs[0]);
    assert!(first.iter().any(|l| l.starts_with("app_use")), "the test has no rows");
    for (i, p) in pcs.iter().enumerate().skip(1) {
        let d = dump(p);
        if d != first {
            let only_a: Vec<_> = first.iter().filter(|l| !d.contains(l)).take(5).collect();
            let only_b: Vec<_> = d.iter().filter(|l| !first.contains(l)).take(5).collect();
            panic!("PC {i} differs from PC 0.\nonly on PC 0: {only_a:#?}\nonly on PC {i}: {only_b:#?}");
        }
    }
}

fn count(pc: &Pc, table: &str) -> i64 {
    pc.store.conn().query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

fn first_sync(pcs: &mut [Pc]) {
    let mut net = Net::new(pcs);
    for i in 0..pcs.len() {
        for j in 0..pcs.len() {
            if i != j {
                net.request(pcs, i, j, now_of(0));
            }
        }
    }
    net.run(pcs, Order::Fifo, false, &[], now_of(0), DAY0);
}

fn three() -> Vec<Pc> {
    let mut pcs = vec![Pc::new("a", 1), Pc::new("b", 2), Pc::new("c", 3)];
    link_all(&mut pcs);
    first_sync(&mut pcs);
    pcs
}

#[test]
fn two_pcs_reach_the_same_state_in_order() {
    let mut pcs = vec![Pc::new("a", 1), Pc::new("b", 2)];
    link_all(&mut pcs);
    first_sync(&mut pcs);
    pcs[0].app_row("discord", day_start(1) + 9 * HOUR, 30 * 60_000);
    pcs[1].app_row("com.hnc.code", day_start(1) + 10 * HOUR, 20 * 60_000);
    pcs[0].setting("goal.minutes", 240, now_of(1));
    pcs[0].limit("discord", 60, now_of(1));
    let mut net = Net::new(&pcs);
    net.send(&mut pcs, &[0, 1], now_of(1));
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(1), DAY0 + 1);
    net.send(&mut pcs, &[0, 1], now_of(1)); // what each PC took in is not sent back; the acks empty the outboxes
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(1), DAY0 + 1);
    assert_equal(&pcs);
    assert_eq!(count(&pcs[1], "app_use"), 2);
    // The rows of the other PC have the local device number of that PC's device, and the receiver's own person.
    assert_eq!(count(&pcs[1], "device"), 2);
    // Acks emptied both outboxes.
    assert_eq!(count(&pcs[0], "outbox"), 0);
    assert_eq!(count(&pcs[1], "outbox"), 0);
}

#[test]
fn out_of_order_and_doubled_messages_change_nothing_wrong() {
    for (n, order) in [Order::Lifo, Order::Shuffle(1), Order::Shuffle(99)].into_iter().enumerate() {
        let mut pcs = three();
        let mut net = Net::new(&pcs);
        for d in 1..=4 {
            pcs[0].app_row("discord", day_start(d) + 9 * HOUR, 30 * 60_000);
            pcs[1].app_row("com.hnc.discord", day_start(d) + 9 * HOUR + 10 * 60_000, 30 * 60_000);
            pcs[2].app_row("discord.desktop", day_start(d) + 15 * HOUR, 5 * 60_000);
            pcs[0].setting("goal.minutes", 100 + d, now_of(d));
            pcs[1].limit("discord", 30 + d, now_of(d));
            net.send(&mut pcs, &[0, 1, 2], now_of(d));
        }
        net.run(&mut pcs, order, true, &[], now_of(5), DAY0 + 5);
        // Another round to carry what was forwarded and the acks.
        net.send(&mut pcs, &[0, 1, 2], now_of(5));
        net.run(&mut pcs, order, true, &[], now_of(5), DAY0 + 5);
        assert_equal(&pcs);
        assert_eq!(count(&pcs[0], "app_use"), 12, "order {n}");
        // A message that arrives twice changes nothing the second time.
        assert!(net.reports.iter().any(|r| r.repeat), "the doubled deliveries were seen as repeats");
        assert!(net.reports.iter().filter(|r| r.repeat).all(|r| r.rows_new == 0 && r.config_applied == 0));
    }
}

#[test]
fn a_pc_away_for_29_days_catches_up_from_the_outbox() {
    let mut pcs = three();
    let mut net = Net::new(&pcs);
    for d in 1..=29 {
        pcs[0].app_row("discord", day_start(d) + 9 * HOUR, 30 * 60_000);
        pcs[1].app_row("com.hnc.discord", day_start(d) + 11 * HOUR, 25 * 60_000);
        pcs[2].app_row("discord.desktop", day_start(d) + 20 * HOUR, 5 * 60_000); // C works alone, cut off
        if d == 10 {
            pcs[1].limit("discord", 45, now_of(d));
        }
        if d == 12 {
            pcs[0].setting("goal.minutes", 180, now_of(d));
        }
        net.send(&mut pcs, &[0, 1], now_of(d)); // C is off: it sends nothing and takes nothing
        net.run(&mut pcs, Order::Fifo, false, &[2], now_of(d), DAY0 + d);
        assert_eq!(expire_away(&mut pcs[0].store, now_of(d)).unwrap(), 0, "29 days are not 30");
    }
    // C comes back on day 30: its held messages and its own waiting bundles go out.
    net.release(2);
    net.send(&mut pcs, &[2, 0, 1], now_of(30));
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(30), DAY0 + 30);
    net.send(&mut pcs, &[0, 1, 2], now_of(30));
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(30), DAY0 + 30);
    assert_equal(&pcs);
    assert_eq!(count(&pcs[2], "app_use"), 87);
}

#[test]
fn a_pc_away_for_more_than_30_days_gets_a_resync() {
    let mut pcs = three();
    let mut net = Net::new(&pcs);
    for d in 1..=33 {
        pcs[0].app_row("discord", day_start(d) + 9 * HOUR, 30 * 60_000);
        pcs[1].app_row("com.hnc.discord", day_start(d) + 11 * HOUR, 25 * 60_000);
        pcs[2].app_row("discord.desktop", day_start(d) + 20 * HOUR, 5 * 60_000);
        if d == 3 {
            pcs[0].limit("discord", 60, now_of(d));
        }
        net.send(&mut pcs, &[0, 1], now_of(d));
        net.run(&mut pcs, Order::Fifo, false, &[2], now_of(d), DAY0 + d);
        for p in 0..3 {
            expire_away(&mut pcs[p].store, now_of(d)).unwrap();
        }
    }
    // C was away for more than 30 days: A and B stopped holding rows for it.
    assert!(count(&pcs[0], "outbox") < 50, "the outbox of A stays small (it holds {})", count(&pcs[0], "outbox"));
    // It comes back and asks A and B; they ask it too. Nothing was lost.
    net.release(2);
    net.queue.clear();
    net.held.clear();
    net.request(&mut pcs, 2, 0, now_of(34));
    net.request(&mut pcs, 2, 1, now_of(34));
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(34), DAY0 + 34);
    net.send(&mut pcs, &[0, 1, 2], now_of(34));
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(34), DAY0 + 34);
    // The rest of the sync: what C made while away goes out through the resync answers of A and B, and C's answers.
    net.request(&mut pcs, 0, 2, now_of(34));
    net.request(&mut pcs, 1, 2, now_of(34));
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(34), DAY0 + 34);
    assert_equal(&pcs);
    assert_eq!(count(&pcs[2], "app_use"), 99);
}

#[test]
fn deleted_data_stays_deleted_and_the_totals_follow() {
    let mut pcs = vec![Pc::new("a", 1), Pc::new("b", 2)];
    link_all(&mut pcs);
    first_sync(&mut pcs);
    for d in 1..=5 {
        pcs[0].app_row("discord", day_start(d) + 9 * HOUR, 30 * 60_000);
        pcs[1].app_row("com.hnc.discord", day_start(d) + 9 * HOUR, 10 * 60_000);
    }
    let mut net = Net::new(&pcs);
    net.send(&mut pcs, &[0, 1], now_of(5));
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(5), DAY0 + 5);
    // A copy of what A said before the delete, held back by the network.
    pcs[0].app_row("discord", day_start(3) + 20 * HOUR, 5 * 60_000);
    net.send(&mut pcs, &[0], now_of(5));
    let late = std::mem::take(&mut net.queue);
    // B deletes days 2 and 3 of every PC.
    let when = When { now_ms: now_of(6), today: DAY0 + 6 };
    let b_uid = pcs[1].uid;
    pcs[1].store.delete_range(b_uid, DAY0 + 2, DAY0 + 3, &when).unwrap();
    net.send(&mut pcs, &[1], now_of(6));
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(6), DAY0 + 6);
    assert_eq!(count(&pcs[0], "app_use"), 6, "A lost the rows of days 2 and 3 (10 - 4)");
    // The late bundle arrives after the delete record: its row of day 3 started before the delete, so it stays out.
    net.queue = late;
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(7), DAY0 + 7);
    net.send(&mut pcs, &[0, 1], now_of(7));
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(7), DAY0 + 7);
    assert_equal(&pcs);
    assert_eq!(count(&pcs[1], "app_use"), 6);
    // "Delete all" has `day_to` at the end of time. A row made after it is a new row and is kept (the `made_ms` test of 8.3).
    pcs[1].store.delete_all(b_uid, &When { now_ms: now_of(8), today: DAY0 + 8 }).unwrap();
    net.send(&mut pcs, &[1], now_of(8));
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(8), DAY0 + 8);
    assert_eq!(count(&pcs[0], "app_use"), 0);
    assert_eq!(count(&pcs[0], "day_total"), 0);
    pcs[0].app_row("discord", day_start(9) + 8 * HOUR, 10 * 60_000);
    net.send(&mut pcs, &[0], now_of(9));
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(9), DAY0 + 9);
    assert_equal(&pcs);
    assert_eq!(count(&pcs[1], "app_use"), 1);
}

#[test]
fn the_later_config_change_wins_also_with_a_slow_clock() {
    let mut pcs = vec![Pc::new("a", 1), Pc::new("b", 2)];
    link_all(&mut pcs);
    first_sync(&mut pcs);
    pcs[0].app_row("discord", day_start(1) + 9 * HOUR, 60_000);
    let mut net = Net::new(&pcs);
    // A sets a limit; B sees it; B's clock is an hour behind; B changes it after seeing A's.
    let a_at = pcs[0].limit("discord", 60, now_of(1));
    net.send(&mut pcs, &[0], now_of(1));
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(1), DAY0 + 1);
    let b_at = pcs[1].limit("discord", 30, now_of(1) - HOUR);
    assert!(b_at > a_at, "the hybrid clock puts B's later change after A's");
    net.send(&mut pcs, &[1], now_of(1));
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(1), DAY0 + 1);
    assert_equal(&pcs);
    let min: i64 = pcs[0].store.conn().query_row("SELECT daily_min FROM app_limit", [], |r| r.get(0)).unwrap();
    assert_eq!(min, 30);
    // Two PCs change the same setting while apart: the later change wins on both, whatever the order.
    pcs[0].setting("goal.minutes", 100, now_of(2));
    pcs[1].setting("goal.minutes", 200, now_of(2) + 1000);
    net.send(&mut pcs, &[0, 1], now_of(3));
    net.run(&mut pcs, Order::Lifo, false, &[], now_of(3), DAY0 + 3);
    assert_equal(&pcs);
    // A removal wins over an older put that arrives late.
    let old_put = pcs[0].limit("discord", 90, now_of(4));
    net.send(&mut pcs, &[0], now_of(4));
    let late = std::mem::take(&mut net.queue);
    pcs[1].unlimit("discord", now_of(4) + 5000);
    net.send(&mut pcs, &[1], now_of(4));
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(4), DAY0 + 4);
    net.queue = late;
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(5), DAY0 + 5);
    let _ = old_put;
    assert_equal(&pcs);
    assert_eq!(count(&pcs[0], "app_limit"), 0);
    assert_eq!(count(&pcs[1], "app_limit"), 0);
}

fn craft(from: &Pc, to: &Pc, kind: u8, body: serde_json::Value) -> Vec<u8> {
    let keys = crate::member::self_keys(from.store.conn(), &from.user).unwrap();
    let inner = crate::crypto::Inner {
        from: from.id, to: to.id, msg_id: crate::util::random().unwrap(), sent_ms: now_of(1), kind, body: serde_json::to_vec(&body).unwrap(),
    };
    crate::crypto::seal(&keys.sign_sk, &to.card.kem_pk, &inner).unwrap()
}

#[test]
fn bad_messages_are_refused() {
    let mut pcs = three();
    pcs[0].app_row("discord", day_start(1) + 9 * HOUR, 60_000);
    let a_user = pcs[0].user;
    let out = send_pending(&mut pcs[0].store, &a_user, now_of(1)).unwrap();
    let env = out.iter().find(|(m, _)| *m == pcs[1].id).unwrap().1.clone();
    let user = pcs[1].user;
    // A changed byte, a wrong recipient, a size that is not a step.
    let mut bad = env.clone();
    bad[100] ^= 1;
    assert!(matches!(receive(&mut pcs[1].store, &user, now_of(1), DAY0 + 1, &bad).unwrap(), Received::Dropped(_)));
    let user2 = pcs[2].user;
    assert!(matches!(receive(&mut pcs[2].store, &user2, now_of(1), DAY0 + 1, &env).unwrap(), Received::Dropped(_)));
    assert!(matches!(receive(&mut pcs[1].store, &user, now_of(1), DAY0 + 1, &env[..env.len() - 1]).unwrap(), Received::Dropped(_)));
    // A message signed by someone else's key: C signs, claiming to be A.
    let keys_c = crate::member::self_keys(pcs[2].store.conn(), &pcs[2].user).unwrap();
    let inner = crate::crypto::Inner { from: pcs[0].id, to: pcs[1].id, msg_id: [9; 16], sent_ms: 1, kind: 1, body: b"{}".to_vec() };
    let forged = crate::crypto::seal(&keys_c.sign_sk, &pcs[1].card.kem_pk, &inner).unwrap();
    assert!(matches!(receive(&mut pcs[1].store, &user, now_of(1), DAY0 + 1, &forged).unwrap(), Received::Dropped("signature")));
    // A bundle that names B's own device: B never takes rows for its own device.
    let b_dev = hex_of(&pcs[1].card.device);
    let body = serde_json::json!({ "v": 1, "devices": [ { "uuid": b_dev, "os": "windows", "label": "x", "member": hex_of(&pcs[0].id) } ],
        "apps": [ { "key": "x", "name": "x" } ],
        "rows": { "app_use": [ { "dev": b_dev, "seq": 5, "app": "x", "day": DAY0 + 1, "start_ms": day_start(1), "end_ms": day_start(1) + 1000, "off_min": 0, "flags": 0 } ] } });
    let e = craft(&pcs[0], &pcs[1], 1, body);
    match receive(&mut pcs[1].store, &user, now_of(1), DAY0 + 1, &e).unwrap() {
        Received::Applied { report, .. } => assert_eq!((report.rows_new, report.dropped), (0, 2)), // the device, then its row
        _ => panic!("a bundle was expected"),
    }
    assert_eq!(count(&pcs[1], "app_use"), 0);
    // Settings that never travel are refused by name, the rest of the message is applied.
    let a_dev = hex_of(&pcs[0].card.device);
    let body = serde_json::json!({ "v": 1, "devices": [ { "uuid": a_dev, "os": "windows", "label": "x", "member": hex_of(&pcs[0].id) } ],
        "settings": [ { "key": "retention.months", "value": 1, "changed_ms": 5, "changed_dev": a_dev },
                      { "key": "device.ui.window_state", "value": "x", "changed_ms": 5, "changed_dev": a_dev },
                      { "key": "goal.minutes", "value": 10, "changed_ms": 5, "changed_dev": a_dev } ] });
    let e = craft(&pcs[0], &pcs[1], 1, body);
    match receive(&mut pcs[1].store, &user, now_of(1), DAY0 + 1, &e).unwrap() {
        Received::Applied { report, .. } => assert_eq!((report.config_applied, report.dropped), (1, 2)),
        _ => panic!("a bundle was expected"),
    }
    // A removed member is no longer heard.
    let a_id = pcs[0].id;
    remove_member(&mut pcs[1].store, &a_id, now_of(2)).unwrap();
    let e = craft(&pcs[0], &pcs[1], 1, serde_json::json!({ "v": 1 }));
    assert!(matches!(receive(&mut pcs[1].store, &user, now_of(2), DAY0 + 2, &e).unwrap(), Received::Dropped("sender removed")));
}

#[test]
fn a_replayed_resync_request_or_old_message_is_refused() {
    let mut pcs = three();
    let user = pcs[1].user;
    // A resync request is answered once. The same envelope again does nothing.
    let e = craft(&pcs[0], &pcs[1], crate::crypto::KIND_RESYNC_REQUEST, serde_json::json!({ "v": 1, "id": "00", "from_day": 0 }));
    assert!(matches!(receive(&mut pcs[1].store, &user, now_of(1), DAY0 + 1, &e).unwrap(), Received::ResyncAnswered { .. }));
    assert!(matches!(receive(&mut pcs[1].store, &user, now_of(1), DAY0 + 1, &e).unwrap(), Received::Dropped("repeat")));
    // An old message of any kind is refused, also one that was never seen.
    let keys = crate::member::self_keys(pcs[0].store.conn(), &pcs[0].user).unwrap();
    let inner = crate::crypto::Inner {
        from: pcs[0].id, to: pcs[1].id, msg_id: [5; 16], sent_ms: now_of(1), kind: crate::crypto::KIND_ACK, body: b"{}".to_vec(),
    };
    let old = crate::crypto::seal(&keys.sign_sk, &pcs[1].card.kem_pk, &inner).unwrap();
    assert!(matches!(receive(&mut pcs[1].store, &user, now_of(70), DAY0 + 70, &old).unwrap(), Received::Dropped("too old")));
    assert!(matches!(receive(&mut pcs[1].store, &user, now_of(2), DAY0 + 2, &old).unwrap(), Received::Acked));
}

fn state_of(pc: &Pc, id: &[u8; 16]) -> MemberState {
    members(&pc.store).unwrap().into_iter().find(|m| m.0 == hex_of(id)).expect("a known member").2
}

/// Hand every envelope to `to` and collect what it answers. Each one must be an event.
fn deliver_events(to: &mut Pc, now: i64, envs: &[Vec<u8>]) -> (Vec<[u8; 16]>, Vec<Vec<u8>>) {
    let user = to.user;
    let (mut removed, mut acks) = (Vec::new(), Vec::new());
    for env in envs {
        match receive(&mut to.store, &user, now, DAY0 + 1, env).unwrap() {
            Received::Event { removed: r, left: l, replies } => {
                removed.extend(l);
                removed.extend(r);
                acks.extend(replies);
            }
            _ => panic!("an event was expected"),
        }
    }
    (removed, acks)
}

#[test]
fn a_pc_removed_on_another_pc_is_removed_on_the_third_and_stops_syncing() {
    let mut pcs = three();
    let (a, b, c) = (pcs[0].id, pcs[1].id, pcs[2].id);
    let au = pcs[0].user;
    // The person removes C on A. A tells B (removed, then roster).
    remove_member(&mut pcs[0].store, &c, now_of(1)).unwrap();
    announce_removed(&mut pcs[0].store, &au, &[c], now_of(1)).unwrap();
    assert!(waiting_controls(&pcs[0].store, &c).unwrap().is_empty(), "nothing waits for the removed PC");
    let waiting: Vec<Vec<u8>> = waiting_controls(&pcs[0].store, &b).unwrap().into_iter().map(|(_, e)| e).collect();
    assert_eq!(waiting.len(), 2, "a removed event and a roster");
    let (removed, acks) = deliver_events(&mut pcs[1], now_of(1), &waiting);
    assert_eq!(removed, vec![c], "the first event takes C away; the roster has nothing new");
    assert_eq!(state_of(&pcs[1], &c), MemberState::Removed);
    assert_eq!(state_of(&pcs[1], &a), MemberState::Active);
    // The acks reach A: nothing waits any more.
    assert_eq!(acks.len(), 2);
    for e in &acks {
        assert!(matches!(receive(&mut pcs[0].store, &au, now_of(1), DAY0 + 1, e).unwrap(), Received::Acked));
    }
    assert!(waiting_controls(&pcs[0].store, &b).unwrap().is_empty());
    // The same events again change nothing (a resend after a lost ack).
    let (again, _) = deliver_events(&mut pcs[1], now_of(1), &waiting);
    assert!(again.is_empty());
    // C is still sending: B drops it, and A and B send nothing to C.
    pcs[2].app_row("discord", day_start(1) + 9 * HOUR, 60_000);
    let cu = pcs[2].user;
    let out = send_pending(&mut pcs[2].store, &cu, now_of(1)).unwrap();
    let to_b = out.iter().find(|(m, _)| *m == b).expect("C still has B as a member").1.clone();
    let bu = pcs[1].user;
    assert!(matches!(receive(&mut pcs[1].store, &bu, now_of(1), DAY0 + 1, &to_b).unwrap(), Received::Dropped("sender removed")));
    pcs[1].app_row("discord", day_start(1) + 10 * HOUR, 60_000);
    let out = send_pending(&mut pcs[1].store, &bu, now_of(1)).unwrap();
    assert!(out.iter().all(|(m, _)| *m != c), "B sends nothing to a removed PC");
}

#[test]
fn a_pc_that_leaves_tells_the_others_and_is_marked_left() {
    let mut pcs = three();
    let (a, b, c) = (pcs[0].id, pcs[1].id, pcs[2].id);
    let au = pcs[0].user;
    // A leaves. Every member is removed on A, and A made one `left` event for each of B and C.
    let envs = leave_group(&mut pcs[0].store, &au, now_of(1)).unwrap();
    assert_eq!(envs.len(), 2);
    assert_eq!(state_of(&pcs[0], &b), MemberState::Removed);
    assert_eq!(state_of(&pcs[0], &c), MemberState::Removed);
    let to_b = envs.iter().find(|e| crate::crypto::envelope_to(e) == Some(b)).expect("an event for B").clone();
    let (gone, acks) = deliver_events(&mut pcs[1], now_of(1), &[to_b.clone()]);
    assert_eq!(gone, vec![a], "A is gone on B");
    assert_eq!(state_of(&pcs[1], &a), MemberState::Left);
    assert_eq!(state_of(&pcs[1], &c), MemberState::Active, "C is not touched");
    assert_eq!(acks.len(), 1);
    // B sends nothing to A now, and a message from A is not heard.
    let bu = pcs[1].user;
    pcs[1].app_row("discord", day_start(1) + 10 * HOUR, 60_000);
    let out = send_pending(&mut pcs[1].store, &bu, now_of(1)).unwrap();
    assert!(out.iter().all(|(m, _)| *m != a));
    // The same event again changes nothing.
    // A replayed message is refused, or at least changes nothing.
    match receive(&mut pcs[1].store, &bu, now_of(1), DAY0 + 1, &to_b).unwrap() {
        Received::Dropped(_) => {}
        Received::Event { removed, left, .. } => assert!(removed.into_iter().count() == 0 && left.into_iter().count() == 0),
        _ => panic!("a replayed event must be dropped or change nothing"),
    }
    // A PC cannot make another PC leave: `left` is about the sender only.
    let e = craft(&pcs[2], &pcs[1], crate::crypto::KIND_EVENT, serde_json::json!({ "v": 1, "event": "left", "member": hex_of(&b), "event_id": hex_of(&[8; 16]) }));
    deliver_events(&mut pcs[1], now_of(1), &[e]);
    assert_eq!(state_of(&pcs[1], &c), MemberState::Active);
}

#[test]
fn who_may_remove_whom() {
    // A has B as its child and C as its own PC; C has A as its own PC.
    let mut pcs = vec![Pc::new("a", 1), Pc::new("b", 2), Pc::new("c", 3)];
    let cards: Vec<Card> = pcs.iter().map(|p| p.card.clone()).collect();
    let (au, bu, cu) = (pcs[0].user, pcs[1].user, pcs[2].user);
    add_member(&mut pcs[0].store, &au, &cards[1], Kind::MyChild, now_of(0)).unwrap();
    add_member(&mut pcs[0].store, &au, &cards[2], Kind::SelfLink, now_of(0)).unwrap();
    add_member(&mut pcs[1].store, &bu, &cards[0], Kind::MyParent, now_of(0)).unwrap();
    add_member(&mut pcs[2].store, &cu, &cards[0], Kind::SelfLink, now_of(0)).unwrap();
    let (a, b, c) = (pcs[0].id, pcs[1].id, pcs[2].id);
    let event = |from: &Pc, to: &Pc, body: serde_json::Value| craft(from, to, crate::crypto::KIND_EVENT, body);
    // The child's PC may not remove a PC of the parent's person.
    let e = event(&pcs[1], &pcs[0], serde_json::json!({ "v": 1, "event": "removed", "member": hex_of(&c), "event_id": hex_of(&[1; 16]) }));
    let (removed, acks) = deliver_events(&mut pcs[0], now_of(1), &[e]);
    assert!(removed.is_empty());
    assert_eq!(acks.len(), 1, "a refused event is acked all the same");
    assert_eq!(state_of(&pcs[0], &c), MemberState::Active);
    // A roster from the child's PC does not remove anyone either.
    let e = event(&pcs[1], &pcs[0], serde_json::json!({ "v": 1, "event": "roster", "event_id": hex_of(&[2; 16]),
        "members": [ { "member": hex_of(&c), "kind": "self", "state": 2 } ] }));
    assert!(deliver_events(&mut pcs[0], now_of(1), &[e]).0.is_empty());
    assert_eq!(state_of(&pcs[0], &c), MemberState::Active);
    // A PC of the same person may not remove the child's PC (it is not one of the person's own PCs).
    let e = event(&pcs[2], &pcs[0], serde_json::json!({ "v": 1, "event": "removed", "member": hex_of(&b), "event_id": hex_of(&[3; 16]) }));
    assert!(deliver_events(&mut pcs[0], now_of(1), &[e]).0.is_empty());
    assert_eq!(state_of(&pcs[0], &b), MemberState::Active);
    // Nobody removes the PC that gets the event.
    let e = event(&pcs[2], &pcs[0], serde_json::json!({ "v": 1, "event": "removed", "member": hex_of(&a), "event_id": hex_of(&[4; 16]) }));
    assert!(deliver_events(&mut pcs[0], now_of(1), &[e]).0.is_empty());
    // The child's PC may remove itself.
    let e = event(&pcs[1], &pcs[0], serde_json::json!({ "v": 1, "event": "removed", "member": hex_of(&b), "event_id": hex_of(&[5; 16]) }));
    assert_eq!(deliver_events(&mut pcs[0], now_of(1), &[e]).0, vec![b]);
    assert_eq!(state_of(&pcs[0], &b), MemberState::Removed);
    // A roster adds nobody and turns nobody on (the removal of one own PC by another is tested in the test above).
    let e = event(&pcs[2], &pcs[0], serde_json::json!({ "v": 1, "event": "roster", "event_id": hex_of(&[6; 16]),
        "members": [ { "member": hex_of(&c), "kind": "self", "state": 1 } ] }));
    assert!(deliver_events(&mut pcs[0], now_of(1), &[e]).0.is_empty(), "a roster never turns on or adds anyone");
    assert_eq!(state_of(&pcs[0], &c), MemberState::Active);
}

#[test]
fn the_server_map_tells_which_server_device_a_pc_is() {
    let mut pcs = three();
    let (a, b) = (pcs[0].id, pcs[1].id);
    let au = pcs[0].user;
    assert_eq!(server_device_of(&pcs[1].store, &a).unwrap(), None);
    announce_server_map(&mut pcs[0].store, &au, "dev-a_1", &[b], now_of(1)).unwrap();
    assert!(announce_server_map(&mut pcs[0].store, &au, "../x", &[b], now_of(1)).is_err(), "a device id goes into a web address");
    let waiting: Vec<Vec<u8>> = waiting_controls(&pcs[0].store, &b).unwrap().into_iter().map(|(_, e)| e).collect();
    assert_eq!(waiting.len(), 1);
    deliver_events(&mut pcs[1], now_of(1), &waiting);
    assert_eq!(server_device_of(&pcs[1].store, &a).unwrap().as_deref(), Some("dev-a_1"));
    // A PC cannot name another PC's device.
    let c = pcs[2].id;
    let e = craft(&pcs[0], &pcs[1], crate::crypto::KIND_EVENT, serde_json::json!({ "v": 1, "event": "server_map", "member": hex_of(&c), "device_id": "evil", "event_id": hex_of(&[7; 16]) }));
    deliver_events(&mut pcs[1], now_of(1), &[e]);
    assert_eq!(server_device_of(&pcs[1].store, &c).unwrap(), None);
}

fn hex_of(b: &[u8]) -> String {
    crate::util::hex(b)
}

#[test]
fn the_envelope_hides_everything_but_its_size_step() {
    let mut pcs = vec![Pc::new("a", 1), Pc::new("b", 2)];
    link_all(&mut pcs);
    pcs[0].app_row("SecretAppName", day_start(1) + 9 * HOUR, 60_000);
    let a_user = pcs[0].user;
    let out = send_pending(&mut pcs[0].store, &a_user, now_of(1)).unwrap();
    assert_eq!(out.len(), 1);
    let env = &out[0].1;
    assert!(env.len().is_power_of_two() && env.len() >= 1024 && env.len() <= ENVELOPE_MAX);
    assert_eq!(&env[0..4], b"PLK1");
    assert!(!env.windows(13).any(|w| w == b"SecretAppName"), "the app name is not readable in the envelope");
    assert!(!env.windows(7).any(|w| w == b"discord"));
    // The sender's member id is not in the envelope; the recipient's is.
    assert!(!env.windows(16).any(|w| w == pcs[0].id));
    assert!(env.windows(16).any(|w| w == pcs[1].id));
}

#[test]
fn a_family_child_sends_to_the_parent_and_nothing_comes_back() {
    let mut parent = Pc::new("parent", 1);
    let mut child = Pc::new("child", 2);
    add_member(&mut child.store, &child.user, &parent.card, Kind::MyParent, now_of(0)).unwrap();
    add_member(&mut parent.store, &parent.user, &child.card, Kind::MyChild, now_of(0)).unwrap();
    let mut pcs = vec![parent, child];
    pcs[1].app_row("discord", day_start(1) + 9 * HOUR, 60_000);
    pcs[1].setting("goal.minutes", 60, now_of(1));
    let uid = pcs[1].uid;
    pcs[1].store.set_setting(uid, "ui.theme", Some(SettingValue::Text("Light".into())), now_of(1)).unwrap(); // not in the family list
    pcs[0].app_row("parents-app", day_start(1) + 9 * HOUR, 60_000);
    let mut net = Net::new(&pcs);
    net.send(&mut pcs, &[0, 1], now_of(1));
    net.run(&mut pcs, Order::Fifo, false, &[], now_of(1), DAY0 + 1);
    assert_eq!(count(&pcs[0], "app_use"), 2, "the parent holds the child's row besides its own");
    assert_eq!(count(&pcs[1], "app_use"), 1, "the child got nothing of the parent");
    let on_parent = |k: &str| -> i64 { pcs[0].store.conn().query_row("SELECT count(*) FROM setting WHERE key = ?1", [k], |r| r.get(0)).unwrap() };
    assert_eq!(on_parent("goal.minutes"), 1, "the goal of the child reaches the parent");
    assert_eq!(on_parent("ui.theme"), 0, "a plain setting does not");
    let child_has_parents_app: i64 = pcs[1].store.conn().query_row("SELECT count(*) FROM app WHERE key = 'parents-app'", [], |r| r.get(0)).unwrap();
    assert_eq!(child_has_parents_app, 0, "nothing of the parent reaches the child");
}

#[test]
fn a_pc_in_family_mode_takes_only_rows_from_a_self_member_that_is_not() {
    // Review stage 5 item 4 and stage 6 item 4: the child's second PC (not in family mode) changes a limit; the locked PC keeps its rules.
    let mut pcs = vec![Pc::new("fam-locked", 1), Pc::new("fam-other", 2)];
    link_all(&mut pcs);
    pcs[1].app_row("discord", day_start(1) + 9 * HOUR, 60_000);
    pcs[1].limit("discord", 30, now_of(1));
    let user1 = pcs[1].user;
    let out = send_pending(&mut pcs[1].store, &user1, now_of(1)).unwrap();
    let env = out.iter().find(|(m, _)| *m == pcs[0].id).unwrap().1.clone();
    let user0 = pcs[0].user;
    // The card of the other PC says `family_on` false (the default of `Card`), and this PC is in family mode.
    assert!(matches!(receive_family(&mut pcs[0].store, &user0, now_of(1), DAY0 + 1, &env, true).unwrap(), Received::Applied { .. }));
    assert_eq!(count(&pcs[0], "app_use"), 1, "the rows come in");
    assert_eq!(count(&pcs[0], "app_limit"), 0, "the limit does not");
}

#[test]
fn a_backup_holds_no_link_identity_and_a_restore_keeps_the_live_one() {
    // Review stage 6 item 6 (spec/linking.md 3.3).
    let mut pcs = vec![Pc::new("bk-a", 1), Pc::new("bk-b", 2)];
    link_all(&mut pcs);
    let dir = Dir::new("bk-link");
    let folder = dir.0.join("b1");
    let meta = pulse_store::BackupMeta { created_ms: 1, app_version: "test".to_string(), pc_name: "test".to_string() };
    pcs[0].store.backup_job().expect("job").write_folder(&folder, &meta).expect("backup");
    let copy = Store::open(&folder, &OpenParams::new(now_of(0), 1, "test").with_fixed_key(KEY)).expect("open the copy");
    for t in ["link_self", "link_member", "link_device"] {
        assert_eq!(count_of(&copy, t), 0, "the backup holds no row of {t}");
    }
    assert_eq!(count_of(&pcs[0].store, "link_self"), 1);
    // Restore the backup: this PC stays a member of its group, and every member waits for a resync.
    let staged = folder.join("pulse3.db");
    pcs[0].store.restore_staged(&staged, "test").expect("restore");
    assert_eq!(count_of(&pcs[0].store, "link_self"), 1, "the live identity is back after the restore");
    assert_eq!(count_of(&pcs[0].store, "link_member"), 1);
    let waiting: i64 = pcs[0].store.conn().query_row("SELECT count(*) FROM link_member WHERE needs_resync = 1", [], |r| r.get(0)).unwrap();
    assert_eq!(waiting, 1);
}

fn count_of(store: &Store, table: &str) -> i64 {
    store.conn().query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

// ----: the account of the paid sync in the data file ----

#[test]
fn the_sync_token_is_kept_for_one_person_hidden_from_debug_and_left_out_of_every_backup() {
    let mut a = Pc::new("acct-a", 3);
    assert!(account_load(&a.store, &a.user).expect("read").is_none(), "no account before a sign-in, and no table is made by looking");
    let acct = Account {
        server: "http://127.0.0.1:1".to_string(),
        device_id: "d1".to_string(),
        token: "SECRET-TOKEN-OF-THE-TEST".to_string(),
        cursor: 0,
        plan_state: "active".to_string(),
        plan_until_s: None,
        added_ms: 1,
    };
    assert!(account_save(&mut a.store, &a.user, &Account { token: String::new(), ..acct.clone() }).is_err(), "an account needs a token");
    account_save(&mut a.store, &a.user, &acct).expect("save");
    assert_eq!(account_load(&a.store, &a.user).expect("read"), Some(acct.clone()));
    assert!(!format!("{acct:?}").contains("SECRET-TOKEN-OF-THE-TEST"), "Debug hides the token");
    assert!(account_load(&a.store, &[9u8; 16]).expect("read").is_none(), "another person has none");
    account_update_state(&mut a.store, &a.user, 41, "trial", Some(99)).expect("update");
    let got = account_load(&a.store, &a.user).expect("read").expect("account");
    assert_eq!((got.cursor, got.plan_state.as_str(), got.plan_until_s, got.token.as_str()), (41, "trial", Some(99), "SECRET-TOKEN-OF-THE-TEST"));
    // A backup copy never holds the table: a restored PC signs in again (spec/sync-server.md 3, threat A4).
    let dir = Dir::new("acct-backup");
    let folder = dir.0.join("b1");
    a.store
        .backup_job()
        .expect("job")
        .write_folder(&folder, &pulse_store::BackupMeta { created_ms: 1, app_version: "test".to_string(), pc_name: "test".to_string() })
        .expect("backup");
    let copy = Store::open(&folder, &OpenParams::new(now_of(0), 3, "test").with_fixed_key(KEY)).expect("open the copy");
    assert!(account_load(&copy, &a.user).expect("read the copy").is_none(), "the backup holds no token");
    let bytes = std::fs::read(folder.join("pulse3.db")).expect("read the copy file");
    assert!(!bytes.windows(24).any(|w| w == b"SECRET-TOKEN-OF-THE-TEST"), "the token text is not in the copy file");
    // The live file still has it, until the person signs out.
    assert!(account_load(&a.store, &a.user).expect("read").is_some());
    account_clear(&mut a.store, &a.user).expect("clear");
    assert!(account_load(&a.store, &a.user).expect("read").is_none());
}
