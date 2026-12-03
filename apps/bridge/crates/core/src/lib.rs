//! Bridge core for Refab (ADR-0018).
//!
//! Wires the cloud link to the gate and the gate to the printer drivers:
//! nothing reaches a driver without an accepted gate verdict
//! ([`BridgeCore`] is the link's command handler). Around that: one task
//! per printer, the job runner with its hash-checked cache, the local
//! settings (`config.sync` and the tray-only "Allow auto-approve"), the
//! DPAPI secret stores, keep-awake, and the after-print and failure
//! behaviour. The only crate that names driver crates.

mod blocking;
pub mod cache;
mod capabilities;
mod core;
pub mod drivers;
pub mod keep_awake;
pub mod local;
pub mod logging;
pub mod network;
pub mod pause;
mod persist;
mod printer;
pub mod registry;
pub mod secrets;
pub mod sink;
pub mod standing;
pub mod time;

// The tray app (`refab-bridge`) may depend on this crate only (ADR-0018).
// It reaches the protocol types, the link (pairing, the connection loop) and
// the driver trait through these re-exports, never through an edge of its own.
pub use refab_driver as driver;
pub use refab_link as link;
pub use refab_protocol as protocol;

pub use crate::core::{BridgeCore, CoreConfig, CoreDeps, PowerEvent, TrayError};
pub use cache::{Downloader, HttpDownloader, JobCache};
pub use drivers::{DriverFactory, StandardDrivers};
pub use keep_awake::{KeepAwake, PowerControl};
pub use local::LocalSettingsStore;
pub use secrets::{AccessCodeStore, ProtectedAccessCodeStore, ProtectedKeyStore};
pub use sink::{DeferredSink, EventSink};
pub use time::TimeSource;

#[cfg(test)]
mod tests;
