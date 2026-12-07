//! Layer-2 bridge local safety gate for Refab (ADR-0005, ADR-0016, ADR-0018,
//! ADR-0023).
//!
//! Every command from the cloud passes [`Gate::check`] before it reaches a
//! driver. The gate runs the ten rules of the safety policy's "Bridge local
//! gate (layer 2)" in order (expiry, dedupe, clock, synced settings, allowed
//! set, token, bed-clear and auto-approve, printer state, temperature caps,
//! G-code scan) and returns a [`Verdict`] that maps onto the `ack`.
//!
//! Pure: the rules do no I/O and read no clock; the caller passes `now`, the
//! local [`Context`] and, for a start, a reader over the cached job file. The
//! one exception is the dedupe store ([`DedupeStore`]), whose file-backed
//! implementation ([`FileStore`]) is the only code here that touches the file
//! system. It fails closed.
//!
//! [`detection`] holds the one thing the bridge sends a printer on its own
//! rather than for a command: the read-only queries that learn what the
//! printer is (ADR-0033), allowed only by exact line and only while idle.

pub mod action;
pub mod config;
pub mod dedupe;
pub mod detection;
pub mod gate;
pub mod klipper;
pub mod scan;
pub mod verdict;

#[cfg(test)]
mod tests;

pub use action::ActionClass;
pub use config::{PrinterSettings, SyncedConfig};
pub use dedupe::{DedupeKey, DedupeStore, FileStore, MemoryStore, StoreError, StoreStart};
pub use detection::{
    DETECTION_QUERIES, PRINTER_QUERY_LINES, QueryRefusal, check_printer_query, check_query,
};
pub use gate::{
    Context, Gate, MAX_CLOCK_OFFSET_SECS, MAX_LIFETIME_SECS, PreScan, PreparedJob, StandingRecords,
    start_scan_policy,
};
pub use scan::{MotionLimits, ScanError, ScanPolicy, TempLimits, Violation, check_line, scan_file};
pub use verdict::{Rule, Verdict};
