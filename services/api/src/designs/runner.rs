//! What the design service needs of the worker host (P1-04): ask for a
//! run, wait for its end, cancel a design's runs, follow progress, read the
//! compute status. [`HostRunner`] is the real host; the tests put a fake
//! worker host behind the same trait.

use std::sync::Arc;

use async_trait::async_trait;
use refab_protocol::worker::{CancelReason, RunId};
use tokio::sync::broadcast;

use crate::workers::engine_need::Adding;
use crate::workers::{ComputeStatus, RunEvent, RunOutcome, RunRequest, SubmitError, WorkerHost};

/// The worker host as the design service uses it.
#[async_trait]
pub trait Runner: Send + Sync {
    /// Queue a run (or join or reuse one with the same input hash).
    async fn submit(&self, request: RunRequest) -> Result<RunId, SubmitError>;
    /// Wait for a run to end; `None` for a run the host does not know.
    async fn wait(&self, run_id: &RunId) -> Option<RunOutcome>;
    /// Cancel every queued and running run of a design. Returns how many.
    fn cancel_design(&self, design_id: &str) -> usize;
    /// Follow every run's states, progress and ends.
    fn subscribe(&self) -> broadcast::Receiver<RunEvent>;
    /// The PC's compute status.
    fn compute_status(&self) -> ComputeStatus;
    /// A scan or a design from photos needs the engine pack, which is not
    /// installed (W-11): mark it wanted for the tray. Returns the
    /// download's progress, if it runs.
    fn want_engine(&self) -> Option<Adding>;
}

/// The real worker host.
pub struct HostRunner(pub Arc<WorkerHost>);

#[async_trait]
impl Runner for HostRunner {
    async fn submit(&self, request: RunRequest) -> Result<RunId, SubmitError> {
        self.0.submit(request).await
    }

    async fn wait(&self, run_id: &RunId) -> Option<RunOutcome> {
        self.0.wait(run_id).await
    }

    fn cancel_design(&self, design_id: &str) -> usize {
        self.0.cancel_design(design_id, CancelReason::Person)
    }

    fn subscribe(&self) -> broadcast::Receiver<RunEvent> {
        self.0.subscribe()
    }

    fn compute_status(&self) -> ComputeStatus {
        self.0.compute_status()
    }

    fn want_engine(&self) -> Option<Adding> {
        self.0.want_engine()
    }
}
