// Every Tauri command the window may call: the one list that `build.rs`
// gives Tauri (each command gets an `allow-<name>` permission, and no other
// command can be invoked) and that `crate::window::COMMANDS` exports. The
// capability file allows exactly these; the shell registers exactly these
// (tests/window.rs checks all of them agree). Underscores become hyphens in
// the permission names.

/// Every command the window may call. Nothing else is registered or
/// allowed.
pub const COMMANDS: &[&str] = &[
    // Reads.
    "status",
    "printers",
    "phones",
    "grants",
    "logs",
    "autostart_enabled",
    "window_settings",
    "pairing_qr",
    "update_status",
    // The server, through the gateway (a route that acts needs a press).
    "api",
    // Acts: each needs the press of its own control.
    "stop_printer",
    "set_access_code",
    "set_allow_auto_approve",
    "enable_phone_access",
    "remove_phone",
    "rename_phone",
    "create_grant",
    "rotate_grant_token",
    "revoke_grant",
    "set_model_api_key",
    "pair_bridge",
    "set_autostart",
    "set_keep_running",
    "quit_app",
    "check_for_updates",
    "set_update_check_daily",
    "install_update",
    "install_update_when_idle",
    "cancel_update_wait",
];
