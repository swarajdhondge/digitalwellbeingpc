//! The icon of an app (door `apps.icon`): the `Icon=` of the app's desktop file, found in the icon theme folders. The file
//! bytes are returned as they are (a PNG, or an SVG with its type). The app key is the lower case desktop file id (`names.rs`),
//! so the desktop file is found by that name, then by the same name with any case.
//!
//! Search order for an icon name: the folders `<size>/apps` of the theme `hicolor` (48 pixels first, then larger, then the
//! scalable SVG, then smaller), the same for `Adwaita` and `breeze` (`apps/<size>`), then `pixmaps` and the root of each
//! icon folder. The folders are the `icons` and `pixmaps` of every data folder, `~/.icons`, and the flatpak exports.

use crate::names::{candidate_files, data_dirs};
use pulse_sys::AppIcon;
use pulse_types::icon::{is_image, ICON_MAX_BYTES, MIME_PNG, MIME_SVG};
use std::path::{Path, PathBuf};

/// The sizes in the order they are tried: the one that the screen draws, then larger (the face scales down), the vector, then smaller.
const SIZES: &[&str] = &["48x48", "64x64", "128x128", "256x256", "scalable", "96x96", "72x72", "32x32", "512x512", "24x24", "22x22", "16x16"];
/// The themes that are tried after `hicolor`.
const THEMES: &[&str] = &["hicolor", "Adwaita", "breeze"];
/// The icon folders of a theme, tried in this order. KDE keeps the icon of some of its own programs (`plasmashell`, the Plasma desktop
/// itself) in `preferences`, not in `apps` (found on a real Plasma desktop 2026-12-27: the app list showed a letter for it).
const CONTEXTS: &[&str] = &["apps", "preferences"];

