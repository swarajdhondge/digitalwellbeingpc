fn main() {
    // Every app command is an ACL permission (allow-<name>), so a window can be limited to the commands it needs
    //.
    let manifest = tauri_build::AppManifest::new().commands(&[
        "door",
        "door_state",
        "take_open_target",
        "window_control",
        "start_pulse",
        "texts",
        "open_folder",
        "open_link",
        "data_size",
        "install_info",
        "data_action",
        "dashboard_prompt",
        "dashboard_add",
        "dashboard_apply",
        "dashboard_link_fetch",
        "dashboard_link_add",
        "dashboard_link_cancel",
        "account_open_page",
        "box_beat",
        "box_open_main",
        "box_info",
        "selftest_info",
        "selftest_calls",
        "selftest_report",
    ]);
    // The icon of the program (the window and the file) is read from here; without this line a new picture does not make the shell build again.
    println!("cargo:rerun-if-changed=icons");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    // The C runtime is linked in (`.cargo/config.toml`: crt-static), so no vcruntime140.dll is needed on the PC. `tauri-build` (static_vcruntime) then cancels the
    // static universal C library and asks for the system one by a default library, which rustc cancels again ("no C library is left" note 4):
    // name the system one as an input file, which nothing cancels. Windows 10 has it in the system.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") && std::env::var("CARGO_CFG_TARGET_FEATURE").is_ok_and(|f| f.split(',').any(|x| x == "crt-static")) {
        println!("cargo:rustc-link-arg=ucrt.lib");
    }
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest)).expect("tauri build failed");
}
