//! The feed: the file `releases.<channel>.json` that `vpk pack` writes next to the packages, and the choice of the newest
//! package in it. This file reads a folder (a development build's test feed); the release feed is read over HTTPS by
//! `pulse-service/src/updater_feed.rs`, which uses `parse_feed` and `newest_full` from here.

use crate::version::Version;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The kind of a package in the feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Full,
    Delta,
}

/// One package of the feed.
#[derive(Debug, Clone)]
pub struct Asset {
    pub package_id: String,
    pub version: Version,
    pub kind: Kind,
    pub file_name: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug)]
pub enum FeedError {
    /// The feed file could not be read.
    Read(PathBuf, std::io::Error),
    /// The feed file is not the JSON that Velopack writes.
    Format(String),
}

impl std::fmt::Display for FeedError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FeedError::Read(p, e) => write!(f, "the feed file {} cannot be read: {e}", p.display()),
            FeedError::Format(why) => write!(f, "the feed is not valid: {why}"),
        }
    }
}

impl std::error::Error for FeedError {}

/// The name of the feed file of a channel.
pub fn feed_file_name(channel: &str) -> String {
    format!("releases.{channel}.json")
}

/// A field of a JSON object by name, ignoring the case of the letters (Velopack reads the feed that way too).
fn field<'a>(o: &'a serde_json::Map<String, Value>, name: &str) -> Option<&'a Value> {
    o.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v)
}

fn text(o: &serde_json::Map<String, Value>, name: &str) -> String {
    field(o, name).and_then(Value::as_str).unwrap_or("").to_string()
}

/// Read the packages of a feed text. A package that has no good version or no file name is an error of the feed.
pub fn parse_feed(json: &str) -> Result<Vec<Asset>, FeedError> {
    let v: Value = serde_json::from_str(json).map_err(|e| FeedError::Format(e.to_string()))?;
    let root = v.as_object().ok_or_else(|| FeedError::Format("the feed is not an object".into()))?;
    let assets = field(root, "Assets").and_then(Value::as_array).ok_or_else(|| FeedError::Format("there is no `Assets` list".into()))?;
    let mut out = Vec::new();
    for a in assets {
        let o = a.as_object().ok_or_else(|| FeedError::Format("an asset is not an object".into()))?;
        let version_text = text(o, "Version");
        let version = Version::parse(&version_text).ok_or_else(|| FeedError::Format(format!("the version {version_text:?} is not good")))?;
        let file_name = text(o, "FileName");
        if file_name.is_empty() || file_name.contains(['/', '\\']) || file_name == "." || file_name == ".." {
            return Err(FeedError::Format(format!("the file name {file_name:?} is not a plain file name")));
        }
        let kind = match text(o, "Type").to_ascii_lowercase().as_str() {
            "full" => Kind::Full,
            "delta" => Kind::Delta,
            other => return Err(FeedError::Format(format!("the package type {other:?} is not known"))),
        };
        out.push(Asset {
            package_id: text(o, "PackageId"),
            version,
            kind,
            file_name,
            sha256: text(o, "SHA256").to_ascii_lowercase(),
            size: field(o, "Size").and_then(Value::as_u64).unwrap_or(0),
        });
    }
    Ok(out)
}

/// Read the feed of a folder.
pub fn read_feed(dir: &Path, channel: &str) -> Result<Vec<Asset>, FeedError> {
    let path = dir.join(feed_file_name(channel));
    let json = std::fs::read_to_string(&path).map_err(|e| FeedError::Read(path.clone(), e))?;
    parse_feed(&json)
}

/// The newest full package of `package_id` that is newer than `current`. A package of another id is never offered.
pub fn newest_full<'a>(assets: &'a [Asset], package_id: &str, current: &Version) -> Option<&'a Asset> {
    assets
        .iter()
        .filter(|a| a.kind == Kind::Full && a.package_id.eq_ignore_ascii_case(package_id) && a.version > *current)
        .max_by(|a, b| a.version.cmp(&b.version))
}

/// The test feed (2.x `UpdateService`, rows 232 and 233): the folder of `PULSE_TEST_UPDATE_FEED` counts only when
/// `PULSE_TEST_MODE` is `1` and the feed is not empty. Only a build with the feature `dev-feed` calls it; a release build
/// has no way to use a test feed.
pub fn test_feed(test_mode: Option<&str>, feed: Option<&str>) -> Option<PathBuf> {
    let on = test_mode.map(str::trim) == Some("1");
    let feed = feed.map(str::trim).filter(|f| !f.is_empty())?;
    on.then(|| PathBuf::from(feed))
}

