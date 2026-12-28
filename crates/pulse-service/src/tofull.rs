//! The offer of the full version and the move to it, from the light version (3.0 comes to 2.x
//! users as a normal update that asks once for admin rights).
//!
//! The light version (user mode, data in `%LOCALAPPDATA%\Pulse3`) asks the person one question: switch on the full version? One
//! question and one admin prompt.
//! - No (path e): Pulse stays as it is. The answer is kept in `full-offer.txt` in the light data folder, and Pulse does not ask again
//!   by itself.
//! - Yes (path f): the full install runs elevated (the MSI of `installer/windows`), the person's light service stops (its file is
//!   closed, with no row open), the service of the PC reads the light file into its own file and compares every day total
//!   (`import.light`, data-format 6.7), and only when that has passed the light version is told never to start again (`moved`).
//!   If the compare does not pass, or the move fails, the light version starts again, keeps everything (its folder is never
//!   changed or removed), and says what happened (`kept`).
//!
//! This file holds the order of the steps and the one file that remembers the answer, behind a trait, so that a test proves the
//! order on any system. The steps themselves (the question, the admin prompt, the door) are in `os::tofull_win`.

use pulse_types::change::ImportLightResult;
use std::io;
use std::path::{Path, PathBuf};

/// The file in the light data folder that remembers the answer.
pub const OFFER_FILE: &str = "full-offer.txt";

/// What the light version knows about the offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    /// The person was not asked yet.
    NotAsked,
    /// The person said no (or did not give the admin rights): Pulse does not ask again by itself.
    Declined,
    /// The full version is on this PC but the move did not pass: the light version runs and keeps its data.
    Kept,
    /// The move passed: the light version never starts again.
    Moved,
}

impl Offer {
    fn word(self) -> &'static str {
        match self {
            Offer::NotAsked => "",
            Offer::Declined => "declined",
            Offer::Kept => "kept",
            Offer::Moved => "moved",
        }
    }
}

/// The answer that the folder remembers. A file that is there and that says something else counts as a no: a doubt never asks again.
pub fn read_offer(dir: &Path) -> io::Result<Offer> {
    match std::fs::read_to_string(dir.join(OFFER_FILE)) {
        Ok(t) => Ok(match t.trim() {
            "kept" => Offer::Kept,
            "moved" => Offer::Moved,
            _ => Offer::Declined,
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Offer::NotAsked),
        Err(e) => Err(e),
    }
}

pub fn write_offer(dir: &Path, offer: Offer) -> io::Result<()> {
    std::fs::write(dir.join(OFFER_FILE), format!("{}\n", offer.word()))
}

/// May a light service start although the full version answers on this PC? Only after a move that did not pass (`kept`): the light
/// version is then the one that counts. In every other case two services on one PC would count twice (`main.rs`).
pub fn light_may_run_beside_full(dir: &Path) -> bool {
    read_offer(dir).is_ok_and(|o| o == Offer::Kept)
}

/// Does the full version run on this PC and take the place of a light service of this person? A program that would start a light
/// service asks this first (`main.rs`, `pulse-app`). `lookup` gives an environment variable.
pub fn full_version_takes_over(lookup: &dyn Fn(&str) -> Option<String>) -> bool {
    pulse_door_client::system_door_answers() && !crate::config::data_dir_for_user(lookup).is_ok_and(|d| light_may_run_beside_full(&d))
}

/// May this build run the installer of the full version? Never in the Microsoft Store build (`--features store`): the Store forbids an app
/// to start the install of another executable (policy 10.2.9 and 10.2.10.1), so that build carries no installer and the page opens the
/// download page in the browser (`link_url("download")` in the shell).
pub const fn offer_runs_installer() -> bool {
    !cfg!(feature = "store")
}

/// What the person is told at the end, one sentence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// The move passed.
    Done,
    /// The full version was not installed (no admin rights were given, or the install did not finish).
    NotInstalled,
    /// The file of the full version is not the one that the package carried (its SHA-256 differs from the one built into this program).
    InstallerChanged,
    /// The full version is installed, a day total was not the same, nothing was moved.
    TotalsDiffer,
    /// The full version is installed, the data could not be moved, nothing was moved.
    MoveFailed,
}

