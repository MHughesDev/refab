//! The Windows app's window (`desktop-app.md`; ADR-0035): the commands it
//! may call, the press behind the ones that act, its one way to the server,
//! and what closing and quitting do.
//!
//! - [`COMMANDS`] lists every Tauri command the window may call: the shell
//!   registers exactly these, and the capability file allows exactly these
//!   (a test checks all three agree).
//! - [`PRESS_COMMANDS`] need the press of their own control
//!   ([`activation`]); the shell checks it before anything else.
//! - [`gateway`]: the `api` command, over [`routes`].
//! - [`lifecycle`]: close hides, quit asks while a printer is active.
//! - [`assistant`]: the Assistant's app socket, held in Rust (W-06).
//! - [`projects`]: the Projects page's files, export, import and `Show in
//!   folder`, which do not fit the gateway's JSON text.
//! - [`extension`]: `Add to Claude Desktop` (W-07), a grant and a `.mcpb`
//!   file that holds no token.
//! - [`slicer`]: Settings › Slicer's `Choose…` (G-01): the picked
//!   program goes to `PUT /v1/slicer` from Rust.

pub mod activation;
pub mod assistant;
pub mod desk;
pub mod extension;
pub mod gateway;
pub mod lifecycle;
pub mod projects;
pub mod routes;
pub mod slicer;

use std::time::Duration;

use crate::host::Host;

include!("command_list.rs");

/// The commands that act: each refuses a call without the press of its own
/// control (`not_user_activated`). `api` checks the press per route
/// ([`routes::Access::Press`]).
pub const PRESS_COMMANDS: &[&str] = &[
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
    "export_project",
    "import_project",
    "show_in_folder",
    "check_for_updates",
    "set_update_check_daily",
    "install_update",
    "install_update_when_idle",
    "cancel_update_wait",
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
    "add_to_claude_desktop",
    "add_scan_engine",
    "update_scan_engine",
    "remove_scan_engine",
    "fix_firewall",
    "choose_slicer",
    "save_diagnostics",
    "set_remote_link",
    "set_phone_remote",
    "disconnect_remote_phone",
    "set_claude_on_this_pc",
    "finish_first_run",
];

/// The active printers, by name, for the quit question. Names come from the
/// server when it answers within 2 s.
pub async fn active_printers(host: &Host) -> Vec<String> {
    let snapshot = host.core().snapshot_now();
    if !snapshot.printers.iter().any(lifecycle::is_active) {
        return Vec::new();
    }
    let names = match host.client() {
        Some(c) => tokio::time::timeout(Duration::from_secs(2), c.printers())
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default(),
        None => Vec::new(),
    };
    lifecycle::active_names(&snapshot, &|id| {
        names
            .iter()
            .find(|n| n.printer_id == id)
            .map(|n| n.name.clone())
    })
}

/// The tray icon's overall state (`desktop-app.md`, "Running in the
/// background"), shown as its tooltip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayState {
    /// Everything is up; nothing is active.
    Ready,
    /// A printer is active.
    Busy,
    /// A printer paused by a fault, or the bridge is not paired.
    NeedsYou,
    /// The server is not running.
    Error,
}

impl TrayState {
    /// The tooltip.
    pub fn tooltip(self) -> &'static str {
        match self {
            TrayState::Ready => "Refab: ready",
            TrayState::Busy => "Refab: printing",
            TrayState::NeedsYou => "Refab: needs you",
            TrayState::Error => "Refab: the server is not running",
        }
    }
}

/// The overall state from the server, the bridge's pairing and the
/// printers.
pub fn tray_state(
    server: &crate::supervisor::ServerStatus,
    bridge_paired: bool,
    snapshot: &refab_bridge_core::protocol::events::StateSnapshot,
) -> TrayState {
    use crate::supervisor::ServerState;
    use refab_bridge_core::protocol::events::PrinterState;
    if !matches!(server.state, ServerState::Running { .. }) {
        return TrayState::Error;
    }
    let fault = snapshot.printers.iter().any(|p| match &p.state {
        PrinterState::Paused { reason } => reason.is_fault(),
        PrinterState::Error { .. } => true,
        _ => false,
    });
    if fault || !bridge_paired {
        TrayState::NeedsYou
    } else if snapshot.printers.iter().any(lifecycle::is_active) {
        TrayState::Busy
    } else {
        TrayState::Ready
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn press_commands_are_commands() {
        for c in PRESS_COMMANDS {
            assert!(COMMANDS.contains(c), "{c}");
        }
        let mut sorted = COMMANDS.to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), COMMANDS.len(), "a command is listed twice");
    }
}
