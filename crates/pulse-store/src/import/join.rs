//! Two or more old folders into one (data-format 6.6): exact duplicates are merged; a day that both folders counted at
//! the same time is kept from the folder with the bigger total; settings, categories and limits: the later folder wins.
//! The folders come oldest first (`Digital Wellbeing`, `Store package`, `Pulse`). Nothing is written here: only fates change.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::parse::{Fate, Parsed, reason};

/// Two rows overlap when they share more than 1 second (6.6 step 4).
const OVERLAP_MS: i64 = 1000;

pub(crate) fn plan(src: &mut [Parsed]) {
    for k in 1..src.len() {
        let (earlier, rest) = src.split_at_mut(k);
        let later = &mut rest[0];
        merge_exact(earlier, later);
        resolve_overlaps(earlier, later);
        merge_periods(earlier, later);
    }
    config_rows(src);
}

fn merge_exact(earlier: &[Parsed], later: &mut Parsed) {
    let mut app: HashSet<(&str, i64, i64)> = HashSet::new();
    let mut web: HashSet<(&str, &str, i64, i64)> = HashSet::new();
    let mut sound: HashSet<(&str, i64, i64, i64)> = HashSet::new();
    let mut focus: HashSet<(i64, i64)> = HashSet::new();
    let mut seg: HashSet<(i64, i64)> = HashSet::new();
    for e in earlier {
        for it in e.app.items.iter().filter(|i| i.fate == Fate::Carry) {
            let r = it.row.as_ref().expect("a carried row has values");
            app.insert((e.sym(r.key), r.t.start_ms, r.t.end_ms));
        }
        for it in e.web.items.iter().filter(|i| i.fate == Fate::Carry) {
            let r = it.row.as_ref().expect("a carried row has values");
            web.insert((e.sym(r.app_key), e.sym(r.host), r.t.start_ms, r.t.end_ms));
        }
        for it in e.sound.items.iter().filter(|i| i.fate == Fate::Carry) {
            let r = it.row.as_ref().expect("a carried row has values");
            sound.insert((e.sym(r.dev_name), r.dev_type, r.t.start_ms, r.t.end_ms));
        }
        for it in e.focus.items.iter().filter(|i| i.fate == Fate::Carry) {
            let r = it.row.as_ref().expect("a carried row has values");
            focus.insert((r.t.start_ms, r.t.end_ms));
        }
        for it in e.seg.items.iter().filter(|i| i.fate == Fate::Carry) {
            let r = it.row.as_ref().expect("a carried row has values");
            seg.insert((r.t.start_ms, r.t.end_ms));
        }
    }
    let strs = &later.strings;
    for it in later.app.items.iter_mut().filter(|i| i.fate == Fate::Carry) {
        let r = it.row.as_ref().expect("a carried row has values");
        if app.contains(&(strs[r.key as usize].as_str(), r.t.start_ms, r.t.end_ms)) {
            it.fate = Fate::Merged;
        }
    }
    for it in later.web.items.iter_mut().filter(|i| i.fate == Fate::Carry) {
        let r = it.row.as_ref().expect("a carried row has values");
        if web.contains(&(strs[r.app_key as usize].as_str(), strs[r.host as usize].as_str(), r.t.start_ms, r.t.end_ms)) {
            it.fate = Fate::Merged;
        }
    }
    for it in later.sound.items.iter_mut().filter(|i| i.fate == Fate::Carry) {
        let r = it.row.as_ref().expect("a carried row has values");
        if sound.contains(&(strs[r.dev_name as usize].as_str(), r.dev_type, r.t.start_ms, r.t.end_ms)) {
            it.fate = Fate::Merged;
        }
    }
    for it in later.focus.items.iter_mut().filter(|i| i.fate == Fate::Carry) {
        let r = it.row.as_ref().expect("a carried row has values");
        if focus.contains(&(r.t.start_ms, r.t.end_ms)) {
            it.fate = Fate::Merged;
        }
    }
    for it in later.seg.items.iter_mut().filter(|i| i.fate == Fate::Carry) {
        let r = it.row.as_ref().expect("a carried row has values");
        if seg.contains(&(r.t.start_ms, r.t.end_ms)) {
            it.fate = Fate::Merged;
        }
    }
}