/// The words of a notice, in a language.
pub fn notice_text(lang: &pulse_texts::Language, n: Notice) -> String {
    match n {
        Notice::Done => pulse_texts::get_in(lang, "Full_Done"),
        Notice::NotInstalled => pulse_texts::get_in(lang, "Full_Stay_NoInstall"),
        Notice::InstallerChanged => pulse_texts::get_in(lang, "Full_Stay_Changed"),
        Notice::TotalsDiffer => pulse_texts::get_in(lang, "Full_Stay_Totals"),
        Notice::MoveFailed => pulse_texts::get_in(lang, "Full_Stay_Failed"),
    }
}

/// The question, in a language: title and body.
pub fn offer_text(lang: &pulse_texts::Language) -> (String, String) {
    (pulse_texts::get_in(lang, "Full_Offer_Title"), pulse_texts::get_in(lang, "Full_Offer_Body"))
}

/// The stopgap check before the elevated run: the SHA-256 of the MSI against the one that the same build put into this program.
/// A program with no built-in hash never runs the file. (The real check is the Authenticode signature.)
pub fn installer_hash_ok(built_in: Option<&str>, actual: &str) -> bool {
    built_in.is_some_and(|h| h.len() == 64 && h.eq_ignore_ascii_case(actual))
}

/// Why the full install did not happen.
#[derive(Debug, PartialEq, Eq)]
pub enum InstallFault {
    /// The person did not give the admin rights (the prompt was closed or refused), or cancelled the installer.
    Declined,
    /// The installer ran and failed, or did not start.
    Failed(String),
}

/// The things that the order of the steps needs from the system.
pub trait Steps {
    /// The MSI of the full version that comes with this install. None: there is nothing to offer.
    fn full_installer(&self) -> Option<PathBuf>;
    /// Is the file the one that the package carried? Checked just before the elevated run (a stopgap until the signature check).
    fn installer_genuine(&mut self, msi: &Path) -> bool;
    /// The one question. True: yes.
    fn ask(&mut self) -> bool;
    /// Run the MSI elevated: one admin prompt. Returns when the installer ended.
    fn install_full(&mut self, msi: &Path) -> Result<(), InstallFault>;
    /// Wait until the service of the PC answers on its door.
    fn full_service_answers(&mut self) -> bool;
    /// End the light service of this person and wait until its file is closed.
    fn stop_light(&mut self);
    /// Ask the service of the PC to move the data (`import.light`). `Err` is a reason for the log.
    fn import_light(&mut self) -> Result<ImportLightResult, String>;
    /// Start the light service again (the move did not pass).
    fn start_light_again(&mut self);
    /// Wait until the service of the PC has removed itself after the failed move (its door is gone). False: it still answers.
    fn full_removed(&mut self) -> bool;
    /// Tell the person.
    fn tell(&mut self, notice: Notice);
    /// A line for the log of the light service.
    fn log(&mut self, line: &str);
}

/// What happened.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing was asked: the person was asked before, or there is nothing to offer.
    NotOffered,
    /// The person said no, or did not give the admin rights. Nothing changed.
    Declined,
    /// The data is in the full version and every day total is the same. The light version does not start again.
    Moved,
    /// The full version is installed but the move did not pass. The light version runs and keeps everything.
    StayedLight(Notice),
}

