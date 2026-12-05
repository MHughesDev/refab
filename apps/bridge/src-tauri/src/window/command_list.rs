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
    // A project file's bytes (the 3D view, photos): a read.
    "project_file",
    "update_status",
    // The server, through the gateway (a route that acts needs a press).
    "api",
    // The Assistant's app socket, held in Rust (W-06): start it (a read).
    "assistant_connect",
    // Acts: each needs the press of its own control.
    "assistant_send",
    "stop_printer",
    "set_access_code",
    "add_network_printer",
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
    // Projects (P1-16): the save and open dialogs, and Explorer.
    "export_project",
    "import_project",
    "show_in_folder",
    "check_for_updates",
    "set_update_check_daily",
    "install_update",
    "install_update_when_idle",
    "cancel_update_wait",
    // W-04. A read: this install's folder, version, server path and port
    // (Settings, and the agents' set-up text). No secret.
    "install_info",
    // P1-23. A read: the install's THIRD-PARTY-NOTICES.txt (Settings ›
    // About). No argument, so no other file.
    "third_party_notices",
    // Acts: Jobs (`Print a file`, `Print again`: create and ask for
    // approval, never approve), Activity's `Export CSV…`, Settings › Data
    // and Diagnostics, Settings › Assistant's keys, and `Copy` of a set-up
    // text that holds a token.
    "print_file",
    "print_again",
    "export_activity",
    "back_up",
    "restore_backup",
    "open_data_folder",
    "restart_server",
    "save_support_bundle",
    "set_openai_compatible_api_key",
    "remove_model_api_key",
    "copy_secret_text",
    // W-07. Acts: `Add to Claude Desktop` saves an extension that holds no
    // token and makes its grant.
    "add_to_claude_desktop",
    // P1-26, Settings › Scanning. A read: what the build offers, what is
    // installed and the progress (no path, no secret). Then the three
    // actions, each with its own press.
    "scan_engine",
    "add_scan_engine",
    "update_scan_engine",
    "remove_scan_engine",
    // G-03, Home > This PC. Acts: `Fix` runs Refab's firewall rules' `add`
    // through Windows' administrator prompt (the firewall's state is in
    // `status`, a read).
    "fix_firewall",
    // G-01, Settings › Slicer. Acts: the open dialog, then the picked
    // program to `PUT /v1/slicer`; the web view never names a path.
    "choose_slicer",
    // M4-01, Settings › About. Acts: `Save diagnostics…` opens the save
    // dialog, then writes the server's redacted diagnostics there.
    "save_diagnostics",
    // R-03, Phones & agents (ADR-0055). Acts: `Reach from anywhere` (the
    // firewall rule with one administrator prompt, then the server), a
    // phone's `Remote access` and `Disconnect`. Never a window route.
    "set_remote_link",
    "set_phone_remote",
    "disconnect_remote_phone",
    // W-08, Phones & agents › Claude on this PC (ADR-0057). A read: the
    // switch and the Claude apps found (no path to a secret, no token).
    // Acts: `Let Claude on this PC use Refab`, the person's own switch
    // (the local grant and Refab's entries in Claude's settings files).
    // Never a window route.
    "claude_on_this_pc",
    "set_claude_on_this_pc",
    // W-09, the welcome screen (ADR-0058). Acts: `Done`, the end of the
    // first run (the window opens on Home from then on).
    "finish_first_run",
];
