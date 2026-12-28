//! Keep an app closed (full version only: a warning of 30 s first).
//!
//! The limits engine says which apps are held now ([`super::limits::Limits::held_apps`]). The keeper turns that list and the
//! list of running programs into actions. Pure logic, as the engines are: it reads only the monotonic time, so a change of
//! the clock or of the time zone cannot move a deadline.
//!
//! For one held app:
//! 1. The first time the keeper sees it running, it warns: [`WARN_MS`] (30 s) before the close, so that work can be saved.
//! 2. After the warning, an app that runs is closed. The first close is polite; a close that follows within
//!    [`FORCE_WITHIN_MS`] of the last one is forced.
//! 3. While the app stays held, the keeper looks again every [`RECHECK_MS`] (5 s): an app that starts again is closed
//!    again at the next look. The app gets no new warning.
//! 4. An app that is not held any more is forgotten. If it is held again later, it gets a new warning.
//!
//! The rule that finds "the same app" (the program file of a process against the key of a limit) is not here: the caller
//! gives the keys of the programs that run. A renamed program file is found by [`Recognizer`]:
//! the system layer gives each process a few identity tokens, and a process whose token was seen on a program with the
//! name of the held app counts as that app.

use pulse_types::model::AppKey;
use std::collections::{HashMap, HashSet};

/// Finds a held app among the running programs even when its program file was renamed.
///
/// Each process has identity tokens that the system layer makes (lower case, one kind per prefix):
/// - Windows: `file:<original file name from the version resource, key form>`, and for a signed program also
///   `sig:<signer>|file:<same>`.
/// - macOS: `sign:<signing id of the code (the bundle id for an app)>`.
/// - Linux: `inode:<device>:<inode>` of the resolved program file (a rename or a hard link keeps it; a copy does not).
///
/// A process counts as the held app when its file name gives the key (the 2.x rule), or its token `file:<key>` names the key,
/// or one of its tokens was seen before on a process whose file name gave the key. The recognizer keeps what it saw.
#[derive(Debug, Default)]
pub struct Recognizer {
    learned: HashMap<String, HashSet<String>>,
}

impl Recognizer {
    pub fn new() -> Recognizer {
        Recognizer::default()
    }

    /// Look at the processes (`name_key`: the key of the program file name; `ids`: its tokens) and learn the tokens of the
    /// ones that the held apps name. Call it before [`Recognizer::is_app`], each time the list is read.
    pub fn learn(&mut self, held: &[Held], procs: &[(String, Vec<String>)]) {
        for h in held {
            let key = h.app.as_str().to_lowercase();
            for (name, ids) in procs {
                if name.eq_ignore_ascii_case(&key) {
                    self.learned.entry(key.clone()).or_default().extend(ids.iter().map(|i| i.to_lowercase()));
                }
            }
        }
    }

    /// The process is the app `app`.
    pub fn is_app(&self, app: &AppKey, name_key: &str, ids: &[String]) -> bool {
        let key = app.as_str().to_lowercase();
        if name_key.eq_ignore_ascii_case(&key) {
            return true;
        }
        let direct = format!("file:{key}");
        let known = self.learned.get(&key);
        let ids: Vec<String> = ids.iter().map(|i| i.to_lowercase()).collect();
        // When the signer of the real program is known and this program is signed, only the signer decides.
        let known_signed = known.is_some_and(|k| k.iter().any(|i| i.starts_with("sig:")));
        if known_signed && ids.iter().any(|i| i.starts_with("sig:")) {
            return known.is_some_and(|k| ids.iter().any(|i| i.starts_with("sig:") && k.contains(i)));
        }
        if known.is_some_and(|k| ids.iter().any(|i| k.contains(i))) {
            return true;
        }
        // The original file name names the app.
        ids.iter().any(|i| *i == direct)
    }

    /// Forget the apps that are not held any more.
    pub fn retain(&mut self, held: &[Held]) {
        self.learned.retain(|k, _| held.iter().any(|h| h.app.as_str().eq_ignore_ascii_case(k)));
    }
}