/// The whole offer, in order. `busy` is called with true when the person has said yes (from then on the light service is leaving, so
/// the program must wait for the end of this function) and with false when it ends.
pub fn run_offer(dir: &Path, steps: &mut dyn Steps, busy: &dyn Fn(bool)) -> Outcome {
    if !offer_runs_installer() {
        return Outcome::NotOffered;
    }
    match read_offer(dir) {
        Ok(Offer::NotAsked) => {}
        Ok(_) => return Outcome::NotOffered,
        Err(e) => {
            steps.log(&format!("the answer about the full version cannot be read ({e}); the person is not asked"));
            return Outcome::NotOffered;
        }
    }
    let Some(msi) = steps.full_installer() else {
        return Outcome::NotOffered;
    };
    if !steps.ask() {
        remember(dir, Offer::Declined, steps);
        return Outcome::Declined;
    }
    busy(true);
    let outcome = move_to_full(dir, &msi, steps);
    busy(false);
    outcome
}

fn remember(dir: &Path, offer: Offer, steps: &mut dyn Steps) {
    if let Err(e) = write_offer(dir, offer) {
        steps.log(&format!("the answer about the full version could not be written ({e})"));
    }
}

fn move_to_full(dir: &Path, msi: &Path, steps: &mut dyn Steps) -> Outcome {
    if !steps.installer_genuine(msi) {
        steps.log("the installer of the full version is not the file of the package (its hash differs); it was not run");
        remember(dir, Offer::Declined, steps);
        steps.tell(Notice::InstallerChanged);
        return Outcome::StayedLight(Notice::InstallerChanged);
    }
    match steps.install_full(msi) {
        Ok(()) => {}
        Err(InstallFault::Declined) => {
            steps.log("the admin prompt of the full install was not accepted; Pulse stays light");
            remember(dir, Offer::Declined, steps);
            return Outcome::Declined;
        }
        Err(InstallFault::Failed(why)) => {
            steps.log(&format!("the full install did not finish: {why}"));
            remember(dir, Offer::Declined, steps);
            steps.tell(Notice::NotInstalled);
            return Outcome::StayedLight(Notice::NotInstalled);
        }
    }
    // The installer is done. From here the full service may answer, so a light service that starts again must be allowed to run.
    remember(dir, Offer::Kept, steps);
    if !steps.full_service_answers() {
        steps.log("the full version is installed but its service does not answer; nothing was moved");
        steps.tell(Notice::MoveFailed);
        return Outcome::StayedLight(Notice::MoveFailed);
    }
    steps.stop_light();
    let notice = match steps.import_light() {
        Ok(r) if r.moved => {
            steps.log(&format!("the move passed: {} rows, {} days compared", r.rows, r.days_compared));
            // Only now: the compare has passed. The light version never starts again. Its folder stays where it is.
            remember(dir, Offer::Moved, steps);
            steps.tell(Notice::Done);
            return Outcome::Moved;
        }
        Ok(r) => {
            steps.log(&format!("the move did not pass ({}): {}", r.reason.as_deref().unwrap_or("no reason"), r.message));
            if r.reason.as_deref() == Some("totals_differ") { Notice::TotalsDiffer } else { Notice::MoveFailed }
        }
        Err(why) => {
            steps.log(&format!("the move could not be asked for: {why}"));
            Notice::MoveFailed
        }
    };
    // The file says `kept`, so the light version may run beside the full service: it is the one that counts until a move passes.
    steps.start_light_again();
    // The service of the PC removes its own install after a failed move (two counters would split the data). Once it is gone the
    // light version is alone again, so the exception `kept` is not needed any more and the person is not asked again by itself.
    if steps.full_removed() {
        remember(dir, Offer::Declined, steps);
    } else {
        steps.log("the full service still answers after the failed move; the light version runs beside it (kept)");
    }
    steps.tell(notice);
    Outcome::StayedLight(notice)
}

/// The Store build (`--features store`) never runs an installer, even when one is beside the program and the person would say yes.
#[cfg(all(test, feature = "store"))]
mod store_tests {
    use super::*;

