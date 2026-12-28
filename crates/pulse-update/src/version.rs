//! Version texts. Velopack writes versions as SemVer 2 (`3.0.0`, `3.0.0-beta.2`). This is the part of SemVer that Pulse
//! needs: the numbers, the pre-release words, and the order of two versions. Build metadata (`+abc`) is dropped.

use std::cmp::Ordering;
use std::fmt;
use std::path::Path;

/// The version that a program reports when it is not inside an installed package (a development build, a test).
pub const FALLBACK_VERSION: &str = "3.0.0";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Ident {
    Number(u64),
    Word(String),
}

impl Ord for Ident {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Ident::Number(a), Ident::Number(b)) => a.cmp(b),
            (Ident::Number(_), Ident::Word(_)) => Ordering::Less,
            (Ident::Word(_), Ident::Number(_)) => Ordering::Greater,
            (Ident::Word(a), Ident::Word(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for Ident {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// A parsed version. The text is kept, so that a version prints as it was written.
#[derive(Debug, Clone)]
pub struct Version {
    text: String,
    numbers: Vec<u64>,
    pre: Vec<Ident>,
}

impl Version {
    /// `1.2.3`, `1.2.3.4`, `1.2.3-beta.2`, `1.2.3+build`. At least one number. `None` for anything else.
    pub fn parse(text: &str) -> Option<Version> {
        let text = text.trim();
        let without_build = text.split('+').next().unwrap_or("");
        let (core, pre) = match without_build.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (without_build, None),
        };
        let numbers: Option<Vec<u64>> = core.split('.').map(|p| if p.is_empty() { None } else { p.parse::<u64>().ok() }).collect();
        let numbers = numbers?;
        if numbers.is_empty() || numbers.len() > 4 {
            return None;
        }
        let mut idents = Vec::new();
        if let Some(pre) = pre {
            for p in pre.split('.') {
                if p.is_empty() || !p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                    return None;
                }
                idents.push(match p.parse::<u64>() {
                    Ok(n) if p.chars().all(|c| c.is_ascii_digit()) => Ident::Number(n),
                    _ => Ident::Word(p.to_string()),
                });
            }
        }
        Some(Version { text: text.to_string(), numbers, pre: idents })
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let n = self.numbers.len().max(other.numbers.len());
        for i in 0..n {
            let a = self.numbers.get(i).copied().unwrap_or(0);
            let b = other.numbers.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                Ordering::Equal => {}
                o => return o,
            }
        }
        // A version with no pre-release word is newer than the same numbers with one.
        match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => self.pre.cmp(&other.pre),
        }
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The version in the text of a Velopack manifest (`sq.version`, a NuGet `.nuspec`): the text of the first `<version>` tag.
pub fn version_from_manifest(xml: &str) -> Option<String> {
    let start = xml.find("<version>")? + "<version>".len();
    let end = xml[start..].find("</version>")? + start;
    let text = xml[start..end].trim();
    Version::parse(text).map(|_| text.to_string())
}

/// The version of the package that holds the program in `exe_dir`. Velopack puts the manifest `sq.version` in `current\`
/// beside the programs. `None` when the file is not there (not an installed package) or holds no good version.
pub fn installed_version(exe_dir: &Path) -> Option<String> {
    // A Mac bundle may keep the manifest in `Contents/Resources` (the reader of Velopack looks in both places).
    let manifest = std::fs::read_to_string(exe_dir.join("sq.version"))
        .or_else(|_| std::fs::read_to_string(exe_dir.join("..").join("Resources").join("sq.version")))
        .ok()
        .and_then(|xml| version_from_manifest(&xml));
    #[cfg(target_os = "linux")]
    if manifest.is_none() {
        return version_from_file(exe_dir);
    }
    manifest
}

/// Linux: the deb and the rpm write the package version as one line in the file `version` beside the programs
/// (`/opt/pulse/version`, `installer/linux/stage.sh`). `None` when the file is not there or holds no good version.
#[cfg(target_os = "linux")]
fn version_from_file(exe_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(exe_dir.join("version")).ok()?;
    let text = text.trim();
    Version::parse(text).map(|_| text.to_string())
}

/// The version of Pulse that the running program belongs to: the installed package's version, else `FALLBACK_VERSION`.
/// The service, the `pulse` command and the helper all use it, so that after an update `pulse version --json` shows
/// the new number for the program and for the service ("wrong way").
pub fn app_version() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().and_then(installed_version))
        .unwrap_or_else(|| FALLBACK_VERSION.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(t: &str) -> Version {
        Version::parse(t).unwrap_or_else(|| panic!("{t} must parse"))
    }

    #[test]
    fn versions_are_ordered_by_number_not_by_text() {
        assert!(v("3.0.10") > v("3.0.9"));
        assert!(v("3.1.0") > v("3.0.99"));
        assert!(v("4.0.0") > v("3.99.99"));
        assert_eq!(v("3.0"), v("3.0.0"));
        assert_eq!(v("3.0.0.0"), v("3.0.0"));
    }

    #[test]
    fn a_pre_release_is_older_than_its_release() {
        assert!(v("3.0.0") > v("3.0.0-beta.2"));
        assert!(v("3.0.0-beta.2") > v("3.0.0-beta.1"));
        assert!(v("3.0.0-beta.10") > v("3.0.0-beta.9"));
        assert!(v("3.0.0-rc.1") > v("3.0.0-beta.5"));
        assert!(v("3.0.0-beta.1") > v("3.0.0-beta"), "more words are newer");
        assert!(v("3.0.1-test.1") > v("3.0.0"), "a pre-release of a higher number is newer");
    }

    #[test]
    fn build_text_is_ignored_and_bad_text_is_refused() {
        assert_eq!(v("3.0.0+abc"), v("3.0.0"));
        for bad in ["", "x", "3..0", "3.0.0-", "1.2.3.4.5", "3.a.0", "3.0.0-be ta"] {
            assert!(Version::parse(bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn a_version_prints_as_it_was_written() {
        assert_eq!(v("3.0.0-beta.2").to_string(), "3.0.0-beta.2");
        assert!(v("3.0.0-beta.2").is_prerelease() && !v("3.0.0").is_prerelease());
    }

    #[test]
    fn the_version_comes_from_the_manifest() {
        let xml = "<?xml version=\"1.0\"?>\n<package><metadata><id>DigitalWellbeingPC</id><version>3.1.4-test.2</version></metadata></package>";
        assert_eq!(version_from_manifest(xml).as_deref(), Some("3.1.4-test.2"));
        assert_eq!(version_from_manifest("<version>nope</version>"), None);
        assert_eq!(version_from_manifest("<package/>"), None);
    }

    #[test]
    fn the_installed_version_is_read_from_the_folder_of_the_program() {
        let dir = std::env::temp_dir().join(format!("pulse-update-version-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(installed_version(&dir), None);
        std::fs::write(dir.join("sq.version"), "<package><metadata><version>3.0.7</version></metadata></package>").unwrap();
        assert_eq!(installed_version(&dir).as_deref(), Some("3.0.7"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn on_linux_the_installed_version_is_read_from_the_version_file() {
        let dir = std::env::temp_dir().join(format!("pulse-update-version-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("version"), "not a version\n").unwrap();
        assert_eq!(installed_version(&dir), None);
        std::fs::write(dir.join("version"), "3.0.4-beta.1\n").unwrap();
        assert_eq!(installed_version(&dir).as_deref(), Some("3.0.4-beta.1"));
        std::fs::remove_dir_all(&dir).ok();
    }
}
