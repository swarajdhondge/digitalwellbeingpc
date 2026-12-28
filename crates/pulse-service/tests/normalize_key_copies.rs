//! The importer of the store has its own copy of the 2.x `NormalizeKey` rule (the store does not depend on the core).
//! Both copies get the same inputs here and must give the same outputs, so they cannot drift apart.

#[test]
fn normalize_key_of_the_store_equals_the_core() {
    let inputs = [
        "",
        "   ",
        "chrome",
        "Chrome",
        "chrome.exe",
        "Chrome.EXE",
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        "C:/Apps/VLC/vlc.exe",
        "  devenv  ",
        ".hidden",
        "archive.tar.gz",
        r"C:\x\folder\",
        "C:/x/",
        "İstanbul.exe",
        "微信.exe",
        "ÀÉÎ",
        "a.b.c",
        " Foo.Exe ",
        "trailing.",
    ];
    for input in inputs {
        assert_eq!(pulse_store::import::normalize_key(input), pulse_core::identity::normalize_key(Some(input)), "{input:?}");
    }
}