type Spans = BTreeMap<i64, Vec<(i64, i64)>>;

fn spans_app(p: &Parsed) -> Spans {
    let mut m: Spans = BTreeMap::new();
    for it in p.app.items.iter().filter(|i| i.fate == Fate::Carry) {
        let r = it.row.as_ref().expect("a carried row has values");
        m.entry(r.t.day).or_default().push((r.t.start_ms, r.t.end_ms));
    }
    m
}

fn spans_seg(p: &Parsed) -> Spans {
    let mut m: Spans = BTreeMap::new();
    for it in p.seg.items.iter().filter(|i| i.fate == Fate::Carry) {
        let r = it.row.as_ref().expect("a carried row has values");
        m.entry(r.t.day).or_default().push((r.t.start_ms, r.t.end_ms));
    }
    m
}

fn overlaps(a: &[(i64, i64)], b: &[(i64, i64)]) -> bool {
    a.iter().any(|x| b.iter().any(|y| x.1.min(y.1) - x.0.max(y.0) > OVERLAP_MS))
}

fn total(a: &[(i64, i64)]) -> i64 {
    a.iter().map(|(s, e)| e - s).sum()
}

fn resolve_overlaps(earlier: &mut [Parsed], later: &mut Parsed) {
    let mut e_app: Spans = BTreeMap::new();
    let mut e_seg: Spans = BTreeMap::new();
    for e in earlier.iter() {
        for (d, v) in spans_app(e) {
            e_app.entry(d).or_default().extend(v);
        }
        for (d, v) in spans_seg(e) {
            e_seg.entry(d).or_default().extend(v);
        }
    }
    let (l_app, l_seg) = (spans_app(later), spans_seg(later));
    let days: BTreeSet<i64> = l_app.keys().chain(l_seg.keys()).copied().collect();
    for d in days {
        let (la, ea) = (l_app.get(&d), e_app.get(&d));
        let (a, b) = match (la, ea) {
            (Some(la), Some(ea)) => (la, ea),
            _ => match (l_seg.get(&d), e_seg.get(&d)) {
                (Some(ls), Some(es)) => (ls, es),
                _ => continue,
            },
        };
        if !overlaps(a, b) {
            continue; // 6.6 step 4, "no overlap": both folders counted different parts of the day; keep all
        }
        // The folder with the bigger total keeps the day; a tie goes to the later folder.
        if total(b) > total(a) {
            set_day_fate(later, d);
        } else {
            for e in earlier.iter_mut() {
                set_day_fate(e, d);
            }
        }
    }
}

/// All rows of a folder for one day, in all tables, and its `ScreenTimePeriod` row, go aside (reason 7).
fn set_day_fate(p: &mut Parsed, day: i64) {
    let q = Fate::Quarantine(reason::OVERLAP);
    macro_rules! each {
        ($t:expr) => {
            for it in $t.items.iter_mut() {
                if it.fate == Fate::Carry && it.row.as_ref().is_some_and(|r| r.t.day == day) {
                    it.fate = q;
                }
            }
        };
    }
    each!(p.app);
    each!(p.seg);
    each!(p.web);
    each!(p.sound);
    each!(p.focus);
    for it in p.period.items.iter_mut() {
        if it.fate == Fate::Carry && it.row.as_ref().is_some_and(|r| r.day == day) {
            it.fate = q;
        }
    }
}

