//! Display names of apps, as far as they need no system call: the known-app dictionary of 2.x and the camel case
//! split. Port of `Services/AppNameService.cs` (2.6.0).
//!
//! NOT ported here (a system part item): the step of `GetDisplayName` that reads the description of the program
//! file (`FileVersionInfo.FileDescription`, then `ProductName`, with the list of generic descriptions). It needs the
//! file system. In Pulse 3 the helper gives the display name at the time of use, and the store keeps it in
//! `app.name` (`spec/data-format.md` section 3.4, table `app`). [`display_name`] is therefore the 2.x order with the
//! middle step cut out: the dictionary, then the split of the camel case. A name that came from the helper must not
//! go through [`display_name`] again (the split would cut "DaVinci" into "Da Vinci"); the reports use the flag
//! `name_is_raw` of the app (`app.flags` bit 1) for this.
//!
//! Two small differences of the platform, both for text that no real program name has: the upper case of the first
//! letter is the invariant one (2.x uses the current culture, so a Turkish PC would turn `i` into the dotted capital
//! I), and "ignore case" compares each letter by its simple upper case (as.NET `OrdinalIgnoreCase`).

/// The known apps of 2.x, `AppNameService.KnownApps`: process name (any case) to display name. 89 entries, in the
/// order of the source.
pub const KNOWN_APPS: &[(&str, &str)] = &[
    // Browsers
    ("chrome", "Google Chrome"),
    ("msedge", "Microsoft Edge"),
    ("firefox", "Firefox"),
    ("brave", "Brave Browser"),
    ("opera", "Opera"),
    ("vivaldi", "Vivaldi"),
    ("iexplore", "Internet Explorer"),
    // Microsoft Office
    ("winword", "Microsoft Word"),
    ("excel", "Microsoft Excel"),
    ("powerpnt", "PowerPoint"),
    ("outlook", "Outlook"),
    ("onenote", "OneNote"),
    ("msteams", "Microsoft Teams"),
    ("teams", "Microsoft Teams"),
    // Development
    ("code", "VS Code"),
    ("cursor", "Cursor"),
    ("devenv", "Visual Studio"),
    ("rider", "JetBrains Rider"),
    ("idea64", "IntelliJ IDEA"),
    ("pycharm64", "PyCharm"),
    ("webstorm64", "WebStorm"),
    ("phpstorm64", "PhpStorm"),
    ("notepad++", "Notepad++"),
    ("sublime_text", "Sublime Text"),
    ("atom", "Atom"),
    ("WindowsTerminal", "Windows Terminal"),
    ("wt", "Windows Terminal"),
    ("powershell", "PowerShell"),
    ("pwsh", "PowerShell"),
    ("cmd", "Command Prompt"),
    ("GitHubDesktop", "GitHub Desktop"),
    ("SourceTree", "Sourcetree"),
    // Communication
    ("discord", "Discord"),
    ("slack", "Slack"),
    ("zoom", "Zoom"),
    ("whatsapp", "WhatsApp"),
    ("telegram", "Telegram"),
    ("signal", "Signal"),
    ("skype", "Skype"),
    // Entertainment
    ("spotify", "Spotify"),
    ("vlc", "VLC Player"),
    ("netflix", "Netflix"),
    ("steam", "Steam"),
    ("epicgameslauncher", "Epic Games"),
    ("obs64", "OBS Studio"),
    ("obs", "OBS Studio"),
    // Design
    ("photoshop", "Photoshop"),
    ("illustrator", "Illustrator"),
    ("figma", "Figma"),
    ("xd", "Adobe XD"),
    ("afterfx", "After Effects"),
    ("premiere", "Premiere Pro"),
    ("blender", "Blender"),
    // System
    ("explorer", "File Explorer"),
    ("taskmgr", "Task Manager"),
    ("notepad", "Notepad"),
    ("calc", "Calculator"),
    ("mspaint", "Paint"),
    ("snippingtool", "Snipping Tool"),
    ("ScreenSketch", "Snip & Sketch"),
    ("SystemSettings", "Settings"),
    ("mmc", "Console"),
    ("regedit", "Registry Editor"),
    ("control", "Control Panel"),
    // Productivity
    ("notion", "Notion"),
    ("obsidian", "Obsidian"),
    ("todoist", "Todoist"),
    ("evernote", "Evernote"),
    ("trello", "Trello"),
    // Utilities
    ("7zfm", "7-Zip"),
    ("winrar", "WinRAR"),
    ("everything", "Everything Search"),
    ("ditto", "Ditto Clipboard"),
    ("bitwarden", "Bitwarden"),
    ("1password", "1Password"),
    ("keepass", "KeePass"),
    // Cloud Storage
    ("onedrive", "OneDrive"),
    ("googledrivesync", "Google Drive"),
    ("dropbox", "Dropbox"),
    // PDF
    ("acrobat", "Adobe Acrobat"),
    ("acrord32", "Adobe Reader"),
    ("foxitreader", "Foxit Reader"),
    ("sumatrapdf", "SumatraPDF"),
    // Games
    ("minecraft", "Minecraft"),
    ("valorant", "Valorant"),
    ("fortnite", "Fortnite"),
    ("leagueclient", "League of Legends"),
    // Our app
    ("digitalwellbeing", "Pulse"),
    ("digital-wellbeing-app", "Pulse"),
];