    struct MustNotRun;
    impl Steps for MustNotRun {
        fn full_installer(&self) -> Option<PathBuf> {
            Some(PathBuf::from("Pulse-full.msi"))
        }
        fn installer_genuine(&mut self, _: &Path) -> bool {
            panic!("the installer was checked")
        }
        fn ask(&mut self) -> bool {
            panic!("the person was asked")
        }
        fn install_full(&mut self, _: &Path) -> Result<(), InstallFault> {
            panic!("the installer was run")
        }
        fn full_service_answers(&mut self) -> bool {
            panic!("service")
        }
        fn stop_light(&mut self) {
            panic!("stop")
        }
        fn import_light(&mut self) -> Result<ImportLightResult, String> {
            panic!("import")
        }
        fn start_light_again(&mut self) {
            panic!("start")
        }
        fn full_removed(&mut self) -> bool {
            panic!("removed")
        }
        fn tell(&mut self, _: Notice) {
            panic!("tell")
        }
        fn log(&mut self, _: &str) {}
    }

    #[test]
    fn the_store_build_does_not_run_the_installer_of_the_full_version() {
        assert!(!offer_runs_installer());
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tmp/tofull-tests").join(format!("store-{}", std::process::id()));
        std::fs::create_dir_all(&d).expect("a test folder");
        assert_eq!(run_offer(&d, &mut MustNotRun, &|_| panic!("busy")), Outcome::NotOffered);
        assert_eq!(read_offer(&d).unwrap(), Offer::NotAsked, "nothing was remembered");
    }
}

