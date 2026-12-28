//!: the store calls that the sync core uses (`save_foreign_row`, `recount_day`, `delete_covered`).

use super::*;

fn totals(e: &Env) -> Vec<String> {
    let c = e.store.conn();
    let mut out = Vec::new();
    for sql in [
        "SELECT user_id, day, dev, screen_ms, imp_ms, segs, app_ms, web_ms, listen_ms, harm_ms, focus_n, focus_ms FROM day_total ORDER BY 1, 2, 3",
        "SELECT user_id, day, dev, app_id, ms, n FROM day_app ORDER BY 1, 2, 3, 4",
    ] {
        let mut st = c.prepare(sql).unwrap();
        let n = st.column_count();
        let rows = st
            .query_map([], |r| Ok((0..n).map(|i| r.get::<_, i64>(i).unwrap_or(-1).to_string()).collect::<Vec<_>>().join(",")))
            .unwrap();
        out.extend(rows.map(|r| r.unwrap()));
    }
    out
}

#[test]
fn recount_makes_the_same_totals_as_the_rows_made_step_by_step() {
    let mut e = Env::new("recount");
    let u = e.user;
    app_row(&mut e.store, u, "a", at(TODAY, 9, 0), at(TODAY, 9, 30)).unwrap();
    app_row(&mut e.store, u, "a", at(TODAY, 10, 0), at(TODAY, 10, 10)).unwrap();
    app_row(&mut e.store, u, "b", at(TODAY, 11, 0), at(TODAY, 11, 5)).unwrap();
    screen_row(&mut e.store, u, at(TODAY, 9, 0), at(TODAY, 11, 5)).unwrap();
    e.store.transaction(|t| t.add_imported_screen_ms(u, TODAY, 3 * MIN)).unwrap();
    let before = totals(&e);
    assert!(!before.is_empty());
    let dev = e.store.dev();
    e.store.transaction(|t| t.recount_day(u, TODAY, dev)).unwrap();
    assert_eq!(totals(&e), before);
}

#[test]
fn a_foreign_row_is_written_once_and_a_covering_delete_removes_it_with_its_totals() {
    let mut e = Env::new("foreign");
    let u = e.user;
    let app = e.store.app_id("a", "a", "").unwrap();
    let id = RowId { dev: 1, seq: 500 };
    let n = NewRow { user: u, start_ms: at(TODAY, 9, 0), off_min: 0, detail: NewDetail::App { app_id: app } };
    let first = e.store.transaction(|t| t.save_foreign_row(id, &n, at(TODAY, 9, 20), 0, None, None)).unwrap();
    let again = e.store.transaction(|t| t.save_foreign_row(id, &n, at(TODAY, 9, 20), 0, None, None)).unwrap();
    assert!(first && !again, "the second write of the same id changes nothing");
    let ms: i64 = e.store.conn().query_row("SELECT app_ms FROM day_total", [], |r| r.get(0)).unwrap();
    assert_eq!(ms, 20 * MIN);
    // A record made before the row started covers nothing; one made after covers it, and the totals go.
    let (n0, _) = e.store.transaction(|t| t.delete_covered(u, 0, None, TODAY, TODAY, at(TODAY, 8, 0), false)).unwrap();
    assert_eq!(n0, 0);
    let (n1, _) = e.store.transaction(|t| t.delete_covered(u, 0, None, TODAY, TODAY, at(TODAY, 12, 0), false)).unwrap();
    assert_eq!(n1, 1);
    let left: i64 = e.store.conn().query_row("SELECT count(*) FROM day_total", [], |r| r.get(0)).unwrap();
    assert_eq!(left, 0);
}
