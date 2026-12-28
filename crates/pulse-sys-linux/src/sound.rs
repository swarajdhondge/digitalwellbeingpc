//! Sound on Linux (`spec/system-part.md` 2.7), the part with no system call: from the facts that the sound server gave to one
//! [`SoundSample`]. `linux/audio.rs` reads the facts through the PulseAudio protocol (PipeWire answers it too, with
//! `pipewire-pulse`); a macOS test machine and a Linux test machine test this file.
//!
//! What the server gives: the volume and the name of the default output, the kind of the active port, and the list of the
//! playing streams with the app that owns each. It gives no peak meter (that needs a monitor stream), so `playing` is "some
//! stream plays and is not muted" (rougher than the peak of Windows); the capability list says so (`caps.rs`).

use crate::names::app_key;
use pulse_core::rules::sound::guess_device_kind;
use pulse_sys::SoundSample;
use pulse_types::model::{AppKey, DeviceKind, DeviceKindOverride};

/// The kind of the active port of the output, as the sound server names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortKind {
    Speaker,
    Headphones,
    Headset,
    /// Any other port type, or a sink with no port: the name decides.
    Other,
}

/// What the sound server said about the default output.
#[derive(Debug, Clone, PartialEq)]
pub struct SinkFacts {
    pub description: String,
    pub port: PortKind,
    /// The volume 0 to 1 (more than 1 when boosted), when the sink has one.
    pub volume: Option<f32>,
    pub muted: bool,
}

/// One playback stream.
#[derive(Debug, Clone, PartialEq)]
pub struct InputFacts {
    /// The app that owns it, when the stream says which.
    pub app: Option<AppKey>,
    /// The stream's own name (for the probe; never a window title).
    pub name: String,
    /// It plays on the default output.
    pub on_default_sink: bool,
    pub corked: bool,
    pub muted: bool,
    pub volume: f32,
}

impl InputFacts {
    /// A stream that makes sound on the default output now.
    pub fn is_audible(&self) -> bool {
        self.on_default_sink && !self.corked && !self.muted
    }
}

/// The app key of a stream from its properties: the desktop file id (`application.id`), else the program name
/// (`application.process.binary`), else the application name with its spaces made to dashes. The same keys as the front app
/// (`names::app_key`): lower case, no `.desktop`.
pub fn app_from_props(id: Option<&str>, binary: Option<&str>, name: Option<&str>) -> Option<AppKey> {
    if let Some(key) = [id, binary].into_iter().flatten().find_map(app_key) {
        return Some(key);
    }
    let dashed = name?.split_whitespace().collect::<Vec<_>>().join("-");
    app_key(&dashed)
}

/// The kind of the device: the port says headphones, headset or speakers for certain, else the name decides as on Windows.
pub fn device_kind(description: &str, port: PortKind) -> DeviceKind {
    match port {
        PortKind::Headphones => DeviceKind::Headphones,
        PortKind::Headset => DeviceKind::Headsets,
        PortKind::Speaker => DeviceKind::Speakers,
        PortKind::Other => guess_device_kind(description, DeviceKindOverride::Auto),
    }
}

/// The apps that play now, each once, in the order of the streams.
pub fn playing_apps(inputs: &[InputFacts]) -> Vec<AppKey> {
    let mut out: Vec<AppKey> = Vec::new();
    for input in inputs.iter().filter(|i| i.is_audible()) {
        if let Some(app) = &input.app {
            if !out.contains(app) {
                out.push(app.clone());
            }
        }
    }
    out
}