/// Day totals of the later folder against the earlier folders (6.6 step 3). When every usage row of the later folder
/// for a day was merged as an exact duplicate, its day total is a copy and is merged. When only some rows were merged
/// (a day that was copied by hand and then went on), the two folders are one history for that day: the larger day total
/// is kept and the other is merged, so the day is not counted twice. A tie keeps the earlier one.
fn merge_periods(earlier: &mut [Parsed], later: &mut Parsed) {
    // day -> (every usage row of the day is merged, at least one is merged)
    let mut all: HashMap<i64, (bool, bool)> = HashMap::new();
    let mut note = |day: i64, merged: bool| {
        let e = all.entry(day).or_insert((true, false));
        e.0 = e.0 && merged;
        e.1 = e.1 || merged;
    };
    for it in &later.app.items {
        if let Some(r) = &it.row {
            note(r.t.day, it.fate == Fate::Merged);
        }
    }
    for it in &later.seg.items {
        if let Some(r) = &it.row {
            note(r.t.day, it.fate == Fate::Merged);
        }
    }
    for it in later.period.items.iter_mut().filter(|i| i.fate == Fate::Carry) {
        let (day, seconds) = {
            let r = it.row.as_ref().expect("a carried row has values");
            (r.day, r.seconds)
        };
        let Some(&(every, some)) = all.get(&day) else { continue };
        if every {
            it.fate = Fate::Merged;
        } else if some {
            let earlier_seconds: i64 = earlier
                .iter()
                .flat_map(|e| e.period.items.iter())
                .filter(|i| i.fate == Fate::Carry)
                .filter_map(|i| i.row.as_ref())
                .filter(|r| r.day == day)
                .map(|r| r.seconds)
                .sum();
            if earlier_seconds >= seconds {
                it.fate = Fate::Merged;
            } else {
                for e in earlier.iter_mut() {
                    for i in e.period.items.iter_mut().filter(|i| i.fate == Fate::Carry && i.row.as_ref().is_some_and(|r| r.day == day)) {
                        i.fate = Fate::Merged;
                    }
                }
            }
        }
    }
}

/// Settings, categories and limits across folders: the later folder wins (6.6 step 6). A category: the newest
/// `LastUpdated` wins, a tie goes to the later folder.
fn config_rows(src: &mut [Parsed]) {
    let mut cat: HashMap<String, (usize, usize, i64)> = HashMap::new();
    let mut lim: HashMap<String, (usize, usize)> = HashMap::new();
    let mut set: HashMap<&'static str, (usize, usize)> = HashMap::new();
    for s in 0..src.len() {
        for i in 0..src[s].cat.items.len() {
            if src[s].cat.items[i].fate != Fate::Carry {
                continue;
            }
            let (key, ticks) = {
                let r = src[s].cat.items[i].row.as_ref().expect("a carried row has values");
                (r.key.clone(), r.ticks)
            };
            if let Some(&(ps, pi, pticks)) = cat.get(&key) {
                if ticks >= pticks {
                    src[ps].cat.items[pi].fate = Fate::Quarantine(reason::DUPLICATE_CONFIG);
                } else {
                    src[s].cat.items[i].fate = Fate::Quarantine(reason::DUPLICATE_CONFIG);
                    continue;
                }
            }
            cat.insert(key, (s, i, ticks));
        }
        for i in 0..src[s].lim.items.len() {
            if src[s].lim.items[i].fate != Fate::Carry {
                continue;
            }
            let key = src[s].lim.items[i].row.as_ref().expect("a carried row has values").key.clone();
            if let Some(&(ps, pi)) = lim.get(&key) {
                src[ps].lim.items[pi].fate = Fate::Quarantine(reason::DUPLICATE_CONFIG);
            }
            lim.insert(key, (s, i));
        }
        for i in 0..src[s].settings.len() {
            let c = &src[s].settings[i];
            if c.fate != Fate::Carry {
                continue;
            }
            let Some(nk) = c.new_key else { continue };
            if let Some(&(ps, pi)) = set.get(nk) {
                src[ps].settings[pi].fate = Fate::Merged;
            }
            set.insert(nk, (s, i));
        }
    }
}
