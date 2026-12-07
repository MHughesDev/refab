//! Klipper printers through Moonraker, for the Refab bridge (ADR-0011,
//! ADR-0018, ADR-0020; spec: `docs/specs/printer-driver-interface.md`,
//! "`moonraker` specifics").
//!
//! One printer brand behind the `PrinterDriver` trait, with its simulator.
//! Depends on `refab-driver` only (of Refab's crates), with its `net`
//! transports. Moonraker (GPL-3.0) is only ever talked to over its HTTP and
//! WebSocket API; nothing of it is copied here (docs/licensing.md).
//!
//! - [`MoonrakerDriver`]: uploads and starts jobs, pauses, resumes, cancels,
//!   stops (`/printer/emergency_stop`), drives heaters and axes through
//!   typed controls, and keeps the state from a WebSocket subscription to
//!   Klipper's printer objects. [`MoonrakerDriver::over_network`] builds it
//!   for a printer's address with its optional API key.
//! - [`identify`] / [`identify_at`]: the read-only identification request
//!   sent before a printer is added (no key; nothing on the printer
//!   changes).
//! - [`sim`]: the fake Moonraker (recorded responses in [`fixtures`], a
//!   simulated Klipper behind the WebSocket) the tests run the driver
//!   against.

pub mod api;
pub mod caps;
mod config;
mod conn;
mod driver;
pub mod fixtures;
pub mod gcode;
mod identify;
pub mod query;
pub mod rpc;
pub mod sim;
pub mod state;
pub mod status;

pub use api::{ERROR_KEY_REFUSED, ERROR_KEY_REQUIRED, ERROR_NOT_A_PRINTER, ERROR_REDIRECT};
pub use config::{DEFAULT_PORT, MoonrakerConfig, TempCaps, UserCaps, check_target};
pub use driver::{
    API_KEY_HEADER, ApiKey, DETECTION_QUERIES, MoonrakerDriver, MoonrakerInfo, QUERY_BED_MESH,
    QUERY_CONFIG, QUERY_SYSTEM_INFO,
};
pub use identify::{IDENTIFY_REQUESTS, IDENTIFY_TIMEOUT, Identification, identify, identify_at};
pub use query::QUERY_REQUESTS;
pub use refab_driver::transport::address::check_printer_ip;
pub use refab_driver::transport::net::{Endpoint, NetConfig};
pub use state::{ERROR_KLIPPY_DISCONNECTED, ERROR_PRINTER_PAUSED};
