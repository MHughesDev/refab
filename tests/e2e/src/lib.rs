//! End-to-end tests of the M1 slice (work package M1-12; roadmap "M1 —
//! Vertical slice: phone → PC → Ender 3 (USB)"; architecture "4. Key
//! flows"). Test only: never shipped, bundled or depended on.
//!
//! This library is the harness; the tests are in `tests/slice.rs`. One
//! [`world::World`] is one install on the control PC, all of it real and in
//! this process except the printer and the model:
//! - the server (`refab-api`): the same [`refab_api::listen`] process code
//!   the tray starts, with SQLite in a temporary data folder, the Device Hub,
//!   the job runtime, the Assistant and the supervision channel to a
//!   scripted tray ([`server`]);
//! - the bridge core (`refab-bridge-core`) with its link and gate, paired
//!   with that server over loopback exactly as the tray pairs it, driving the
//!   fake Marlin serial device (`refab_driver_marlin_usb::sim`) through the
//!   real `marlin_usb` driver ([`bridge`]);
//! - a loopback proxy between the two, so a test can cut the connection or
//!   watch, hold and repeat hub frames ([`proxy`]);
//! - a phone: HTTPS to the local-network listener with the certificate
//!   pinned from the pairing QR code, its `rfp.` credential and the app
//!   socket ([`phone`]);
//! - the Assistant's model: a scripted [`model::ScriptedModel`]; no test
//!   calls any model API.
//!
//! The P1 tests (`tests/photos_cad.rs`, P1-12) add the PC's workers to
//! this install: the worker host and design service on the real Python
//! workers, a fake engine pack, the fake slicer and an agent on `/v1/mcp`
//! ([`p1`]).
//!
//! The M2 tests (`tests/m2.rs`, M2-07) add network printers to the same
//! bridge: a fake Moonraker and a fake OctoPrint at private addresses,
//! driven by the real `moonraker` and `octoprint` drivers ([`net`]).
//!
//! The local-network listener is bound on 127.0.0.1 through the
//! `test-support` seam `listen::run_with_unchecked_lan` (a CI machine has no
//! known private address); `e2e_no_public_listener` runs the unmodified
//! `listen::run` to check the address rules themselves.

pub mod bridge;
pub mod gcode;
pub mod listeners;
pub mod logs;
pub mod model;
pub mod net;
pub mod p1;
pub mod phone;
pub mod proxy;
pub mod server;
pub mod world;

use std::future::Future;
use std::time::Duration;

/// Wait until `check` gives `Some`, polling every 20 ms, for at most
/// `limit`; panics naming `what` otherwise.
pub async fn wait_for<T, F, Fut>(what: &str, limit: Duration, mut check: F) -> T
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Option<T>>,
{
    let deadline = tokio::time::Instant::now() + limit;
    loop {
        if let Some(v) = check().await {
            return v;
        }
        if tokio::time::Instant::now() >= deadline {
            panic!("timed out after {limit:?} waiting for {what}");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A free TCP port on 127.0.0.1, bound and released at once. Never the same
/// port twice in one test run, and always below the operating systems'
/// ephemeral ranges (Linux from 32768, Windows from 49152), so neither
/// another test nor an outgoing connection's local port can take it
/// between this check and the server binding it.
pub fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    // Start somewhere different in each process, so test binaries running
    // at the same time do not walk the same ports.
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let _ = NEXT.compare_exchange(
        0,
        20_000 + (std::process::id() % 400) as u16 * 20,
        Ordering::SeqCst,
        Ordering::SeqCst,
    );
    loop {
        let port = NEXT.fetch_add(1, Ordering::SeqCst);
        assert!(
            port < 32_000,
            "no free test port left below the ephemeral range"
        );
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

/// A folder removed when dropped.
pub struct TempDir(pub std::path::PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("refab-e2e-{tag}-{}", random_hex(8)));
        std::fs::create_dir_all(&dir).expect("temp dir");
        TempDir(dir)
    }

    pub fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A random lower-case hex string of `bytes` bytes, from the OS (secrets
/// are made per test; nothing secret is committed).
pub fn random_hex(bytes: usize) -> String {
    use sha2::Digest;
    // The OS clock and process ID are not a CSPRNG, but these are test
    // values; uniqueness per test is what matters.
    let mut h = sha2::Sha256::new();
    h.update(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            .to_le_bytes(),
    );
    h.update(std::process::id().to_le_bytes());
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    h.update(
        N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            .to_le_bytes(),
    );
    let digest = h.finalize();
    let mut out = String::new();
    while out.len() < bytes * 2 {
        for b in digest.iter() {
            out.push_str(&format!("{b:02x}"));
        }
    }
    out.truncate(bytes * 2);
    out
}
