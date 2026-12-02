//! The Refab server binary (ADR-0028), run by the tray app on the control
//! PC. `refab-api serve --supervised` opens the data folder, applies
//! migrations, creates the install on first start, listens on loopback and,
//! with `REFAB_LAN_ADDR`, on the local network for phones, and talks to the
//! tray over its standard input and output
//! (`docs/specs/supervision-channel.md`). Without `--supervised` (a
//! development run) nothing is written to standard output and no tray
//! credential exists. Logs go to standard error.

use std::process::ExitCode;
use std::sync::Arc;

use refab_api::app_config::AppConfig;
use refab_api::listen::{self, ServerOptions};
use refab_api::supervise::stubs::NoHubYet;
use refab_api::telemetry;

#[tokio::main]
async fn main() -> ExitCode {
    telemetry::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options: Vec<&str> = args.iter().skip(1).map(String::as_str).collect();
    let result = match args.first().map_or("serve", String::as_str) {
        "serve" => match options.as_slice() {
            [] => run(false).await,
            ["--supervised"] => run(true).await,
            other => Err(format!(
                "unknown options {other:?}; use serve [--supervised]"
            )),
        },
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

async fn run(supervised: bool) -> Result<(), String> {
    let config = AppConfig::from_env()?;
    // The Device Hub (M1-08) provides the token key set and bridge pairing
    // codes; until it is installed there are none.
    let hub = Arc::new(NoHubYet);
    let opts = ServerOptions {
        lan_addr: listen::lan_addr_from_env()?,
        supervised,
        token_keys: hub.clone(),
        bridge_codes: hub,
    };
    tracing::info!(data = %config.data_dir.display(), supervised, "refab-api starting");
    listen::run(
        &config,
        opts,
        tokio::io::BufReader::new(tokio::io::stdin()),
        tokio::io::stdout(),
        async {
            let _ = tokio::signal::ctrl_c().await;
        },
    )
    .await
}
