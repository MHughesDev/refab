//! What every request handler and service shares.

use std::sync::Arc;

use crate::clock::Clock;
use crate::db::Db;
use crate::files::FileStore;
use crate::fleet::relay::CommandRelay;
use crate::install::Install;
use crate::principal::CredentialVerifier;
use crate::secrets::SecretStore;

/// The application's shared state.
#[derive(Clone)]
pub struct AppState {
    /// The install's fixed IDs.
    pub install: Arc<Install>,
    /// The SQLite database.
    pub db: Db,
    /// Turns a presented credential into a person or an agent (M1-16).
    pub verifier: Arc<dyn CredentialVerifier>,
    /// The files folder.
    pub files: Arc<FileStore>,
    /// The way to bridges (the Device Hub, M1-08).
    pub relay: Arc<dyn CommandRelay>,
    /// Server-side secrets (DPAPI on Windows).
    pub secrets: Arc<dyn SecretStore>,
    /// The time source.
    pub clock: Arc<dyn Clock>,
    /// The event stream the app and the tray show (M1-10 publishes).
    pub notifier: Arc<crate::notifications::Notifier>,
    /// The job runtime (M1-10), set once the Device Hub has started. Until
    /// then, and in builds without a hub, jobs are queued but none is sent.
    pub jobs: Arc<std::sync::OnceLock<Arc<crate::jobs::Runtime>>>,
    /// The worker host of Photos → CAD (P1-04), set once it has started.
    /// Until then, and in builds without one, the compute routes answer
    /// `unavailable` and no worker run starts.
    pub workers: Arc<std::sync::OnceLock<Arc<crate::workers::WorkerHost>>>,
    /// The design service's runtime (P1-09): the runs it follows and the
    /// progress it passes on. Set once the worker host has started.
    pub designs: Arc<std::sync::OnceLock<Arc<crate::designs::Runtime>>>,
}
