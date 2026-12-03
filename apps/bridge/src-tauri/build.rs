//! Tauri's build step (icons, the Windows resource, the capability files)
//! runs only when the target is Windows: the shell is Windows only, and a
//! Linux build compiles the library and the tests without any WebView.
//!
//! The app manifest lists the window's commands (`src/window/command_list.rs`):
//! Tauri then makes an `allow-<command>` permission for each and refuses any
//! command the capability file does not allow (`desktop-app.md`, "How the
//! window reaches the server").
//!
//! The engine pack's built-in values (`REFAB_ENGINE_PACK_FILE`, `_SIZE`,
//! `_SHA256`, set by `release.yml`; ADR-0043) are read with `option_env!`
//! in `src/engine_pack`. Here they are checked, so a release build with a
//! bad or partial set fails rather than ship a tray that trusts it, and the
//! crate is rebuilt when they change.

include!("src/window/command_list.rs");
include!("src/engine_pack/built_in.rs");

const ENGINE_PACK_VARS: [&str; 3] = [
    "REFAB_ENGINE_PACK_FILE",
    "REFAB_ENGINE_PACK_SIZE",
    "REFAB_ENGINE_PACK_SHA256",
];

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=src/window/command_list.rs");
    println!("cargo::rerun-if-changed=src/engine_pack/built_in.rs");
    println!("cargo::rerun-if-changed=capabilities");
    for var in ENGINE_PACK_VARS {
        println!("cargo::rerun-if-env-changed={var}");
    }
    let [file, size, sha256] = ENGINE_PACK_VARS.map(|v| std::env::var(v).ok());
    let version = std::env::var("CARGO_PKG_VERSION").expect("Cargo sets the version");
    if let Err(why) = check_built_in(
        file.as_deref(),
        size.as_deref(),
        sha256.as_deref(),
        &version,
    ) {
        panic!("the engine pack's built-in values: {why}");
    }
    let commands: &'static [&'static str] = COMMANDS;
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        tauri_build::try_build(
            tauri_build::Attributes::new()
                .app_manifest(tauri_build::AppManifest::new().commands(commands)),
        )
        .expect("the Tauri build step");
    }
}
