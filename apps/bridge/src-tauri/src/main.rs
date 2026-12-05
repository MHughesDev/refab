//! `refab-bridge`: the Refab tray app. Windows only in v1 (ADR-0019); on
//! another platform it says so and exits. Everything it does is in the
//! `refab_bridge` library.

// No console window behind the tray app.
#![cfg_attr(windows, windows_subsystem = "windows")]

// The uninstaller runs `refab-bridge.exe --remove-claude-entries` (W-08):
// Refab's own entries leave Claude Code's and Claude Desktop's settings
// files, nothing else, and the app does not start.
#[cfg(windows)]
fn main() {
    if std::env::args().any(|a| a == refab_bridge::claude::REMOVE_FLAG) {
        refab_bridge::claude::remove_entries_from_env();
        return;
    }
    refab_bridge::shell::run();
}

#[cfg(not(windows))]
fn main() {
    if std::env::args().any(|a| a == refab_bridge::claude::REMOVE_FLAG) {
        refab_bridge::claude::remove_entries_from_env();
        return;
    }
    eprintln!(
        "The Refab tray app runs on Windows only. The library and its tests build everywhere."
    );
    std::process::exit(2);
}