#[cfg(all(test, not(feature = "store")))]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn dir(name: &str) -> PathBuf {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tmp/tofull-tests").join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).expect("a test folder");
        p
    }

    struct Fake {
        answer: bool,
        installer: bool,
        install: Result<(), InstallFault>,
        service_answers: bool,
        import: Result<ImportLightResult, String>,
        log: RefCell<Vec<String>>,
        told: Vec<Notice>,
        folder: PathBuf,
        removed: bool,
        genuine: bool,
    }

    impl Fake {
        fn new(folder: &Path) -> Fake {
            Fake {
                answer: true,
                installer: true,
                install: Ok(()),
                service_answers: true,
                import: Ok(ImportLightResult { moved: true, rows: 10, days_compared: 3, reason: None, message: String::new() }),
                log: RefCell::new(Vec::new()),
                told: Vec::new(),
                folder: folder.to_path_buf(),
                removed: true,
                genuine: true,
            }
        }
        fn step(&self, name: &str) {
            // What the folder says at the moment of each step: the order of "moved" is the point of the test.
            let said = read_offer(&self.folder).unwrap();
            self.log.borrow_mut().push(format!("{name}[{}]", said.word()));
        }
    }

    impl Steps for Fake {
        fn full_installer(&self) -> Option<PathBuf> {
            self.installer.then(|| PathBuf::from("Pulse-full.msi"))
        }
        fn installer_genuine(&mut self, _msi: &Path) -> bool {
            self.step("genuine");
            self.genuine
        }
        fn ask(&mut self) -> bool {
            self.step("ask");
            self.answer
        }
        fn install_full(&mut self, _msi: &Path) -> Result<(), InstallFault> {
            self.step("install");
            std::mem::replace(&mut self.install, Ok(()))
        }
        fn full_service_answers(&mut self) -> bool {
            self.step("answers");
            self.service_answers
        }
        fn stop_light(&mut self) {
            self.step("stop_light");
        }
        fn import_light(&mut self) -> Result<ImportLightResult, String> {
            self.step("import");
            self.import.clone()
        }
        fn start_light_again(&mut self) {
            self.step("start_light_again");
        }
        fn full_removed(&mut self) -> bool {
            self.step("full_removed");
            self.removed
        }
        fn tell(&mut self, notice: Notice) {
            self.told.push(notice);
        }
        fn log(&mut self, _line: &str) {}
    }

    fn run(d: &Path, f: &mut Fake) -> (Outcome, Vec<String>) {
        let calls = RefCell::new(Vec::new());
        let busy = |on: bool| calls.borrow_mut().push(format!("busy({on})"));
        let out = run_offer(d, f, &busy);
        let mut all: Vec<String> = f.log.borrow().clone();
        all.extend(calls.into_inner());
        (out, all)
    }

    #[test]
    fn yes_installs_stops_light_moves_and_only_after_the_compare_marks_the_light_version_as_moved() {
        let d = dir("yes");
        let mut f = Fake::new(&d);
        let (out, log) = run(&d, &mut f);
        assert_eq!(out, Outcome::Moved);
        // The light version is told to stay away (`moved`) only after the import said that every day total is the same: while the
        // import runs the folder says `kept` (the full install is there, the move is not proven).
        assert_eq!(log[..6], ["ask[]", "genuine[]", "install[]", "answers[kept]", "stop_light[kept]", "import[kept]"]);
        assert_eq!(read_offer(&d).unwrap(), Offer::Moved);
        assert_eq!(f.told, [Notice::Done]);
        assert!(!light_may_run_beside_full(&d), "after a move the light version does not run beside the full one");
        assert_eq!(&log[6..], ["busy(true)", "busy(false)"], "busy brackets the work");
        assert!(!log.iter().any(|l| l.starts_with("start_light_again")), "the light version is not started again");
    }

    #[test]
    fn a_compare_that_fails_leaves_the_light_version_running_with_everything_and_says_so() {
        let d = dir("totals");
        let mut f = Fake::new(&d);
        f.import = Ok(ImportLightResult { moved: false, rows: 0, days_compared: 0, reason: Some("totals_differ".into()), message: "x".into() });
        let (out, log) = run(&d, &mut f);
        assert_eq!(out, Outcome::StayedLight(Notice::TotalsDiffer));
        assert_eq!(read_offer(&d).unwrap(), Offer::Declined, "never `moved`; the full install is gone, so no exception is kept");
        assert!(log.iter().any(|l| l.starts_with("start_light_again[kept]")), "the light version starts again after the file says kept: {log:?}");
        assert!(log.iter().any(|l| l.starts_with("full_removed[kept]")), "then the light side waits for the full service to go: {log:?}");
        // If the full service does not go, the exception stays so that the light version keeps counting.
        let d2 = dir("totals-stays");
        let mut f2 = Fake::new(&d2);
        f2.removed = false;
        f2.import = f.import.clone();
        run(&d2, &mut f2);
        assert_eq!(read_offer(&d2).unwrap(), Offer::Kept);
        assert!(light_may_run_beside_full(&d2));
        assert_eq!(f.told, [Notice::TotalsDiffer]);
    }

    #[test]
    fn a_move_that_fails_for_another_reason_says_so_and_stays_light() {
        for import in [
            Ok(ImportLightResult { moved: false, rows: 0, days_compared: 0, reason: Some("failed".into()), message: "x".into() }),
            Ok(ImportLightResult { moved: false, rows: 0, days_compared: 0, reason: Some("no_light_data".into()), message: "x".into() }),
            Err("the door did not answer".to_string()),
        ] {
            let d = dir("failed");
            let mut f = Fake::new(&d);
            f.import = import;
            let (out, _) = run(&d, &mut f);
            assert_eq!(out, Outcome::StayedLight(Notice::MoveFailed));
            assert_eq!(read_offer(&d).unwrap(), Offer::Declined);
        }
    }

    #[test]
    fn no_is_remembered_and_nothing_else_happens() {
        let d = dir("no");
        let mut f = Fake::new(&d);
        f.answer = false;
        let (out, log) = run(&d, &mut f);
        assert_eq!(out, Outcome::Declined);
        assert_eq!(log, ["ask[]"], "no install, no stop, no busy");
        assert_eq!(read_offer(&d).unwrap(), Offer::Declined);
        // Another start: the person is not asked again by itself.
        let mut again = Fake::new(&d);
        let (out, log) = run(&d, &mut again);
        assert_eq!(out, Outcome::NotOffered);
        assert!(log.is_empty());
    }

    #[test]
    fn a_refused_admin_prompt_is_a_no_and_a_failed_install_is_told() {
        let d = dir("uac");
        let mut f = Fake::new(&d);
        f.install = Err(InstallFault::Declined);
        let (out, log) = run(&d, &mut f);
        assert_eq!(out, Outcome::Declined);
        assert_eq!(read_offer(&d).unwrap(), Offer::Declined);
        assert!(!log.iter().any(|l| l.starts_with("stop_light")), "the light version was never stopped");
        assert!(f.told.is_empty());

        let d = dir("msi-failed");
        let mut f = Fake::new(&d);
        f.install = Err(InstallFault::Failed("1603".into()));
        let (out, log) = run(&d, &mut f);
        assert_eq!(out, Outcome::StayedLight(Notice::NotInstalled));
        assert_eq!(read_offer(&d).unwrap(), Offer::Declined);
        assert!(!log.iter().any(|l| l.starts_with("stop_light") || l.starts_with("import")));
        assert_eq!(f.told, [Notice::NotInstalled]);
    }

    #[test]
    fn an_installer_with_another_hash_is_not_run_and_the_person_is_told() {
        let d = dir("hash");
        let mut f = Fake::new(&d);
        f.genuine = false;
        let (out, log) = run(&d, &mut f);
        assert_eq!(out, Outcome::StayedLight(Notice::InstallerChanged));
        assert!(!log.iter().any(|l| l.starts_with("install") || l.starts_with("stop_light")), "{log:?}");
        assert_eq!(f.told, [Notice::InstallerChanged]);
        assert_eq!(read_offer(&d).unwrap(), Offer::Declined);
        let h = "a".repeat(64);
        assert!(installer_hash_ok(Some(&h), &h.to_uppercase()));
        assert!(!installer_hash_ok(Some(&h), &"b".repeat(64)));
        assert!(!installer_hash_ok(None, &h), "no built-in hash: never run");
        assert!(!installer_hash_ok(Some("abc"), "abc"), "a hash must be 64 digits");
    }

    #[test]
    fn no_installer_beside_the_program_means_no_question() {
        let d = dir("nomsi");
        let mut f = Fake::new(&d);
        f.installer = false;
        let (out, log) = run(&d, &mut f);
        assert_eq!(out, Outcome::NotOffered);
        assert!(log.is_empty());
        assert_eq!(read_offer(&d).unwrap(), Offer::NotAsked, "not marked: the file may come with a later update");
    }

    #[test]
    fn a_service_that_does_not_answer_after_the_install_moves_nothing() {
        let d = dir("silent");
        let mut f = Fake::new(&d);
        f.service_answers = false;
        let (out, log) = run(&d, &mut f);
        assert_eq!(out, Outcome::StayedLight(Notice::MoveFailed));
        assert!(!log.iter().any(|l| l.starts_with("stop_light") || l.starts_with("import")), "the light version keeps running");
        assert!(light_may_run_beside_full(&d));
    }

    #[test]
    fn every_notice_and_the_question_have_words_in_every_language() {
        for tag in ["en", "de", "hi", "ja", "zh-Hant"] {
            let lang = pulse_texts::resolve(tag);
            let (title, body) = offer_text(lang);
            assert!(!title.starts_with("Full_") && !body.starts_with("Full_"), "{tag}: the question has words");
            for n in [Notice::Done, Notice::NotInstalled, Notice::InstallerChanged, Notice::TotalsDiffer, Notice::MoveFailed] {
                assert!(!notice_text(lang, n).starts_with("Full_"), "{tag} {n:?}");
            }
        }
    }
}
