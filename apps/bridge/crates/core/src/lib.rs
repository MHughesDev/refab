//! Bridge core for Refab (ADR-0018).
//!
//! Printer manager, job runner and cache, local settings, secret store and
//! keep-awake. The only crate that names driver crates.
//!
//! Being built by M1-05.

mod blocking;
pub mod cache;
pub mod drivers;
pub mod keep_awake;
pub mod local;
pub mod logging;
pub mod pause;
mod persist;
pub mod registry;
pub mod secrets;
pub mod sink;
pub mod time;

pub use cache::{Downloader, HttpDownloader, JobCache};
pub use drivers::{DriverFactory, StandardDrivers};
pub use keep_awake::{KeepAwake, PowerControl};
pub use local::LocalSettingsStore;
pub use secrets::{AccessCodeStore, ProtectedAccessCodeStore, ProtectedKeyStore};
pub use sink::{DeferredSink, EventSink};
pub use time::TimeSource;
