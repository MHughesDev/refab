//! Live events (architecture "Telemetry Fan-out"): presence and what the
//! bridge reports, for every paired app socket watching (M1-11, M1-16) and
//! for the job service (M1-10). A broadcast channel: a slow subscriber
//! misses events (`Lagged`) and re-reads the shadow copy; nothing here is the
//! record of truth (the database is).

use refab_protocol::{BridgeBody, DeviceId, PrinterId, Timestamp};

/// Events buffered per subscriber before the oldest is dropped.
pub const CAPACITY: usize = 1024;

/// One live event. Never holds a secret: bridge messages carry none.
#[derive(Clone, Debug, PartialEq)]
pub enum LiveEvent {
    /// A bridge's session opened or ended.
    Presence {
        /// The bridge.
        device_id: DeviceId,
        /// Online now.
        online: bool,
    },
    /// A report from a bridge, after dedupe and the snapshot rule: a
    /// `state.snapshot`, `printer.state`, `printer.telemetry`,
    /// `printer.local_settings`, `printer.discovered`,
    /// `printer.query_answer`, `job.*` or `camera.snapshot`.
    Bridge {
        /// The bridge.
        device_id: DeviceId,
        /// The printer, for printer-scoped reports.
        printer_id: Option<PrinterId>,
        /// When the bridge made it.
        ts: Timestamp,
        /// The report.
        body: BridgeBody,
    },
}
