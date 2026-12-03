//! OctoPrint printer driver for the Refab bridge (ADR-0011, ADR-0018,
//! ADR-0020; spec: `docs/specs/printer-driver-interface.md` › `octoprint`
//! specifics).
//!
//! OctoPrint is AGPL-3.0. This crate only talks to its HTTP API and push
//! socket; it copies nothing from OctoPrint, its plugins, Obico or Kiln, and
//! the simulator's recorded responses are written by hand from OctoPrint's
//! public API documentation (`docs/licensing.md`).
//!
//! - [`OctoPrintDriver`] uploads a job (`POST /api/files/local`), then
//!   selects and prints it, pauses, resumes and cancels through
//!   `POST /api/job`, sends `M112` as the emergency stop, and sets
//!   temperatures and homes through OctoPrint's typed endpoints. State and
//!   temperatures come from the push socket, with polling as the fallback.
//! - [`http::HttpTransport`] and [`push::PushSocketTransport`] are the
//!   production transports: plain HTTP and WebSocket to a loopback or
//!   private-network address only ([`address`]), no redirects, no proxy,
//!   no retries.
//! - [`sim`] is the fake OctoPrint the tests run the driver against.
//!
//! Depends on `refab-driver` only (of Refab's crates).

pub mod address;
pub mod api;
pub mod caps;
mod client;
mod config;
mod driver;
pub mod http;
pub mod identify;
mod monitor;
pub mod push;
pub mod sim;
pub mod state;
pub mod tracker;

#[cfg(test)]
mod socket_tests;

pub use address::ERROR_ADDRESS_NOT_ALLOWED;
pub use client::{
    API_KEY_HEADER, ERROR_CONFLICT, ERROR_KEY_REFUSED, ERROR_KEY_REQUIRED, ERROR_REDIRECT,
};
pub use config::{ApiKey, OctoPrintConfig};
pub use driver::OctoPrintDriver;
pub use tracker::ERROR_PRINTER_PAUSED;
