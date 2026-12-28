//! The pages of the uninstaller and the way between them (the pages are the approved ones of list 4).
//!
//! Update.exe waits 60 s for the uninstall hook (an earlier step try (e)). So the person has `ASK_SECONDS` for all the pages together, and
//! the answer of a page that nobody answers in time, or that is closed, is "keep my data". This module holds only the way
//! between the pages; the pages themselves (Windows windows) are in `pulse-service/src/os/uninstall_dialog_win.rs`.
//!
//! The parent's PIN comes first on the light version with family mode on: without the right PIN the pages are not shown and the data is
//! kept. It is a speed bump only: Update.exe removes the program in every case, because a hook cannot stop the removal.
//!
//! Way: page 1 (three choices). Keep: end. Let me pick: the pick list, then end. Remove everything: the last question
//! ("Remove Pulse and all its data?"); on yes, the one question of P14 "also delete my Pulse 2 data?" (default no); on no,
//! back to page 1.

use crate::uninstall::{Choice, Pick};

/// All the pages together wait this long. Update.exe kills the hook after 60 s; the removal needs the rest.
pub const ASK_SECONDS: u64 = 50;

/// The choice of page 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum First {
    All,
    Keep,
    Pick,
}

/// The parent's PIN step before the pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinStep {
    /// Not asked: the full version, family mode off, or no service that can say (nothing can be checked).
    NotNeeded,
    /// The parent typed the right PIN.
    Right,
    /// No right PIN: a wrong PIN three times, a closed page, no time left, or a wait after wrong tries.
    NotRight,
}

/// The pages. Each answers `None` when it was closed or the time ran out.
pub trait Pages {
    /// The parent's PIN, asked first on the light version with family mode on (card "Remove Pulse and family mode"). The default
    /// asks nothing.
    fn parent_pin(&mut self) -> PinStep {
        PinStep::NotNeeded
    }
    fn choose(&mut self) -> Option<First>;
    /// The pick list. `None`: closed or no time left.
    fn pick_list(&mut self) -> Option<Pick>;
    /// The last question of "Remove everything". `Some(false)`: "no, go back".
    fn confirm_all(&mut self) -> Option<bool>;
    /// "Also delete my Pulse 2 data?". `Some(false)` is the default answer.
    fn ask_pulse2(&mut self) -> Option<bool>;
}

/// The choice that the pages end in. Anything that is not an explicit answer keeps the data.
pub fn run(pages: &mut dyn Pages) -> Choice {
    if pages.parent_pin() == PinStep::NotRight {
        return Choice::Keep;
    }
    loop {
        match pages.choose() {
            None | Some(First::Keep) => return Choice::Keep,
            Some(First::Pick) => return pages.pick_list().map_or(Choice::Keep, Choice::Pick),
            Some(First::All) => match pages.confirm_all() {
                Some(true) => return if pages.ask_pulse2() == Some(true) { Choice::AllAndPulse2 } else { Choice::All },
                Some(false) => continue,
                None => return Choice::Keep,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        first: Vec<Option<First>>,
        pick: Option<Pick>,
        confirm: Vec<Option<bool>>,
        p2: Option<bool>,
        asked: Vec<&'static str>,
    }
    impl Pages for Fake {
        fn choose(&mut self) -> Option<First> {
            self.asked.push("choose");
            if self.first.is_empty() { None } else { self.first.remove(0) }
        }
        fn pick_list(&mut self) -> Option<Pick> {
            self.asked.push("pick");
            self.pick
        }
        fn confirm_all(&mut self) -> Option<bool> {
            self.asked.push("confirm");
            if self.confirm.is_empty() { None } else { self.confirm.remove(0) }
        }
        fn ask_pulse2(&mut self) -> Option<bool> {
            self.asked.push("pulse2");
            self.p2
        }
    }

    #[test]
    fn without_the_parents_pin_nothing_is_asked_and_the_data_is_kept() {
        struct Gated(PinStep, Fake);
        impl Pages for Gated {
            fn parent_pin(&mut self) -> PinStep {
                self.0
            }
            fn choose(&mut self) -> Option<First> {
                self.1.choose()
            }
            fn pick_list(&mut self) -> Option<Pick> {
                self.1.pick_list()
            }
            fn confirm_all(&mut self) -> Option<bool> {
                self.1.confirm_all()
            }
            fn ask_pulse2(&mut self) -> Option<bool> {
                self.1.ask_pulse2()
            }
        }
        let all = || Fake { first: vec![Some(First::All)], confirm: vec![Some(true)], p2: Some(false), ..Fake::default() };
        let mut no = Gated(PinStep::NotRight, all());
        assert_eq!(run(&mut no), Choice::Keep);
        assert!(no.1.asked.is_empty(), "no page is shown without the PIN");
        for step in [PinStep::Right, PinStep::NotNeeded] {
            assert_eq!(run(&mut Gated(step, all())), Choice::All, "{step:?}");
        }
    }

    #[test]
    fn nobody_answers_so_the_data_is_kept() {
        assert_eq!(run(&mut Fake::default()), Choice::Keep);
    }

    #[test]
    fn keep_my_data_asks_nothing_more() {
        let mut f = Fake { first: vec![Some(First::Keep)], ..Fake::default() };
        assert_eq!(run(&mut f), Choice::Keep);
        assert_eq!(f.asked, ["choose"]);
    }

    #[test]
    fn let_me_pick_gives_the_pick_and_a_closed_list_keeps_the_data() {
        let p = Pick { history: true, safety: false, logs: true };
        let mut f = Fake { first: vec![Some(First::Pick)], pick: Some(p), ..Fake::default() };
        assert_eq!(run(&mut f), Choice::Pick(p));
        let mut g = Fake { first: vec![Some(First::Pick)], pick: None, ..Fake::default() };
        assert_eq!(run(&mut g), Choice::Keep);
    }

    #[test]
    fn remove_everything_needs_the_last_yes_and_the_pulse_2_question_defaults_to_no() {
        let mut f = Fake { first: vec![Some(First::All)], confirm: vec![Some(true)], p2: Some(false), ..Fake::default() };
        assert_eq!(run(&mut f), Choice::All);
        assert_eq!(f.asked, ["choose", "confirm", "pulse2"]);
        let mut g = Fake { first: vec![Some(First::All)], confirm: vec![Some(true)], p2: None, ..Fake::default() };
        assert_eq!(run(&mut g), Choice::All, "no answer to the Pulse 2 question is no");
        let mut h = Fake { first: vec![Some(First::All)], confirm: vec![Some(true)], p2: Some(true), ..Fake::default() };
        assert_eq!(run(&mut h), Choice::AllAndPulse2);
    }

    #[test]
    fn a_no_at_the_last_question_goes_back_and_no_answer_there_keeps_the_data() {
        let mut f = Fake { first: vec![Some(First::All), Some(First::Keep)], confirm: vec![Some(false)], ..Fake::default() };
        assert_eq!(run(&mut f), Choice::Keep);
        assert_eq!(f.asked, ["choose", "confirm", "choose"]);
        let mut g = Fake { first: vec![Some(First::All)], confirm: vec![None], p2: Some(true), ..Fake::default() };
        assert_eq!(run(&mut g), Choice::Keep);
        assert!(!g.asked.contains(&"pulse2"));
    }
}
