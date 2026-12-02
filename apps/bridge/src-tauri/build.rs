//! Tauri's build step (icons, the Windows resource, the capability files)
//! runs only when the target is Windows: the shell is Windows only, and a
//! Linux build compiles the library and the tests without any WebView.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        tauri_build::build();
    }
}
