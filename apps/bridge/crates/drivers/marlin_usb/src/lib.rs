//! Marlin over USB serial driver for the Refab bridge (ADR-0011, ADR-0018,
//! ADR-0020; spec: `docs/specs/printer-driver-interface.md`, research:
//! `docs/research/printer-integrations.md` › USB (Marlin)).
//!
//! One printer brand behind the `PrinterDriver` trait, with its simulator.
//! Depends on `refab-driver` only (of Refab's crates).
//!
//! The Marlin host protocol pieces: line framing, the resend window,
//! received-line classification, temperature reports, host actions, `M115`
//! capabilities and the job file reader.

pub mod actions;
pub mod caps;
mod config;
pub mod fixtures;
pub mod flow;
pub mod framing;
pub mod job;
#[allow(dead_code)] // used by the connection task (next commit)
mod lines;
pub mod response;
pub mod temps;

pub use config::MarlinConfig;
