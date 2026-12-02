//! The Refab cloud service (ADR-0001, ADR-0018): one deployable holding the
//! modules `http`, `accounts`, `fleet`, `config`, `files` and `activity`
//! (M1-07), with `hub`, `jobs`, `approvals`, `notifications` and `mcp` added
//! by later work packages.
//!
//! Tenancy (ADR-0009): every table carries `account_id` under forced
//! row-level security, and the API connects as a role that cannot bypass it
//! (`db`). Identity (ADR-0008): OIDC access tokens, a person's session told
//! apart from an agent's token (`auth`). Human-only actions accept only a
//! person's session (`http::extract`).

pub mod accounts;
pub mod activity;
pub mod app_config;
pub mod auth;
pub mod clock;
pub mod config;
pub mod db;
pub mod error;
pub mod files;
pub mod fleet;
pub mod http;
pub mod ids;
pub mod secrets;
pub mod state;
pub mod telemetry;

use std::sync::Arc;

use app_config::{AppConfig, ObjectStoreConfig};
use auth::oidc::{OidcKeys, OidcVerifier};
use clock::SystemClock;
use db::Db;
use files::FileStore;
use fleet::relay::NoHub;
use secrets::EnvSecretStore;
use state::AppState;

/// Use the ring provider for TLS (rustls), process-wide. Never aws-lc-rs.
pub fn install_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Build the application state from configuration.
pub async fn build_state(config: &AppConfig) -> Result<AppState, String> {
    install_crypto_provider();
    let db = Db::connect(&config.database_url, 16)
        .await
        .map_err(|e| e.to_string())?;
    let http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?;
    let keys = OidcKeys::new(&config.oidc_issuer, http)?;
    let verifier = OidcVerifier::new(&config.oidc_issuer, &config.oidc_audience, Arc::new(keys));
    let files = match &config.object_store {
        ObjectStoreConfig::Local { dir } => FileStore::local(dir, &config.public_url)?,
        ObjectStoreConfig::S3 => FileStore::s3_from_env()?,
    };
    Ok(AppState {
        db,
        verifier: Arc::new(verifier),
        files: Arc::new(files),
        relay: Arc::new(NoHub),
        secrets: Arc::new(EnvSecretStore),
        clock: Arc::new(SystemClock),
        web_url: config.web_url.as_str().into(),
    })
}
