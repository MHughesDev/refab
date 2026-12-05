//! Shared helpers: the fake server binary and fast supervisor timings.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use refab_bridge::supervisor::{BusyProbe, ServerConfig, ServerSession, Supervisor, Timing};

/// How long a test waits for anything.
pub const WAIT: Duration = Duration::from_secs(20);

/// The test-only stand-in for `refab-api` (`src/bin/fake_api.rs`).
pub fn fake_server() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_refab-fake-api"))
}

/// The fake on 127.0.0.1, a free port, data in `dir`.
pub fn config(dir: &Path) -> ServerConfig {
    let mut config = ServerConfig::new(fake_server(), dir);
    config.listen_addr = SocketAddr::from(([127, 0, 0, 1], 0));
    config
}

/// Timings for tests: quick health checks and short backoff.
pub fn fast() -> Timing {
    Timing {
        ready_timeout: Duration::from_secs(15),
        health_interval: Duration::from_millis(200),
        health_timeout: Duration::from_millis(800),
        health_failures: 2,
        backoff_min: Duration::from_millis(50),
        backoff_max: Duration::from_millis(200),
        stable_after: Duration::from_secs(60),
        stop_grace: Duration::from_secs(5),
        busy_poll: Duration::from_millis(50),
        request_timeout: Duration::from_secs(5),
    }
}

/// Never printing.
pub fn idle() -> Arc<dyn BusyProbe> {
    Arc::new(|| false)
}

/// The fake's start log: `start exe=… lan=…`, `paired`, `shutdown`.
pub fn log(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("fake-starts.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The starts only.
pub fn starts(dir: &Path) -> Vec<String> {
    log(dir)
        .into_iter()
        .filter(|l| l.starts_with("start "))
        .collect()
}

/// Wait until the server runs with a generation of at least `generation`.
pub async fn generation(sup: &Supervisor, generation: u64) -> Arc<ServerSession> {
    let mut rx = sup.sessions();
    let found = tokio::time::timeout(
        WAIT,
        rx.wait_for(|s| s.as_ref().is_some_and(|s| s.generation >= generation)),
    )
    .await
    .unwrap_or_else(|_| panic!("no run {generation} of the server"))
    .unwrap()
    .clone();
    found.unwrap()
}

/// Ask the fake to do something over HTTP (`/fake/crash`, `/fake/hang`).
pub async fn poke(addr: SocketAddr, path: &str) {
    raw::post(addr, path).await;
}

mod raw {
    use std::net::SocketAddr;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    /// A bare `POST`; the answer (if any) is ignored.
    pub async fn post(addr: SocketAddr, path: &str) {
        if let Ok(mut s) = TcpStream::connect(addr).await {
            let req = format!("POST {path} HTTP/1.1\r\nHost: x\r\nContent-Length: 0\r\n\r\n");
            let _ = s.write_all(req.as_bytes()).await;
            let mut buf = Vec::new();
            let _ = tokio::time::timeout(
                std::time::Duration::from_millis(500),
                s.read_to_end(&mut buf),
            )
            .await;
        }
    }
}
