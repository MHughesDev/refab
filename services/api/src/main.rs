//! The Refab cloud binary (ADR-0001, ADR-0018).
//!
//! `refab-api serve` (the default) runs the HTTP API; `refab-api migrate`
//! applies the schema migrations as the owner (`DATABASE_URL_DIRECT`).

use std::process::ExitCode;

use refab_api::app_config::AppConfig;
use refab_api::{build_state, db, http, install_crypto_provider, telemetry};

#[tokio::main]
async fn main() -> ExitCode {
    telemetry::init();
    let command = std::env::args().nth(1).unwrap_or_else(|| "serve".into());
    let result = match command.as_str() {
        "serve" => serve().await,
        "migrate" => migrate().await,
        "--version" | "version" => {
            println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        other => Err(format!("unknown command {other}; use serve or migrate")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e}");
            ExitCode::FAILURE
        }
    }
}

async fn migrate() -> Result<(), String> {
    install_crypto_provider();
    let url = std::env::var("DATABASE_URL_DIRECT")
        .map_err(|_| "DATABASE_URL_DIRECT is not set".to_owned())?;
    let applied = db::migrate::run(&url).await.map_err(|e| e.to_string())?;
    tracing::info!(applied = ?applied, "migrations up to date");
    Ok(())
}

async fn serve() -> Result<(), String> {
    let config = AppConfig::from_env()?;
    let state = build_state(&config).await?;
    let listener = tokio::net::TcpListener::bind(&config.listen_addr)
        .await
        .map_err(|e| format!("cannot listen on {}: {e}", config.listen_addr))?;
    tracing::info!(addr = %config.listen_addr, "refab-api listening");
    axum::serve(listener, http::router(state))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .map_err(|e| e.to_string())
}
