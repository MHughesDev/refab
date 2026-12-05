//! The Refab server on the control PC (ADR-0001, ADR-0018, ADR-0028): one
//! process the tray app supervises, holding the modules `http`, `install`,
//! `grants`, `fleet`, `config`, `files` and `activity` (M1-07), `hub`, the
//! Device Hub (M1-08), and `auth`, `pairing`, `listen` and `supervise`
//! (M1-16), with `jobs`, `approvals`, `notifications` and `mcp` added by
//! later work packages, and `workers`, the worker host of Photos → CAD
//! (P1-04).
//!
//! [`listen::run`] is the server process: the loopback and local-network
//! listeners, each with its own credential verifier (`auth`), the Device Hub
//! on loopback only, phone pairing and the supervision channel to the tray.
//!
//! One install, one data set: SQLite and a files folder in the data folder
//! (`db`, `files`), no accounts. A request comes from a person (the tray or
//! a paired phone) or an agent under its grant (`principal`); human-only
//! actions accept only a person (`http::extract`). Secrets are kept with
//! DPAPI on Windows (`secrets`).

pub mod activity;
pub mod app_config;
pub mod approvals;
pub mod assistant;
pub mod auth;
pub mod backup;
pub mod clock;
pub mod config;
pub mod db;
pub mod designs;
pub mod diagnostics;
pub mod error;
pub mod files;
pub mod fleet;
pub mod grants;
pub mod guides;
pub mod http;
pub mod hub;
pub mod ids;
pub mod install;
pub mod jobs;
pub mod kill_switch;
pub mod listen;
pub mod mcp;
pub mod notifications;
pub mod pairing;
pub mod principal;
pub mod projects;
pub mod remote;
pub mod secrets;
pub mod slicing;
pub mod state;
pub mod supervise;
pub mod telemetry;
pub mod tools;
pub mod upkeep;
pub mod workers;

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
/// every bridge is offline): [`listen::run`] installs each listener's own
/// verifier, and the Device Hub (M1-08) its relay.
pub async fn build_state(config: &AppConfig) -> Result<AppState, String> {
    let db = Db::open(&config.database_path())
        .await
        .map_err(|e| e.to_string())?;
    let install = install::bootstrap(&db).await.map_err(|e| e.to_string())?;
    let files = FileStore::new(&config.files_dir(), &config.loopback_url())?;
    let state = AppState {
        install: Arc::new(install),
        db,
        verifier: Arc::new(NoVerifier),
        files: Arc::new(files),
        relay: Arc::new(NoHub),
        notifier: Default::default(),
        jobs: Default::default(),
        workers: Default::default(),
        designs: Default::default(),
        secrets: platform_secret_store(config)?,
        clock: Arc::new(SystemClock),
    };
    // Saved projects (P1-13): compare the project folders with their index.
    projects::rebuild_at_start(&state).await;
    Ok(state)
}

/// Build the application state with the Device Hub (M1-08) as its bridge
/// relay. Returns the hub too: its routes ([`router_with_hub`]), its
/// pairing codes and token key set (the tray's supervision channel, M1-16).
pub async fn build_server(config: &AppConfig) -> Result<(AppState, Arc<hub::Hub>), String> {
    let mut state = build_state(config).await?;
    let hub = hub::Hub::start(&state).await?;
    state.relay = hub.clone();
    let jobs = jobs::Runtime::start(&state, hub.clone()).await?;
    let _ = state.jobs.set(jobs);
    // Printers added as they are found (W-09, ADR-0058; network ones that
    // need no key from W-11, ADR-0060).
    fleet::auto_add::start(&state, &hub);
    start_workers(&state, config).await?;
    // Automatic upkeep (W-11, ADR-0060): the update logged once, the daily
    // back-up, and the slicer found at every start.
    if let Err(e) = upkeep::note_version(&state.db).await {
        tracing::warn!(error = %e, "the version could not be noted");
    }
    upkeep::start(&state);
    slicing::find_at_start(&state);
    Ok((state, hub))
}

/// Start the worker host (P1-04) for the install's workers and engine pack,
/// next to the server's program, keep it in the state for the compute
/// routes, and start the design service's runtime on it.
/// GPU detection runs in the background and never fails the start.
pub async fn start_workers(
    state: &AppState,
    config: &AppConfig,
) -> Result<Arc<workers::WorkerHost>, String> {
    let install_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_owned))
        .unwrap_or_else(|| config.data_dir.clone());
    let host_config = workers::HostConfig::for_install(
        &config.data_dir,
        &install_dir,
        Arc::new(workers::detect::SystemDetector),
    );
    let host = workers::WorkerHost::start(
        state.db.clone(),
        state.files.clone(),
        state.clock.clone(),
        host_config,
    )
    .await?;
    let _ = state.workers.set(host.clone());
    // The design service (P1-09) follows the host's runs.
    designs::Runtime::start(state, Arc::new(designs::HostRunner(host.clone())))
        .await
        .map_err(|e| e.to_string())?;
    Ok(host)
}

/// Every route: the API's, the hub's (`/devices/…`, `/hub`), which answer
/// loopback peers only, the compute routes (P1-04), and the MCP endpoint
/// (`/v1/mcp`, M3-01), which answers on the loopback listener only.
pub fn router_with_hub(state: AppState, hub: Arc<hub::Hub>) -> axum::Router {
    http::router(state.clone())
        .merge(hub::routes(hub))
        .merge(http::mcp_routes(state))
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
    serve_router(listener, http::router(state), shutdown).await
}

/// Serve `router` on `listener` until `shutdown` completes, with each
/// request's peer address (the hub's loopback check needs it).
pub async fn serve_router(
    listener: tokio::net::TcpListener,
    router: axum::Router,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<(), String> {
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown)
    .await
    .map_err(|e| e.to_string())
}
