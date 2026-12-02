//! What every request handler and service shares.

use std::sync::Arc;

use crate::auth::TokenVerifier;
use crate::clock::Clock;
use crate::db::Db;
use crate::files::FileStore;
use crate::fleet::relay::CommandRelay;
use crate::secrets::SecretStore;

/// The application's shared state.
#[derive(Clone)]
pub struct AppState {
    /// The database, as the API's non-owner role.
    pub db: Db,
    /// Access-token verification.
    pub verifier: Arc<dyn TokenVerifier>,
    /// Object storage.
    pub files: Arc<FileStore>,
    /// The way to bridges (the Device Hub, M1-08).
    pub relay: Arc<dyn CommandRelay>,
    /// Server-side secrets.
    pub secrets: Arc<dyn SecretStore>,
    /// The time source.
    pub clock: Arc<dyn Clock>,
    /// refab.ai, for settings links.
    pub web_url: Arc<str>,
}
