//! The worker host (P1-04; `docs/specs/worker-protocol.md`,
//! `docs/specs/photos-to-cad.md` "Compute tiers"; ADR-0031, ADR-0032): the
//! server's side of the Python workers of Photos → CAD.
//!
//! - [`tier`], [`detect`]: the PC's graphics adapters (DXGI and NVML on
//!   Windows) to the detected tier; a person's pin is a ceiling. Detection
//!   runs in the background with a 5 s limit and never stops the server.
//! - [`engine`]: the optional engine pack's manifest; [`engine_gate`]: the
//!   tray's hold while it adds, updates or removes the pack (P1-26), never
//!   while a scan runs.
//! - [`firewall`]: the workers' outbound block rules in Windows Firewall,
//!   checked before every run, and `refab-api firewall …` that the
//!   installer runs to add and remove them (P1-22).
//! - [`host`]: runs, queued in their lane, retried by the table, reused by
//!   input hash, recorded in SQLite; outputs checked and stored as files.
//! - [`attempt`]: one worker process, contained (a Windows job object;
//!   a process group on Linux for CI) with its time, memory and disk
//!   limits, spoken to over its pipes.
//! - [`http`]: `GET /v1/compute`, `PUT /v1/compute/pin` and
//!   `POST /v1/compute/detect` for the tray and the app, and the tray's own
//!   `POST /v1/compute/engine/hold` and `/reload`, served in
//!   `http::router` with the host from `AppState::workers`.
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
pub mod engine_gate;
pub mod engine_need;
pub mod firewall;
#[cfg(windows)]
mod firewall_windows;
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

#[cfg(all(test, unix))]
mod engine_tests;

pub use compute::ComputeStatus;
pub use host::{
    HostConfig, InputFile, InputFiles, RunEvent, RunOutcome, RunRequest, RunState, StoredOutput,
    SubmitError, WorkerCommand, WorkerHost,
};