/// The warning before the close.
pub const WARN_MS: u64 = 30_000;
/// How often a held app is looked at: an app that starts again is closed again within this time.
pub const RECHECK_MS: u64 = 5_000;
/// A close that follows an earlier close this soon is forced.
pub const FORCE_WITHIN_MS: u64 = 15_000;

/// Why an app is held. The words of the alert follow it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoldReason {
    /// A limit was reached.
    Limit,
}

/// An app that must stay closed, with the name to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub app: AppKey,
    pub name: String,
    pub reason: HoldReason,
}

/// What the service must do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// Tell the person: the app closes in `seconds`.
    Warn { app: AppKey, name: String, seconds: u64 },
    /// Close the app. `force` after a polite close did not work. `announce` is true for the first close of a run: the person
    /// sees who closed it and why.
    Close { app: AppKey, name: String, force: bool, announce: bool, reason: HoldReason },
}

#[derive(Debug)]
struct State {
    close_from_mono: u64,
    last_close_mono: Option<u64>,
    announced: bool,
}

#[derive(Debug, Default)]
pub struct Keeper {
    held: HashMap<String, State>,
}

impl Keeper {
    pub fn new() -> Keeper {
        Keeper::default()
    }

    /// One step. `held` is the list now, `running` the keys of the programs that run (of this user), `now` the monotonic ms.
    /// Answers the actions and the next moment at which the keeper must look again (None when nothing is held).
    pub fn step(&mut self, held: &[Held], running: &dyn Fn(&AppKey) -> bool, now: u64) -> (Vec<Act>, Option<u64>) {
        let mut acts = Vec::new();
        self.held.retain(|k, _| held.iter().any(|h| h.app.as_str().eq_ignore_ascii_case(k)));
        let mut next: Option<u64> = None;
        for h in held {
            let key = h.app.as_str().to_lowercase();
            if !self.held.contains_key(&key) && !running(&h.app) {
                // Held, but not running: nothing to warn about. Look again soon.
                next = Some(next.map_or(now + RECHECK_MS, |n| n.min(now + RECHECK_MS)));
                continue;
            }
            let st = self.held.entry(key).or_insert_with(|| {
                acts.push(Act::Warn { app: h.app.clone(), name: h.name.clone(), seconds: WARN_MS / 1000 });
                State { close_from_mono: now + WARN_MS, last_close_mono: None, announced: false }
            });
            let due = if now < st.close_from_mono {
                st.close_from_mono
            } else {
                if running(&h.app) {
                    let ready = st.last_close_mono.is_none_or(|l| now >= l + RECHECK_MS);
                    if ready {
                        let force = st.last_close_mono.is_some_and(|l| now < l + FORCE_WITHIN_MS);
                        let announce = !st.announced;
                        st.announced = true;
                        st.last_close_mono = Some(now);
                        acts.push(Act::Close { app: h.app.clone(), name: h.name.clone(), force, announce, reason: h.reason });
                    }
                } else {
                    // The app is gone: the next start is a new run that the person must see explained.
                    st.announced = false;
                    st.last_close_mono = None;
                }
                now + RECHECK_MS
            };
            next = Some(next.map_or(due, |n| n.min(due)));
        }
        (acts, next)
    }
}

/// What the service must do for bedtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BedAct {
    /// Tell the person: the screen locks in `seconds`.
    Warn { seconds: u64 },
    /// Lock the screen (full version).
    Lock,
    /// Grey the screen (light version, where the system allows it).
    GreyOn,
    /// The window ended: the grey screen goes.
    GreyOff,
}

/// Bedtime acts at its START, not at its end: the full version warns 30 s ahead and then locks the screen; the light version
/// greys the screen where the system allows it and ungreys it when the window ends. It acts only on a real change seen here:
/// a service that starts inside the window does nothing until the next window. Like [`Keeper`], it reads only the monotonic time.
#[derive(Debug, Default)]
pub struct BedtimeKeeper {
    prev: Option<bool>,
    lock_at: Option<u64>,
    grey: bool,
}

