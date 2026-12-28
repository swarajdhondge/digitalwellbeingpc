//! Sound on macOS (`spec/system-part.md` 2.7), the part with no system call: from the facts that CoreAudio gave
//! to one [`SoundSample`]. `mac/audio.rs` reads the facts; a macOS test machine tests this file everywhere.
//!
//! What macOS gives: the output level (volume), the device name and kind, and "the output device is running" (some app has
//! it open). It gives no peak meter and no list of the apps that play, so `playing` is the running flag (rougher than
//! the peak of Windows) and `playing_apps` is always empty. The capability list says so (`caps.rs`).

use pulse_core::rules::sound::guess_device_kind;
use pulse_sys::SoundSample;
use pulse_types::model::{DeviceKind, DeviceKindOverride};

/// A four character code of CoreAudio as a number.
pub const fn fcc(code: &[u8; 4]) -> u32 {
    ((code[0] as u32) << 24) | ((code[1] as u32) << 16) | ((code[2] as u32) << 8) | (code[3] as u32)
}

/// `kIOAudioOutputPortSubTypeHeadphones`: the output data source of the headphone jack.
pub const DATA_SOURCE_HEADPHONES: u32 = fcc(b"hdpn");

/// What CoreAudio said about the default output device.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceFacts {
    pub name: String,
    /// The output data source code, when the device has one (the built-in jack and speakers).
    pub data_source: Option<u32>,
    /// The volume 0 to 1, when the device has a volume control (an HDMI display has none).
    pub volume: Option<f32>,
    /// `kAudioDevicePropertyDeviceIsRunningSomewhere`
    pub running: bool,
}

/// The kind of the device: the jack says headphones for certain, else the name decides as on Windows.
pub fn device_kind(name: &str, data_source: Option<u32>) -> DeviceKind {
    if data_source == Some(DATA_SOURCE_HEADPHONES) {
        return DeviceKind::Headphones;
    }
    guess_device_kind(name, DeviceKindOverride::Auto)
}

/// One reading from the facts. `None`: the Mac has no output device now; the sample then has an empty name, so the core ends
/// a session of the old device (as the Windows code does). A device whose volume cannot be read is an error, never a level
/// of 0 ("quiet" would be a wrong claim).
pub fn sample_from_facts(facts: Option<DeviceFacts>) -> Result<SoundSample, String> {
    let Some(f) = facts else {
        return Ok(SoundSample { level: 0.0, playing: false, device_name: String::new(), device_kind: DeviceKind::Other, playing_apps: Vec::new() });
    };
    let volume = f.volume.ok_or_else(|| format!("the output device \"{}\" has no volume that macOS lets Pulse read", f.name))?;
    Ok(SoundSample {
        level: f64::from(volume.clamp(0.0, 1.0)),
        playing: f.running,
        device_kind: device_kind(&f.name, f.data_source),
        device_name: f.name,
        playing_apps: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(volume: Option<f32>) -> DeviceFacts {
        DeviceFacts { name: "MacBook Pro Speakers".to_string(), data_source: Some(fcc(b"ispk")), volume, running: true }
    }

    #[test]
    fn codes_are_big_endian_text() {
        assert_eq!(fcc(b"hdpn"), 0x6864_706E);
    }

    #[test]
    fn a_device_gives_level_kind_and_no_apps() {
        let s = sample_from_facts(Some(facts(Some(0.5)))).unwrap();
        assert_eq!(s.level, 0.5);
        assert!(s.playing);
        assert_eq!(s.device_kind, DeviceKind::Speakers);
        assert_eq!(s.device_name, "MacBook Pro Speakers");
        assert!(s.playing_apps.is_empty());
    }

    #[test]
    fn the_jack_makes_headphones_whatever_the_name() {
        let mut f = facts(Some(1.7));
        f.data_source = Some(DATA_SOURCE_HEADPHONES);
        f.name = "External".to_string();
        let s = sample_from_facts(Some(f)).unwrap();
        assert_eq!(s.device_kind, DeviceKind::Headphones);
        assert_eq!(s.level, 1.0);
        assert_eq!(device_kind("AirPods Pro", None), DeviceKind::Earphones);
    }

    #[test]
    fn no_device_gives_an_empty_name_and_no_sound() {
        let s = sample_from_facts(None).unwrap();
        assert!(s.device_name.is_empty() && !s.playing && s.level == 0.0);
    }

    #[test]
    fn an_unreadable_volume_is_an_error_not_quiet() {
        assert!(sample_from_facts(Some(facts(None))).is_err());
    }
}
