//! The worker host (P1-04; `docs/specs/worker-protocol.md`,
//! `docs/specs/photos-to-cad.md` "Compute tiers"; ADR-0031, ADR-0032): the
//! server's side of the Python workers of Photos → CAD.
//!
//! - [`tier`], [`detect`]: the PC's graphics adapters (DXGI and NVML on
//!   Windows) to the detected tier; a person's pin is a ceiling. Detection
//!   runs in the background with a 5 s limit and never stops the server.
//! - [`engine`]: the optional engine pack's manifest.
//! - [`host`]: runs, queued in their lane, retried by the table, reused by
//!   input hash, recorded in SQLite; outputs checked and stored as files.
//! - [`attempt`]: one worker process, contained (a Windows job object;
//!   a process group on Linux for CI) with its time, memory and disk
//!   limits, spoken to over its pipes.
//! - [`http`]: `GET /v1/compute`, `PUT /v1/compute/pin` and
//!   `POST /v1/compute/detect` for the tray and the app.
//!
//! Nothing a worker is given is a secret: its environment is built from
//! nothing, its inputs are copied into its own run folder, and it never
//! sees the files store, the database or `secrets\`.

pub mod attempt;
pub mod compute;
pub mod detect;
#[cfg(windows)]
mod detect_windows;
pub mod engine;
pub mod host;
pub mod http;
pub mod limits;
#[cfg(unix)]
mod sys_unix;
#[cfg(windows)]
mod sys_windows;
pub mod tier;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

pub use compute::ComputeStatus;
pub use host::{
    HostConfig, InputFile, InputFiles, RunEvent, RunOutcome, RunRequest, RunState, StoredOutput,
    SubmitError, WorkerCommand, WorkerHost,
};

/// The running hosts by install ID. `AppState` does not carry the host (its
/// fields belong to other packages), so the compute routes find it here;
/// a server process has one, kept for its lifetime.
fn registry() -> &'static Mutex<HashMap<String, Arc<WorkerHost>>> {
    static HOSTS: OnceLock<Mutex<HashMap<String, Arc<WorkerHost>>>> = OnceLock::new();
    HOSTS.get_or_init(Default::default)
}

/// Make `host` the worker host of the install `install_id`.
pub fn register(install_id: &str, host: &Arc<WorkerHost>) {
    registry()
        .lock()
        .expect("worker host registry")
        .insert(install_id.to_owned(), host.clone());
}

/// The worker host of the install `install_id`, if one runs.
pub fn registered(install_id: &str) -> Option<Arc<WorkerHost>> {
    registry()
        .lock()
        .expect("worker host registry")
        .get(install_id)
        .cloned()
}
