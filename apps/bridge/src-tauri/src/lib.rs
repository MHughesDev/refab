//! The Refab tray app (ADR-0019, ADR-0028): the one app the user installs.
//!
//! It supervises the `refab-api` server as its child process:
//! - [`channel`]: the supervision channel (`supervision-channel.md`);
//! - [`supervisor`]: start, health check, restart with backoff, shutdown;
//!   planned restarts (updates, phone access) never mid-print;
//! - [`pairing`]: bridge pairing with the key set the tray read;
//! - [`http`]: the tray's client for the server, with its credential;
//! - [`stop`]: Stop Printer through the core's gate, server or not;
//! - [`lan`]: the phones' listener address;
//! - [`logging`]: the redacted log file.

pub mod channel;
pub mod http;
pub mod ids;
pub mod lan;
pub mod logging;
pub mod pairing;
pub mod stop;
pub mod supervisor;