/// One reading from the facts. `None`: the system has no output now; the sample then has an empty name, so the core ends a
/// session of the old device (as the Windows code does). A sink whose volume cannot be read is an error, never a level of 0
/// ("quiet" would be a wrong claim). A muted output has level 0 and does not play.
pub fn sample_from_facts(sink: Option<SinkFacts>, inputs: &[InputFacts]) -> Result<SoundSample, String> {
    let Some(s) = sink else {
        return Ok(SoundSample { level: 0.0, playing: false, device_name: String::new(), device_kind: DeviceKind::Other, playing_apps: Vec::new() });
    };
    let volume = s.volume.ok_or_else(|| format!("the output \"{}\" has no volume that the sound server lets Pulse read", s.description))?;
    let audible = !s.muted && inputs.iter().any(InputFacts::is_audible);
    Ok(SoundSample {
        level: if s.muted { 0.0 } else { f64::from(volume.clamp(0.0, 1.0)) },
        playing: audible,
        device_kind: device_kind(&s.description, s.port),
        device_name: s.description,
        playing_apps: if s.muted { Vec::new() } else { playing_apps(inputs) },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sink(volume: Option<f32>, muted: bool) -> SinkFacts {
        SinkFacts { description: "Built-in Audio Analog Stereo".to_string(), port: PortKind::Speaker, volume, muted }
    }

    fn input(app: &str, corked: bool, muted: bool, on_default_sink: bool) -> InputFacts {
        InputFacts { app: AppKey::new(app).ok(), name: "Playback".to_string(), on_default_sink, corked, muted, volume: 1.0 }
    }

    #[test]
    fn app_key_prefers_the_desktop_id_then_the_program_then_the_name() {
        assert_eq!(app_from_props(Some("org.gnome.Rhythmbox3"), Some("rhythmbox"), Some("Rhythmbox")).unwrap().as_str(), "org.gnome.rhythmbox3");
        assert_eq!(app_from_props(None, Some("firefox"), Some("Firefox")).unwrap().as_str(), "firefox");
        assert_eq!(app_from_props(Some(" "), None, Some("Video  Player")).unwrap().as_str(), "video-player");
        assert!(app_from_props(None, None, None).is_none());
        assert!(app_from_props(Some(""), Some("none"), Some("  ")).is_none());
    }

    #[test]
    fn kind_from_the_port_else_the_name() {
        assert_eq!(device_kind("Anything", PortKind::Headphones), DeviceKind::Headphones);
        assert_eq!(device_kind("Anything", PortKind::Headset), DeviceKind::Headsets);
        assert_eq!(device_kind("Anything", PortKind::Speaker), DeviceKind::Speakers);
        assert_eq!(device_kind("Galaxy Buds2", PortKind::Other), DeviceKind::Earphones);
        assert_eq!(device_kind("HDMI / DisplayPort", PortKind::Other), DeviceKind::Other);
    }

    #[test]
    fn a_playing_stream_gives_level_kind_and_the_app_once() {
        let inputs = [input("firefox", false, false, true), input("firefox", false, false, true), input("mpv", false, false, true)];
        let s = sample_from_facts(Some(sink(Some(0.4), false)), &inputs).unwrap();
        assert_eq!(s.level, f64::from(0.4_f32));
        assert!(s.playing);
        assert_eq!(s.device_kind, DeviceKind::Speakers);
        assert_eq!(s.device_name, "Built-in Audio Analog Stereo");
        let apps: Vec<&str> = s.playing_apps.iter().map(AppKey::as_str).collect();
        assert_eq!(apps, ["firefox", "mpv"]);
    }

    #[test]
    fn paused_muted_and_other_output_streams_are_not_playing() {
        let inputs = [input("a", true, false, true), input("b", false, true, true), input("c", false, false, false)];
        let s = sample_from_facts(Some(sink(Some(0.5), false)), &inputs).unwrap();
        assert!(!s.playing && s.playing_apps.is_empty());
        assert_eq!(s.level, 0.5);
    }

    #[test]
    fn a_muted_output_is_silent() {
        let s = sample_from_facts(Some(sink(Some(0.9), true)), &[input("a", false, false, true)]).unwrap();
        assert!(!s.playing && s.level == 0.0 && s.playing_apps.is_empty());
    }

    #[test]
    fn a_stream_with_no_app_still_means_playing() {
        let mut i = input("x", false, false, true);
        i.app = None;
        let s = sample_from_facts(Some(sink(Some(1.0), false)), &[i]).unwrap();
        assert!(s.playing && s.playing_apps.is_empty());
    }

    #[test]
    fn a_boosted_volume_is_cut_to_one() {
        assert_eq!(sample_from_facts(Some(sink(Some(1.5), false)), &[]).unwrap().level, 1.0);
    }

    #[test]
    fn no_output_gives_an_empty_name_and_no_sound() {
        let s = sample_from_facts(None, &[]).unwrap();
        assert!(s.device_name.is_empty() && !s.playing && s.level == 0.0);
    }

    #[test]
    fn an_unreadable_volume_is_an_error_not_quiet() {
        assert!(sample_from_facts(Some(sink(None, false)), &[]).is_err());
    }
}
