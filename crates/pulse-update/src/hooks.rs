//! The words that `Update.exe` sends to a program of the package (Velopack `--veloapp-*`).
//!
//! Update.exe starts the program with `--veloapp-install <version>`, `--veloapp-updated <version>`,
//! `--veloapp-obsolete <version>` or `--veloapp-uninstall <version>` and waits. It kills the program after 15 s, and for the
//! uninstall hook after 60 s (an earlier step, an earlier step try (e)). So every program of the package must answer such a word at once and exit
//! with 0, before it opens a window, a socket or the data file. Only the main program (`pulse-service`) does work in a hook;
//! the others call `exit_if_hook(None)` and end.

/// What Update.exe asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hook {
    /// The first install of this version.
    Install(String),
    /// This version was installed over an older one (it runs in the NEW program).
    Updated(String),
    /// This version is replaced by a newer one (it runs in the OLD program). Nothing to do.
    Obsolete(String),
    /// The person removes Pulse.
    Uninstall(String),
}

/// A hook in the arguments (without the name of the program). A word with no version is a hook too, so that a program never
/// starts normally by mistake: Velopack itself would ignore it, and the program would open its window in the middle of an update.
pub fn parse(args: &[String]) -> Option<Hook> {
    let first = args.first()?.to_ascii_lowercase();
    let v = args.get(1).cloned().unwrap_or_default();
    match first.as_str() {
        "--veloapp-install" => Some(Hook::Install(v)),
        "--veloapp-updated" => Some(Hook::Updated(v)),
        "--veloapp-obsolete" => Some(Hook::Obsolete(v)),
        "--veloapp-uninstall" => Some(Hook::Uninstall(v)),
        _ => None,
    }
}

/// The work of the main program in a hook. Each call must end in a few seconds.
pub trait Actions {
    /// After the first install: the PATH entry and the first-run marks are the business of other cards; nothing here yet.
    fn after_install(&mut self, version: &str);
    /// After an update: make the Run value `Pulse` of Pulse 2.x (or of an older 3.x) point to the new program, when it exists.
    fn after_update(&mut self, version: &str);
    /// Before the removal: ask the person (the three choices) and remove what Pulse put outside its folders.
    fn before_uninstall(&mut self, version: &str);
}

/// Run a hook. `Some(0)` when `args` is a hook (the caller ends its process with that code); `None` when it is not.
/// A program with no actions (`None`) only answers.
pub fn run(args: &[String], actions: Option<&mut dyn Actions>) -> Option<i32> {
    let hook = parse(args)?;
    if let Some(a) = actions {
        match &hook {
            Hook::Install(v) => a.after_install(v),
            Hook::Updated(v) => a.after_update(v),
            Hook::Uninstall(v) => a.before_uninstall(v),
            Hook::Obsolete(_) => {}
        }
    }
    Some(0)
}

/// Call this first in `main`. If the program was started by Update.exe for a hook, it does the hook and ends here with 0.
pub fn exit_if_hook(actions: Option<&mut dyn Actions>) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = run(&args, actions) {
        std::process::exit(code);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[derive(Default)]
    struct Rec(Vec<String>);
    impl Actions for Rec {
        fn after_install(&mut self, v: &str) {
            self.0.push(format!("install {v}"));
        }
        fn after_update(&mut self, v: &str) {
            self.0.push(format!("updated {v}"));
        }
        fn before_uninstall(&mut self, v: &str) {
            self.0.push(format!("uninstall {v}"));
        }
    }

    #[test]
    fn the_four_words_are_read_in_any_letter_case() {
        assert_eq!(parse(&args(&["--veloapp-install", "3.0.0"])), Some(Hook::Install("3.0.0".into())));
        assert_eq!(parse(&args(&["--VeloApp-Updated", "3.1.0"])), Some(Hook::Updated("3.1.0".into())));
        assert_eq!(parse(&args(&["--veloapp-obsolete", "3.0.0"])), Some(Hook::Obsolete("3.0.0".into())));
        assert_eq!(parse(&args(&["--veloapp-uninstall", "3.0.0"])), Some(Hook::Uninstall("3.0.0".into())));
        assert_eq!(parse(&args(&["--veloapp-updated"])), Some(Hook::Updated(String::new())), "a word with no version is still a hook");
    }

    #[test]
    fn a_normal_start_is_not_a_hook() {
        for a in [&[][..], &["--startup"], &["--open", "today"], &["--veloapp"], &["x", "--veloapp-install"]] {
            assert_eq!(parse(&args(a)), None, "{a:?}");
            assert_eq!(run(&args(a), None), None);
        }
    }

    /// The first an earlier step fact: every program answers a hook at once with exit code 0, also a program that does no work.
    #[test]
    fn every_hook_answers_with_zero_with_or_without_actions() {
        for w in ["--veloapp-install", "--veloapp-updated", "--veloapp-obsolete", "--veloapp-uninstall"] {
            assert_eq!(run(&args(&[w, "3.0.0"]), None), Some(0), "{w} without actions");
            let mut r = Rec::default();
            assert_eq!(run(&args(&[w, "3.0.0"]), Some(&mut r)), Some(0), "{w} with actions");
        }
    }

    #[test]
    fn the_main_program_does_the_work_of_each_hook_once_and_obsolete_does_none() {
        let mut r = Rec::default();
        run(&args(&["--veloapp-install", "3.0.0"]), Some(&mut r));
        run(&args(&["--veloapp-updated", "3.1.0"]), Some(&mut r));
        run(&args(&["--veloapp-obsolete", "3.0.0"]), Some(&mut r));
        run(&args(&["--veloapp-uninstall", "3.1.0"]), Some(&mut r));
        assert_eq!(r.0, ["install 3.0.0", "updated 3.1.0", "uninstall 3.1.0"]);
    }
}
