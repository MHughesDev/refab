//! The Refab server binary (ADR-0028), run by the tray app on the control
//! PC. `refab-api` (or `refab-api serve`) opens the data folder, applies
//! migrations, creates the install on first start and serves the API.

use std::process::ExitCode;

use refab_api::app_config::AppConfig;
use refab_api::{build_state, listen, serve, telemetry};

#[tokio::main]
async fn main() -> ExitCode {
    telemetry::init();
    let command = std::env::args().nth(1).unwrap_or_else(|| "serve".into());
    let result = match command.as_str() {
        "serve" => run().await,
        "--version" | "version" => {
            println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        other => Err(format!("unknown command {other}; use serve")),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let config = AppConfig::from_env()?;
    let state = build_state(&config).await?;
    let listener = listen(config.listen_addr).await?;
    tracing::info!(addr = %config.listen_addr, data = %config.data_dir.display(), "refab-api listening");
    let db = state.db.clone();
    serve(listener, state, async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await?;
    db.close().await;
    Ok(())
}
