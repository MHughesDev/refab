//! The Refab server on the control PC (ADR-0001, ADR-0018, ADR-0028): one
//! process the tray app supervises, holding the modules `http`, `install`,
//! `grants`, `fleet`, `config`, `files` and `activity` (M1-07), with `hub`,
//! `jobs`, `approvals`, `notifications`, `mcp`, and `auth`, `pairing` and
//! `listen` (M1-16) added by later work packages.
//!
//! One install, one data set: SQLite and a files folder in the data folder
//! (`db`, `files`), no accounts. A request comes from a person (the tray or
//! a paired phone) or an agent under its grant (`principal`); human-only
//! actions accept only a person (`http::extract`). Secrets are kept with
//! DPAPI on Windows (`secrets`).

pub mod activity;
pub mod app_config;
pub mod clock;
pub mod config;
pub mod db;
pub mod error;
pub mod files;
pub mod fleet;
pub mod grants;
pub mod http;
pub mod hub;
pub mod ids;
pub mod install;
pub mod principal;
pub mod secrets;
pub mod state;
pub mod telemetry;

use std::net::SocketAddr;
use std::sync::Arc;

use app_config::{AppConfig, check_listen_addr};
use clock::SystemClock;
use db::Db;
use files::FileStore;
use fleet::relay::NoHub;
use principal::NoVerifier;
use secrets::SecretStore;
use state::AppState;

/// The secret store for this platform: DPAPI files on Windows; in memory
/// elsewhere (development only, nothing survives a restart).
pub fn platform_secret_store(config: &AppConfig) -> Result<Arc<dyn SecretStore>, String> {
    #[cfg(windows)]
    {
        Ok(Arc::new(
            secrets::DpapiSecretStore::new(&config.secrets_dir()).map_err(|e| e.to_string())?,
        ))
    }
    #[cfg(not(windows))]
    {
        let _ = config;
        tracing::warn!("not on Windows: secrets are kept in memory only");
        Ok(Arc::new(secrets::MemorySecretStore::default()))
    }
}

/// Build the application state: open (and migrate) the database, create the
/// install on first start, and open the files folder. The credential
/// verifier and the bridge relay are the safe defaults (nothing is accepted,
/// every bridge is offline) until M1-16 and M1-08 install theirs.
pub async fn build_state(config: &AppConfig) -> Result<AppState, String> {
    let db = Db::open(&config.database_path())
        .await
        .map_err(|e| e.to_string())?;
    let install = install::bootstrap(&db).await.map_err(|e| e.to_string())?;
    let files = FileStore::new(&config.files_dir(), &config.loopback_url())?;
    Ok(AppState {
        install: Arc::new(install),
        db,
        verifier: Arc::new(NoVerifier),
        files: Arc::new(files),
        relay: Arc::new(NoHub),
        secrets: platform_secret_store(config)?,
        clock: Arc::new(SystemClock),
    })
}

/// Bind the listener, refusing any address but loopback or a private
/// network one (CLAUDE.md rule 4).
pub async fn listen(addr: SocketAddr) -> Result<tokio::net::TcpListener, String> {
    let addr = check_listen_addr(addr)?;
    tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("cannot listen on {addr}: {e}"))
}

/// Serve `state` on `listener` until `shutdown` completes. Each request
/// carries its peer address (loopback checks, `files::serve_bridge`).
pub async fn serve(
    listener: tokio::net::TcpListener,
    state: AppState,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<(), String> {
    axum::serve(
        listener,
        http::router(state).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await
    .map_err(|e| e.to_string())
}