/// One letter to its simple upper case (a letter with a longer upper case stays as it is).
pub(crate) fn upper_one(c: char) -> char {
    let mut upper = c.to_uppercase();
    match (upper.next(), upper.next()) {
        (Some(u), None) => u,
        _ => c,
    }
}

/// `StringComparer.OrdinalIgnoreCase`: equal when every letter has the same simple upper case.
pub(crate) fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.chars().map(upper_one).eq(b.chars().map(upper_one))
}

/// The curated name of a known app (the name without `.exe`, any case), or `None`.
pub fn known_app_name(name: &str) -> Option<&'static str> {
    KNOWN_APPS.iter().find(|(key, _)| eq_ignore_case(key, name)).map(|(_, display)| *display)
}

/// `AppNameService.GetDisplayName(processName)` without the file description step (see the module text).
///
/// 1. An empty text gives `Unknown`. (A text of spaces only is not empty: it is trimmed to nothing, finds no known
///    app and gives an empty text, as in 2.x.)
/// 2. Trim, and cut a `.exe` at the end (any case).
/// 3. A known app gives its curated name.
/// 4. Else a space goes between a lower case letter `a-z` and a capital `A-Z` that follows it, and the first letter
///    becomes a capital.
pub fn display_name(process_name: &str) -> String {
    if process_name.is_empty() {
        return "Unknown".to_string();
    }
    let mut clean = process_name.trim();
    if clean.len() >= 4 && clean.is_char_boundary(clean.len() - 4) && clean[clean.len() - 4..].eq_ignore_ascii_case(".exe") {
        clean = &clean[..clean.len() - 4];
    }
    if let Some(name) = known_app_name(clean) {
        return name.to_string();
    }
    prettify_name(clean)
}

/// `PrettifyName`: the regex `([a-z])([A-Z])` replaced by `$1 $2` (ASCII letters only), then the first letter in
/// upper case. A first letter outside the basic plane stays as it is (2.x changes one UTF-16 unit).
fn prettify_name(name: &str) -> String {
    if name.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = name.chars().collect();
    let mut spaced = String::with_capacity(name.len() + 4);
    let mut i = 0;
    while i < chars.len() {
        spaced.push(chars[i]);
        if chars[i].is_ascii_lowercase() && chars.get(i + 1).is_some_and(char::is_ascii_uppercase) {
            spaced.push(' ');
        }
        i += 1;
    }
    let mut it = spaced.chars();
    match it.next() {
        Some(first) => {
            let upper = if first.len_utf16() == 1 { upper_one(first) } else { first };
            let mut out = String::with_capacity(spaced.len());
            out.push(upper);
            out.push_str(it.as_str());
            out
        }
        None => spaced,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dictionary_has_89_entries_and_no_double_key() {
        assert_eq!(KNOWN_APPS.len(), 89);
        for (i, (a, _)) in KNOWN_APPS.iter().enumerate() {
            for (b, _) in &KNOWN_APPS[i + 1..] {
                assert!(!eq_ignore_case(a, b), "key {a} is there twice (2.x would throw at start)");
            }
        }
    }

    #[test]
    fn display_name_table() {
        let table: &[(&str, &str)] = &[
            ("", "Unknown"),
            ("chrome", "Google Chrome"),
            ("chrome.exe", "Google Chrome"),
            ("CHROME.EXE", "Google Chrome"),
            ("  Chrome.Exe  ", "Google Chrome"),
            ("Code", "VS Code"),
            ("vlc", "VLC Player"),
            ("windowsterminal", "Windows Terminal"), // the key is written WindowsTerminal; any case matches
            ("GITHUBDESKTOP", "GitHub Desktop"),
            ("notepad++", "Notepad++"),
            ("ScreenSketch", "Snip & Sketch"),
            ("digital-wellbeing-app", "Pulse"),
            ("myCoolApp", "My Cool App"),
            ("mycoolapp", "Mycoolapp"),
            ("MyCoolApp", "My Cool App"),
            ("aBC", "A BC"),            // one space, between a and B only
            ("aBcD", "A Bc D"),
            ("xmlHttpRequest", "Xml Http Request"),
            ("ABC", "ABC"),             // no lower case letter before a capital
            ("a", "A"),
            ("é", "É"),
            ("éA", "ÉA"),               // é is not in a-z: no space
            (".exe", ""),               // the whole name is the extension
            ("   ", ""),                // spaces only are not empty, so not Unknown
            ("my app.exe", "My app"),
            ("🎮game", "🎮game"),        // a first letter outside the basic plane stays
        ];
        for &(input, expected) in table {
            assert_eq!(display_name(input), expected, "display_name({input:?})");
        }
    }
}
