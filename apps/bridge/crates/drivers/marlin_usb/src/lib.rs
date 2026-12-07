//! Marlin over USB serial driver for the Refab bridge (ADR-0011, ADR-0018,
//! ADR-0020; spec: `docs/specs/printer-driver-interface.md`, research:
//! `docs/research/printer-integrations.md` › USB (Marlin)).
//!
//! One printer brand behind the `PrinterDriver` trait, with its simulator.
//! Depends on `refab-driver` only (of Refab's crates).
//!
//! - [`MarlinDriver`] streams a job from the local cache with line numbers
//!   and checksums, one line per `ok`, handles `Resend:` and `busy:`, reads
//!   capabilities (`M115`, and on request `M503`/`M420 V` for the
//!   detected profile, [`detect`]) and temperatures (`M155`, or `M105` polling),
//!   pauses, resumes, cancels and stops (`M112` ahead of everything).
//! - [`serial::SerialTransport`] is the real port (`serialport`, MPL-2.0).
//! - [`sim`] is the scriptable fake Marlin device the tests (and other
//!   packages) run the driver against.
//!
//! Module ↔ architecture part: `framing` marlin-framing, `flow`
//! marlin-flow, `response` (busy) marlin-busy, `temps` marlin-temps, `caps`
//! marlin-caps, `actions` marlin-actions, `job` + `conn` marlin-streamer and
//! marlin-estop, `serial` marlin-serial, `driver` marlin-impl, `sim`
//! marlin-sim.

pub mod actions;
pub mod caps;
mod config;
mod conn;
pub mod detect;
mod driver;
pub mod fixtures;
pub mod flow;
pub mod framing;
pub mod job;
mod lines;
pub mod query;
pub mod response;
pub mod serial;
pub mod sim;
pub mod temps;

pub use config::MarlinConfig;
pub use conn::{ERROR_PRINTER_PAUSED, ERROR_PROTOCOL};
pub use driver::MarlinDriver;
pub use serial::{SerialConfig, SerialTransport};
