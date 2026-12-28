//! The words of the `pulse` command. They come from `texts/` through the `pulse-texts` crate: the keys are the
//! 2.x keys of `Strings.resx` plus the new keys of Pulse 3, in English and in the 13 languages of 2.x. The language is
//! the one of this thread: `CliApp::run` sets it from the language setting of the service, or from the system.

pub use pulse_texts::{current, format, get, set_current};
