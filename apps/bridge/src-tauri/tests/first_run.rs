//! W-09 (ADR-0058; `desktop-app.md`, "First run"): the welcome screen's
//! commands. `Done` is the window's own act behind a press; the QR code is
//! a read that carries the away-from-home tick; no window route reaches
//! pairing.

use std::path::Path;

use refab_bridge::window::{COMMANDS, PRESS_COMMANDS};

fn shell() -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/shell/mod.rs"))
        .unwrap()
        .replace("\r\n", "\n")
}

fn body<'a>(shell: &'a str, f: &str) -> &'a str {
    let start = shell
        .find(&format!("async fn {f}("))
        .unwrap_or_else(|| panic!("{f} is registered"));
    &shell[start..start + shell[start..].find("\n}\n").unwrap()]
}

#[test]
fn finish_first_run_needs_a_press() {
    assert!(COMMANDS.contains(&"finish_first_run"));
    assert!(PRESS_COMMANDS.contains(&"finish_first_run"));
    let shell = shell();
    let body = body(&shell, "finish_first_run");
    let pressed = body
        .find("pressed(&guard, \"finish_first_run\"")
        .expect("the press is checked");
    let acts = body.find("commands::finish_first_run").unwrap();
    assert!(pressed < acts, "{body}");
    // Allowed in the window's capability, like every command.
    let caps = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities/default.json"),
    )
    .unwrap();
    assert!(caps.contains("\"allow-finish-first-run\""));
}

#[test]
fn the_qr_is_a_read_with_the_away_from_home_tick() {
    assert!(COMMANDS.contains(&"pairing_qr"));
    assert!(!PRESS_COMMANDS.contains(&"pairing_qr"));
    let shell = shell();
    let body = body(&shell, "pairing_qr");
    assert!(body.contains("remote: Option<bool>"), "{body}");
    // No window route reaches pairing or the remote link's switch.
    for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
        for path in ["/v1/pairing/qr", "/v1/pairing/claim"] {
            assert!(
                refab_bridge::window::routes::find(method, path).is_none(),
                "{method} {path} is a window route"
            );
        }
    }
    assert!(refab_bridge::window::routes::find("POST", "/v1/remote-link").is_none());
}
