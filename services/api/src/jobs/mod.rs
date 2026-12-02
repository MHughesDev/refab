//! Print jobs (job-lifecycle spec, "Print job states"): the public service
//! API that the HTTP routes and the tool layer call.
//!
//! **Interface first.** The orchestrator fixed these types and signatures so
//! work packages M1-10 (which owns this module and fills in the bodies),
//! M1-13 (the tool layer) and M1-14 (the Assistant) can be built at the same
//! time. M1-10 may add to this API; changing or removing anything here needs
//! the orchestrator. Until M1-10 lands, every function answers
//! [`not_built`]: nothing is queued and nothing is sent to a printer.
//!
//! Every function takes the caller as a [`Principal`] and enforces the
//! server policy (layer 1) itself; callers add no checks of their own and
//! hold no business logic (ADR-0012, ADR-0021). Approve, deny, bed-clear,
//! fault resume and the kill switch are human-only and are not part of
//! this agent-facing API.

use refab_protocol::{JobId, PrinterId, Timestamp};
use serde::{Deserialize, Serialize};

use crate::activity::ActorRef;
use crate::error::ServiceError;
use crate::principal::Principal;
use crate::state::AppState;

pub mod gcode;
pub mod machine;
mod runtime;

pub use runtime::Runtime;

/// A print job's state (job-lifecycle spec). Serialized in snake_case,
/// exactly as the spec names the states.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    /// Created, not yet prepared.
    Draft,
    /// Being sliced (skipped for ready G-code).
    Slicing,
    /// Ready to be asked for.
    Ready,
    /// Waiting for a person (or an auto-approve rule) to approve.
    AwaitingApproval,
    /// Approved; waiting for the printer to be free.
    Queued,
    /// `job.prepare` sent: the bridge is fetching and checking the file.
    Delivering,
    /// Waiting for a person to confirm the bed is clear.
    AwaitingBedClear,
    /// Token minted, `job.start` sent, waiting for the ack.
    Starting,
    /// Printing.
    Printing,
    /// Paused; see [`JobView::pause_reason`].
    Paused,
    /// Finished.
    Completed,
    /// Failed; see [`JobView::reason`].
    Failed,
    /// Cancelled by a person, an agent or the kill switch.
    Cancelled,
    /// The start command expired without an ack; never retried.
    NotDelivered,
}

impl JobState {
    /// Completed, failed, cancelled or not delivered.
    pub fn is_final(self) -> bool {
        matches!(
            self,
            JobState::Completed | JobState::Failed | JobState::Cancelled | JobState::NotDelivered
        )
    }
}

/// Why the job needs (or needed) a person's approval: which policy rule
/// asked, in words for people, e.g. "PETG needs an 80 °C bed, over the
/// 70 °C auto-approve limit".
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ApprovalNeed {
    /// The policy's reason code (refab-policy).
    pub code: String,
    /// For people.
    pub message: String,
}

/// A job as every caller sees it. Every job on this install is visible to
/// every holder of `view`, with who queued it (mcp-tools spec, Behavior).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct JobView {
    /// The job.
    pub job_id: JobId,
    /// Its printer.
    pub printer_id: PrinterId,
    /// The file it prints (`fil_…`).
    pub file_id: String,
    /// Display name (the file's name unless given).
    pub name: String,
    /// Current state.
    pub state: JobState,
    /// For `paused`: `user`, `agent`, `command` or `fault:<kind>`.
    pub pause_reason: Option<String>,
    /// For `failed`, `cancelled`, `not_delivered`, or a refusal: why, for
    /// people.
    pub reason: Option<String>,
    /// Held by the kill switch until a person releases the queue.
    pub held: bool,
    /// Position among this printer's queued jobs, 1 = next; none when not
    /// queued.
    pub queue_position: Option<u32>,
    /// The approval it needs on its printer, if any.
    pub approval: Option<ApprovalNeed>,
    /// Who queued it.
    pub queued_by: ActorRef,
    /// When it was created.
    pub created_at: Timestamp,
    /// When it last changed state.
    pub updated_at: Timestamp,
}

/// `queue_job`: create a job for an uploaded file on a printer.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueJob {
    /// The printer.
    pub printer_id: PrinterId,
    /// An uploaded G-code file (`fil_…`).
    pub file_id: String,
    /// Display name; defaults to the file's name.
    #[serde(default)]
    pub name: Option<String>,
}

/// `list_jobs` filter.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListJobs {
    /// Only this printer's jobs.
    #[serde(default)]
    pub printer_id: Option<PrinterId>,
    /// Only jobs not in a final state.
    #[serde(default)]
    pub active_only: bool,
    /// At most this many, newest first (default 50, at most 200).
    #[serde(default)]
    pub limit: Option<u32>,
}

/// The error every function returns until M1-10 lands.
pub fn not_built() -> ServiceError {
    ServiceError::Unavailable("print jobs are not available yet (work package M1-10)".into())
}

/// Create a job (`prepare`). It starts in `ready` (ready G-code) and is not
/// started until [`request_print`].
pub async fn queue(
    app: &AppState,
    who: &Principal,
    req: QueueJob,
) -> Result<JobView, ServiceError> {
    let _ = (app, who, req);
    Err(not_built())
}

/// Ask to start a job (`print`). Returns the job in `awaiting_approval`
/// (with [`JobView::approval`] saying why), `queued`, or a later state if it
/// started at once, per the printer's policy.
pub async fn request_print(
    app: &AppState,
    who: &Principal,
    job: &JobId,
) -> Result<JobView, ServiceError> {
    let _ = (app, who, job);
    Err(not_built())
}

/// One job (`view`).
pub async fn get(app: &AppState, who: &Principal, job: &JobId) -> Result<JobView, ServiceError> {
    let _ = (app, who, job);
    Err(not_built())
}

/// Jobs, newest first (`view`).
pub async fn list(
    app: &AppState,
    who: &Principal,
    filter: ListJobs,
) -> Result<Vec<JobView>, ServiceError> {
    let _ = (app, who, filter);
    Err(not_built())
}

/// Cancel a job from any active state (`control` for an agent; any person).
pub async fn cancel(app: &AppState, who: &Principal, job: &JobId) -> Result<JobView, ServiceError> {
    let _ = (app, who, job);
    Err(not_built())
}
