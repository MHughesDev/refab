//! Stop Printer for a person at the PC (safety policy, "Human-only actions").
//!
//! The tray's Stop goes straight to the bridge core, never through the
//! server, so it works while the server is down or restarting. It is a
//! normal `printer.emergency_stop` command with a fresh ID and a 60 s expiry,
//! handed to the core's one command path: the local gate checks it like any
//! other (rule 1 expiry and rule 2 run-once apply; stop-direction commands
//! pass the other rules), and only an accepted command reaches the driver.
//! Nothing here can skip the gate.

use std::time::Duration;

use refab_bridge_core::BridgeCore;
use refab_bridge_core::TimeSource;
use refab_bridge_core::link::CommandHandler;
use refab_bridge_core::protocol::commands::Empty;
use refab_bridge_core::protocol::{Ack, Command, CommandBody, PrinterId, Timestamp};

use crate::ids::command_id;

/// How long the tray's Stop command lives.
pub const STOP_LIFETIME: Duration = Duration::from_secs(60);

/// Now in hub time when the offset is known (the gate works in hub time),
/// otherwise on the bridge's own clock.
fn stamp(time: &dyn TimeSource) -> Timestamp {
    let now = time.now();
    match time.clock_offset_s() {
        Some(offset) => now.checked_add_seconds(offset).unwrap_or(now),
        None => now,
    }
}

/// A fresh `printer.emergency_stop` for `printer`: new ID, sent now,
/// expiring in 60 s.
pub fn emergency_stop_command(printer: &PrinterId, time: &dyn TimeSource) -> Command {
    let ts = stamp(time);
    let expires_at = ts
        .checked_add_seconds(STOP_LIFETIME.as_secs() as i64)
        .unwrap_or(Timestamp::MAX);
    Command::new(
        command_id(),
        ts,
        expires_at,
        Some(printer.clone()),
        CommandBody::PrinterEmergencyStop(Empty {}),
    )
    .expect("printer.emergency_stop is printer-scoped and names a printer")
}

/// Stop `printer` now: build the command and hand it to the core's command
/// path. The ack is the gate's verdict.
pub async fn tray_stop(core: &BridgeCore, printer: &PrinterId, time: &dyn TimeSource) -> Ack {
    let command = emergency_stop_command(printer, time);
    tracing::info!(printer = %printer, command = %command.id(), "Stop Printer pressed in the tray");
    core.handle(command).await
}