impl BedtimeKeeper {
    pub fn new() -> BedtimeKeeper {
        BedtimeKeeper::default()
    }

    /// One step. `active`: the bedtime window is open now. `full`: the full version. `lock`: the switch of this bedtime:
    /// off for a bedtime that came from 2.x, which never locked the screen. Off turns off ONLY the lock and its 30 s warning (the
    /// warning says the screen will lock); the grey of the light version stays. The 2.x start toast and visual cue are not made
    /// here: the wind-down engine raises them as the 2.x settings say, whatever `lock` is.
    /// Answers the actions and the next moment to look again (the lock moment), or None.
    pub fn step(&mut self, active: bool, full: bool, lock: bool, now: u64) -> (Vec<BedAct>, Option<u64>) {
        let mut acts = Vec::new();
        let started = active && self.prev == Some(false);
        let ended = !active && self.prev == Some(true);
        self.prev = Some(active);
        if !lock {
            self.lock_at = None;
        }
        if started {
            if full {
                if lock {
                    acts.push(BedAct::Warn { seconds: WARN_MS / 1000 });
                    self.lock_at = Some(now + WARN_MS);
                }
            } else {
                self.grey = true;
                acts.push(BedAct::GreyOn);
            }
        }
        if ended {
            self.lock_at = None;
            if std::mem::take(&mut self.grey) {
                acts.push(BedAct::GreyOff);
            }
        }
        if let Some(t) = self.lock_at {
            if now >= t {
                self.lock_at = None;
                acts.push(BedAct::Lock);
            }
        }
        (acts, self.lock_at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(name: &str) -> Held {
        Held { app: AppKey::new(name).unwrap(), name: name.to_string(), reason: HoldReason::Limit }
    }

    #[test]
    fn warns_first_then_closes_after_30_s_then_closes_again_within_5_s() {
        let mut k = Keeper::new();
        let h = [held("game")];
        let (a, next) = k.step(&h, &|_| true, 1_000);
        assert!(matches!(a.as_slice(), [Act::Warn { seconds: 30, .. }]));
        assert_eq!(next, Some(31_000));
        // Inside the warning an app that runs is not closed.
        let (a, _) = k.step(&h, &|_| true, 20_000);
        assert!(a.is_empty());
        // At the end of the warning: a polite close that is announced.
        let (a, next) = k.step(&h, &|_| true, 31_000);
        assert_eq!(a, vec![Act::Close { app: h[0].app.clone(), name: "game".into(), force: false, announce: true, reason: HoldReason::Limit }]);
        assert_eq!(next, Some(36_000));
        // Still there at the next look: forced, not announced again.
        let (a, _) = k.step(&h, &|_| true, 36_000);
        assert!(matches!(a.as_slice(), [Act::Close { force: true, announce: false, .. }]));
        // The app is gone, then starts again: closed at the next look, and the person is told again.
        let (a, _) = k.step(&h, &|_| false, 41_000);
        assert!(a.is_empty());
        let (a, next) = k.step(&h, &|_| true, 46_000);
        assert!(matches!(a.as_slice(), [Act::Close { force: false, announce: true, .. }]));
        assert_eq!(next, Some(51_000));
    }

    #[test]
    fn a_renamed_program_is_the_held_app_by_its_tokens() {
        let h = [held("game")];
        let app = &h[0].app;
        let mut r = Recognizer::new();
        // Before the original is seen, only the original file name of a Windows copy names the app.
        assert!(!r.is_app(app, "other", &["inode:1:7".into()]));
        assert!(r.is_app(app, "other", &["file:game".into()]));
        // The original runs: its tokens are learned. A renamed program with the same token is the app.
        r.learn(&h, &[("game".into(), vec!["inode:1:7".into(), "sign:com.x.game".into()]), ("tool".into(), vec!["inode:1:9".into()])]);
        assert!(r.is_app(app, "other", &["inode:1:7".into()]));
        assert!(r.is_app(app, "renamed", &["sign:COM.X.GAME".into()]));
        assert!(!r.is_app(app, "tool", &["inode:1:9".into()]));
        // A released app is forgotten.
        r.retain(&[]);
        // The signer: a program with the original name but another signer is not the app once the real signer is known.
        r.learn(&h, &[("game".into(), vec!["file:game".into(), "sig:acme|file:game".into()])]);
        assert!(r.is_app(app, "x", &["file:game".into(), "sig:acme|file:game".into()]));
        assert!(!r.is_app(app, "x", &["file:game".into(), "sig:evil|file:game".into()]));
        assert!(r.is_app(app, "x", &["file:game".into()]));
        r.retain(&[]);
        assert!(!r.is_app(app, "other", &["inode:1:7".into()]));
    }

    #[test]
    fn a_released_app_is_forgotten_and_warned_again_when_held_again() {
        let mut k = Keeper::new();
        let h = [held("game")];
        k.step(&h, &|_| true, 0);
        let (a, next) = k.step(&[], &|_| true, 40_000);
        assert!(a.is_empty());
        assert_eq!(next, None);
        let (a, _) = k.step(&h, &|_| true, 50_000);
        assert!(matches!(a.as_slice(), [Act::Warn { .. }]));
    }

    #[test]
    fn bedtime_locks_at_its_start_after_a_warning_and_never_at_its_end() {
        let mut b = BedtimeKeeper::new();
        // The first look inside the window only records it.
        assert_eq!(b.step(true, true, true, 0), (vec![], None));
        assert_eq!(b.step(false, true, true, 1_000).0, vec![]);
        let (a, next) = b.step(true, true, true, 2_000);
        assert_eq!(a, vec![BedAct::Warn { seconds: 30 }]);
        assert_eq!(next, Some(32_000));
        assert_eq!(b.step(true, true, true, 20_000).0, vec![]);
        assert_eq!(b.step(true, true, true, 32_000), (vec![BedAct::Lock], None));
        // The end of the window does nothing.
        assert_eq!(b.step(false, true, true, 40_000), (vec![], None));
    }

    #[test]
    fn bedtime_that_ends_before_the_lock_never_locks() {
        let mut b = BedtimeKeeper::new();
        b.step(false, true, true, 0);
        b.step(true, true, true, 1_000);
        assert_eq!(b.step(false, true, true, 10_000), (vec![], None));
        assert_eq!(b.step(false, true, true, 40_000).0, vec![]);
    }

    #[test]
    fn light_bedtime_greys_at_the_start_and_clears_at_the_end() {
        let mut b = BedtimeKeeper::new();
        b.step(false, false, true, 0);
        assert_eq!(b.step(true, false, true, 1_000), (vec![BedAct::GreyOn], None));
        assert_eq!(b.step(true, false, true, 2_000).0, vec![]);
        assert_eq!(b.step(false, false, true, 3_000).0, vec![BedAct::GreyOff]);
        assert_eq!(b.step(false, false, true, 4_000).0, vec![]);
    }

    #[test]
    fn bedtime_with_the_lock_off_never_warns_or_locks_but_still_greys_in_the_light_version() {
        let mut b = BedtimeKeeper::new();
        b.step(false, true, false, 0);
        assert_eq!(b.step(true, true, false, 1_000), (vec![], None));
        assert_eq!(b.step(true, true, false, 40_000), (vec![], None));
        assert_eq!(b.step(false, true, false, 50_000), (vec![], None));
        let mut b = BedtimeKeeper::new();
        b.step(false, false, false, 0);
        assert_eq!(b.step(true, false, false, 1_000).0, vec![BedAct::GreyOn]);
        assert_eq!(b.step(false, false, false, 2_000).0, vec![BedAct::GreyOff]);
    }

    #[test]
    fn switching_the_lock_off_inside_the_warning_cancels_the_lock() {
        let mut b = BedtimeKeeper::new();
        b.step(false, true, true, 0);
        assert_eq!(b.step(true, true, true, 1_000).0, vec![BedAct::Warn { seconds: 30 }]);
        assert_eq!(b.step(true, true, false, 5_000), (vec![], None));
        assert_eq!(b.step(true, true, false, 40_000), (vec![], None));
    }
}
