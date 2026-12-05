//! The Refab server binary (ADR-0028), run by the tray app on the control
//! PC. `refab-api serve --supervised` opens the data folder, applies
//! migrations, creates the install on first start, listens on loopback and,
//! with `REFAB_LAN_ADDR`, on the local network for phones, and talks to the
//! tray over its standard input and output
//! (`docs/specs/supervision-channel.md`). Without `--supervised` (a
//! development run) nothing is written to standard output and no tray
//! credential exists. Logs go to standard error.
//!
//! `refab-api mcp` is the stdio MCP launcher an agent on the PC starts, with
//! its grant token in `REFAB_AGENT_TOKEN`: it forwards to the running server
//! over 127.0.0.1 and never opens the data folder (`refab_api::mcp::stdio`).
//! `refab-api mcp --local-grant` (ADR-0057) instead reads the install's
//! local grant token from its one DPAPI file, as the same Windows user; with
//! none it says Claude on this PC is turned off and exits with status 2.
//!
//! `refab-api firewall add | remove | check | present` adds, removes or
//! checks the workers' Windows Firewall rules for the install this program
//! is in (`refab_api::workers::firewall`); the installer's hooks run it.

use std::process::ExitCode;

use refab_api::app_config::AppConfig;
use refab_api::listen::{self, ServerOptions};
use refab_api::{build_server, telemetry};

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
        // The stdio MCP launcher an agent on the PC starts (mcp-tools spec,
        // "The stdio launcher"): a client of the running server only.
        "mcp" => match options.as_slice() {
            [] => refab_api::mcp::stdio::main().await,
            // Claude on this PC (ADR-0057, W-08): the install's local grant
            // token from the DPAPI store, as this Windows user.
            ["--local-grant"] => {
                use refab_api::mcp::stdio::{self, LocalGrantExit};
                match stdio::main_local_grant().await {
                    Ok(()) => Ok(()),
                    Err(LocalGrantExit::TurnedOff) => {
                        eprintln!("{}", stdio::LOCAL_GRANT_OFF);
                        return ExitCode::from(stdio::LOCAL_GRANT_OFF_EXIT);
                    }
                    Err(LocalGrantExit::Failed(e)) => Err(e),
                }
            }
            other => Err(format!(
                "unknown options {other:?}; use mcp [--local-grant]"
            )),
        },
        // The workers' firewall rules (worker-protocol.md, "The firewall
        // rules"), run by the installer's hooks: add | remove | check | present.
        "firewall" => refab_api::workers::firewall::command(&options),
        "--version" | "version" => {
            println!("{} {}", env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        other => Err(format!(
            "unknown command {other}; use serve, mcp or firewall"
        )),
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
    // The Device Hub (M1-08) holds the approval-token key set and issues
    // bridge pairing codes for the supervision channel.
    let (state, hub) = build_server(&config).await?;
    let opts = ServerOptions {
        lan_addr: listen::lan_addr_from_env()?,
        supervised,
        token_keys: hub.clone(),
        bridge_codes: std::sync::Arc::new(refab_api::supervise::HubWithNotifications {
            hub: hub.clone(),
            notifier: state.notifier.clone(),
        }),
    };
    tracing::info!(data = %config.data_dir.display(), supervised, "refab-api starting");
    let workers = state.workers.clone();
    let result = listen::run(
        &config,
        state,
        hub,
        opts,
        tokio::io::BufReader::new(tokio::io::stdin()),
        tokio::io::stdout(),
        async {
            let _ = tokio::signal::ctrl_c().await;
        },
    )
    .await;
    // Workers get `cancel` (`shutdown`) and 5 s; the next start retries them.
    if let Some(workers) = workers.get() {
        workers.shutdown().await;
    }
    result
}
