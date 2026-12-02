//! Bridge core for Refab (ADR-0018).
//!
//! Printer manager, job runner and cache, local settings, secret store and
//! keep-awake. The only crate that names driver crates.
//!
//! Being built by M1-05.

mod blocking;
pub mod cache;
pub mod keep_awake;
pub mod local;
pub mod pause;
mod persist;
pub mod secrets;

pub use cache::{Downloader, HttpDownloader, JobCache};
pub use keep_awake::{KeepAwake, PowerControl};
pub use local::LocalSettingsStore;
pub use secrets::{AccessCodeStore, ProtectedAccessCodeStore, ProtectedKeyStore};
