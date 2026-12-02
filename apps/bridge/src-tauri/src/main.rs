//! `refab-bridge`: the Refab tray app. Windows only in v1 (ADR-0019); on
//! another platform it says so and exits. Everything it does is in the
//! `refab_bridge` library.

// No console window behind the tray app.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    refab_bridge::shell::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!(
        "The Refab tray app runs on Windows only. The library and its tests build everywhere."
    );
    std::process::exit(2);
}
