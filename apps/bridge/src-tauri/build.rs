//! Tauri's build step (icons, the Windows resource, the capability files)
//! runs only when the target is Windows: the shell is Windows only, and a
//! Linux build compiles the library and the tests without any WebView.
//!
//! The app manifest lists the window's commands (`src/window/command_list.rs`):
//! Tauri then makes an `allow-<command>` permission for each and refuses any
//! command the capability file does not allow (`desktop-app.md`, "How the
//! window reaches the server").

include!("src/window/command_list.rs");

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=src/window/command_list.rs");
    println!("cargo::rerun-if-changed=capabilities");
    let commands: &'static [&'static str] = COMMANDS;
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        tauri_build::try_build(
            tauri_build::Attributes::new()
                .app_manifest(tauri_build::AppManifest::new().commands(commands)),
        )
        .expect("the Tauri build step");
    }
}
