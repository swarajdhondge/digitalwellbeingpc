// The Pulse logo and the version (from Cargo.toml) in the file properties of the Windows program. Only for a Windows target.
fn main() {
    println!("cargo:rerun-if-changed=../pulse-shell/icons/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut resource = tauri_winres::WindowsResource::new();
    resource.set_icon("../pulse-shell/icons/icon.ico");
    resource.set("ProductName", "Pulse");
    resource.set("FileDescription", "Pulse command line");
    resource.compile().expect("the icon of the Windows program was not added");
}