/// The test address of the release feed (`PULSE_TEST_UPDATE_URL`, an `http://` or `https://` address of a test server): counts only when
/// `PULSE_TEST_MODE` is `1`. Only a build with the feature `dev-feed` calls it, and `pulse-http` speaks plain HTTP only in a development build.
pub fn test_url(test_mode: Option<&str>, url: Option<&str>) -> Option<String> {
    let url = url.map(str::trim).filter(|u| !u.is_empty())?;
    (test_mode.map(str::trim) == Some("1")).then(|| url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEED: &str = r#"{"Assets":[
        {"PackageId":"DigitalWellbeingPC","Version":"3.0.0","Type":"Full","FileName":"DigitalWellbeingPC-3.0.0-win-full.nupkg","SHA1":"aa","SHA256":"ABCD","Size":10,"NotesMarkdown":"","NotesHtml":""},
        {"PackageId":"DigitalWellbeingPC","Version":"3.1.0","Type":"Full","FileName":"DigitalWellbeingPC-3.1.0-win-full.nupkg","SHA1":"bb","SHA256":"1234","Size":20,"NotesMarkdown":"","NotesHtml":""},
        {"PackageId":"DigitalWellbeingPC","Version":"3.1.0","Type":"Delta","FileName":"DigitalWellbeingPC-3.1.0-win-delta.nupkg","SHA1":"cc","SHA256":"ef","Size":2,"NotesMarkdown":"","NotesHtml":""},
        {"PackageId":"Other","Version":"9.0.0","Type":"Full","FileName":"Other-9.0.0-win-full.nupkg","SHA1":"dd","SHA256":"ff","Size":2,"NotesMarkdown":"","NotesHtml":""}
    ]}"#;

    fn v(t: &str) -> Version {
        Version::parse(t).unwrap()
    }

    #[test]
    fn the_feed_of_vpk_is_read() {
        let a = parse_feed(FEED).unwrap();
        assert_eq!(a.len(), 4);
        assert_eq!(a[0].sha256, "abcd", "the hash is read in lower case");
        assert_eq!(a[1].size, 20);
        assert_eq!(a[2].kind, Kind::Delta);
    }

    #[test]
    fn the_letters_of_the_field_names_do_not_matter() {
        let a = parse_feed(r#"{"assets":[{"packageid":"X","VERSION":"1.0.0","type":"full","filename":"X-1.0.0-win-full.nupkg","sha256":"00","size":1}]}"#).unwrap();
        assert_eq!(a[0].file_name, "X-1.0.0-win-full.nupkg");
    }

    #[test]
    fn the_newest_full_package_of_our_id_wins() {
        let a = parse_feed(FEED).unwrap();
        assert_eq!(newest_full(&a, "DigitalWellbeingPC", &v("2.6.0")).unwrap().version, v("3.1.0"));
        assert_eq!(newest_full(&a, "DigitalWellbeingPC", &v("3.0.0")).unwrap().version, v("3.1.0"));
        assert!(newest_full(&a, "DigitalWellbeingPC", &v("3.1.0")).is_none(), "the same version is not an update");
        assert!(newest_full(&a, "DigitalWellbeingPC", &v("4.0.0")).is_none(), "an older feed is never a downgrade");
        assert!(newest_full(&a, "Nothing", &v("1.0.0")).is_none());
    }

    #[test]
    fn a_bad_feed_is_an_error_with_a_reason() {
        for bad in ["", "[]", "{}", r#"{"Assets":[{"Version":"x","Type":"Full","FileName":"a"}]}"#, r#"{"Assets":[{"Version":"1.0.0","Type":"Full","FileName":"..\\a"}]}"#, r#"{"Assets":[{"Version":"1.0.0","Type":"Odd","FileName":"a"}]}"#] {
            assert!(parse_feed(bad).is_err(), "{bad:?}");
        }
    }

    /// Row 232: `TestFeed_IsIgnoredUnlessTestModeAndFeedAreBothSet` (5 rows).
    #[test]
    fn test_feed_is_ignored_unless_test_mode_and_feed_are_both_set() {
        assert_eq!(test_feed(None, None), None);
        assert_eq!(test_feed(Some("1"), None), None);
        assert_eq!(test_feed(Some("1"), Some("")), None);
        assert_eq!(test_feed(None, Some("C:\\feed")), None);
        assert_eq!(test_feed(Some("0"), Some("C:\\feed")), None);
    }

    #[test]
    fn the_test_address_counts_only_in_test_mode() {
        assert_eq!(test_url(None, Some("http://127.0.0.1:1")), None);
        assert_eq!(test_url(Some("0"), Some("http://127.0.0.1:1")), None);
        assert_eq!(test_url(Some("1"), Some(" ")), None);
        assert_eq!(test_url(Some("1"), Some("http://127.0.0.1:1")).as_deref(), Some("http://127.0.0.1:1"));
    }

    /// Row 233: `TestFeed_IsUsedInTestMode`.
    #[test]
    fn test_feed_is_used_in_test_mode() {
        assert_eq!(test_feed(Some("1"), Some("C:\\feed")), Some(PathBuf::from("C:\\feed")));
    }
}