/// The `Icon=` of the `[Desktop Entry]` group of a desktop file.
pub fn icon_from_desktop_file(text: &str) -> Option<String> {
    let mut in_entry = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if k.trim() == "Icon" && !v.trim().is_empty() {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// Looks up the icon of a desktop file id.
pub struct IconFinder {
    /// The data folders (`/usr/share`, `~/.local/share`, the flatpak exports): each holds `applications` and `icons`.
    bases: Vec<PathBuf>,
    /// Folders that hold icon files by name directly (`pixmaps`, `~/.icons`).
    flat: Vec<PathBuf>,
}

impl IconFinder {
    pub fn new(bases: Vec<PathBuf>, flat: Vec<PathBuf>) -> Self {
        IconFinder { bases, flat }
    }

    /// From the environment of this process, with the flatpak export folders added.
    pub fn from_env() -> Self {
        let var = |n: &str| std::env::var(n).ok();
        let home = var("HOME").filter(|h| !h.is_empty());
        let mut bases: Vec<PathBuf> =
            data_dirs(var("XDG_DATA_HOME").as_deref(), var("XDG_DATA_DIRS").as_deref(), home.as_deref()).into_iter().filter_map(|d| d.parent().map(Path::to_path_buf)).collect();
        if let Some(h) = &home {
            bases.push(PathBuf::from(h).join(".local/share/flatpak/exports/share"));
        }
        bases.push(PathBuf::from("/var/lib/flatpak/exports/share"));
        let mut seen = Vec::new();
        bases.retain(|b| {
            let new = !seen.contains(b);
            seen.push(b.clone());
            new
        });
        let mut flat: Vec<PathBuf> = bases.iter().map(|b| b.join("pixmaps")).collect();
        flat.push(PathBuf::from("/usr/share/pixmaps"));
        if let Some(h) = &home {
            flat.push(PathBuf::from(h).join(".icons"));
        }
        IconFinder::new(bases, flat)
    }

    /// The icon of an app key, or `None`. Reads a few small files.
    pub fn icon(&self, app_key: &str) -> Option<AppIcon> {
        let name = self.desktop_file(app_key).and_then(|t| icon_from_desktop_file(&t)).unwrap_or_else(|| app_key.to_string());
        self.by_name(&name)
    }

    fn desktop_file(&self, app_key: &str) -> Option<String> {
        let files = candidate_files(app_key);
        for base in &self.bases {
            for f in &files {
                if let Ok(t) = std::fs::read_to_string(base.join("applications").join(f)) {
                    return Some(t);
                }
            }
        }
        // The key is in lower case; the file may not be (`org.gnome.Calculator.desktop`).
        let wanted: Vec<String> = files.iter().map(|f| f.to_lowercase()).collect();
        for base in &self.bases {
            let Ok(dir) = std::fs::read_dir(base.join("applications")) else { continue };
            for e in dir.flatten() {
                if wanted.contains(&e.file_name().to_string_lossy().to_lowercase()) {
                    if let Ok(t) = std::fs::read_to_string(e.path()) {
                        return Some(t);
                    }
                }
            }
        }
        None
    }

    fn by_name(&self, name: &str) -> Option<AppIcon> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        // A full path in the desktop file.
        if Path::new(name).is_absolute() {
            return read_icon(Path::new(name));
        }
        // `Icon=foo.png` names the file; the theme names have no extension.
        let stem = [".png", ".svg"].iter().find_map(|e| name.strip_suffix(e)).unwrap_or(name);
        // A name is a file name, never a path.
        if stem.contains('/') || stem.contains("..") {
            return None;
        }
        for context in CONTEXTS {
            for theme in THEMES {
                for size in SIZES {
                    for base in &self.bases {
                        let root = base.join("icons").join(theme);
                        for dir in [root.join(size).join(context), root.join(context).join(size.split('x').next().unwrap_or(size))] {
                            if let Some(i) = in_dir(&dir, stem) {
                                return Some(i);
                            }
                        }
                    }
                }
            }
        }
        for dir in &self.flat {
            if let Some(i) = in_dir(dir, stem) {
                return Some(i);
            }
        }
        for base in &self.bases {
            if let Some(i) = in_dir(&base.join("icons"), stem) {
                return Some(i);
            }
        }
        None
    }
}

fn in_dir(dir: &Path, stem: &str) -> Option<AppIcon> {
    ["png", "svg"].iter().find_map(|ext| read_icon(&dir.join(format!("{stem}.{ext}"))))
}

/// The file as an icon, when it is a PNG or SVG that is small enough.
fn read_icon(path: &Path) -> Option<AppIcon> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => MIME_PNG,
        "svg" => MIME_SVG,
        _ => return None,
    };
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > ICON_MAX_BYTES as u64 {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    is_image(mime, &data).then_some(AppIcon { mime, data })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3];

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pulse-icons-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("temp folder");
        d
    }

    fn put(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        std::fs::write(path, bytes).expect("file");
    }

    #[test]
    fn icon_line_of_a_desktop_file() {
        let t = "[Desktop Entry]\nName=Calc\nIcon=org.gnome.Calculator\n[Desktop Action x]\nIcon=other\n";
        assert_eq!(icon_from_desktop_file(t).as_deref(), Some("org.gnome.Calculator"));
        assert_eq!(icon_from_desktop_file("[Other]\nIcon=x\n"), None);
        assert_eq!(icon_from_desktop_file("[Desktop Entry]\nIcon=\n"), None);
    }

    #[test]
    fn the_icon_comes_from_the_desktop_file_and_the_theme() {
        let base = temp("theme");
        // The app key is lower case; the file name is not.
        put(&base.join("applications/org.gnome.Calculator.desktop"), b"[Desktop Entry]\nName=Calculator\nIcon=calc-icon\n");
        put(&base.join("icons/hicolor/16x16/apps/calc-icon.png"), b"\x89PNG\r\n\x1a\nsmall");
        put(&base.join("icons/hicolor/48x48/apps/calc-icon.png"), PNG);
        let finder = IconFinder::new(vec![base.clone()], vec![]);
        let icon = finder.icon("org.gnome.calculator").expect("an icon");
        assert_eq!(icon.mime, "image/png");
        assert_eq!(icon.data, PNG, "the file bytes as they are, the 48 pixel one");
        assert!(finder.icon("nothing.here").is_none());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_kde_icon_kept_in_the_preferences_folder_is_found() {
        let base = temp("prefs");
        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
        put(&base.join("applications/org.kde.plasmashell.desktop"), b"[Desktop Entry]\nName=Plasma Desktop Workspace\nIcon=plasmashell\n");
        put(&base.join("icons/breeze/preferences/32/plasmashell.svg"), svg);
        let finder = IconFinder::new(vec![base.clone()], vec![]);
        let icon = finder.icon("org.kde.plasmashell").expect("the preferences icon");
        assert_eq!((icon.mime, icon.data.as_slice()), ("image/svg+xml", &svg[..]));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn svg_pixmaps_and_a_full_path_work() {
        let base = temp("other");
        let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>";
        put(&base.join("applications/vector.desktop"), b"[Desktop Entry]\nIcon=vector\n");
        put(&base.join("icons/hicolor/scalable/apps/vector.svg"), svg);
        put(&base.join("applications/old.desktop"), b"[Desktop Entry]\nIcon=old.png\n");
        put(&base.join("pixmaps/old.png"), PNG);
        let abs = base.join("elsewhere/abs.png");
        put(&abs, PNG);
        put(&base.join("applications/abs.desktop"), format!("[Desktop Entry]\nIcon={}\n", abs.display()).as_bytes());
        // A file that is not a picture, and a name that tries to leave the folder.
        put(&base.join("applications/bad.desktop"), b"[Desktop Entry]\nIcon=../../etc/passwd\n");
        put(&base.join("applications/fake.desktop"), b"[Desktop Entry]\nIcon=fake\n");
        put(&base.join("icons/hicolor/48x48/apps/fake.png"), b"not a picture");
        let finder = IconFinder::new(vec![base.clone()], vec![base.join("pixmaps")]);
        let v = finder.icon("vector").expect("svg");
        assert_eq!((v.mime, v.data.as_slice()), ("image/svg+xml", &svg[..]));
        assert_eq!(finder.icon("old").expect("pixmap").data, PNG);
        assert_eq!(finder.icon("abs").expect("path").data, PNG);
        assert!(finder.icon("bad").is_none());
        assert!(finder.icon("fake").is_none());
        let _ = std::fs::remove_dir_all(&base);
    }
}
