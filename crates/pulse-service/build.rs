// The Pulse logo as the icon of pulse-app.exe and pulse-service.exe (the Start Menu and desktop shortcut of the package point at pulse-app.exe, and
// Windows shows the icon of the program it points at). Only for a Windows target; other systems build nothing here.
fn main() {
    println!("cargo:rerun-if-changed=../pulse-shell/icons/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = tauri_winres::WindowsResource::new();
    resource.set_icon("../pulse-shell/icons/icon.ico");
    resource.set("ProductName", "Pulse");
    resource.set("FileDescription", "Pulse");
    resource.compile().expect("the icon of the Windows programs was not added");
}
