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

use std::sync::Arc;

use refab_config::GrantScope;
use refab_policy::{Action, Actor, Grounds, HumanApproval, PrinterFacts, PrinterRef, StartRequest};
use refab_protocol::events::PrinterState;
use refab_protocol::{JobId, PrinterId, Sha256Hex, Timestamp};
use serde::{Deserialize, Serialize};

use crate::activity::ActorRef;
use crate::db::{Tx, ts};
use crate::error::ServiceError;
use crate::notifications::{self, EventKind, NewEvent};
use crate::principal::Principal;
use crate::state::AppState;

pub mod auto_approve;
pub(crate) mod facts;
pub mod gcode;
pub mod machine;
pub(crate) mod policy;
pub mod route;
pub(crate) mod routing;
mod runtime;
pub(crate) mod store;
#[cfg(test)]
pub(crate) mod tests;

pub use auto_approve::EndReason;
pub use runtime::{BED_CLEAR_FRESH_S, RETRY_AFTER, Runtime};

use machine::Event;
use store::{Change, JobRow};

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
    /// Whether it named its printer or asked for the best one (M2,
    /// ADR-0046).
    pub routing: Routing,
    /// The last time the router placed or moved it.
    pub routed: Option<Routed>,
    /// `printer`: a job to re-route that found no other printer.
    pub waiting_for: Option<String>,
    /// The slicer profile its G-code was made with, for a job Refab sliced.
    pub slice_profile_sha256: Option<Sha256Hex>,
}

/// Whether a job named its printer or asked for the best one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Routing {
    /// It named its printer.
    Fixed,
    /// It asked for the best printer.
    Best,
}

/// `printer: "best"`: let the router pick (ADR-0046).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Best {
    /// The only value.
    Best,
}

/// The last time the router placed or moved a job.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Routed {
    /// When.
    pub at: Timestamp,
    /// The printer it was on before, if it moved.
    pub from_printer_id: Option<PrinterId>,
    /// `picked`, or a re-route reason (`printer_removed`, `printer_disabled`,
    /// `printer_offline`, `printer_error`, `needs_person`, `not_accepting`).
    pub reason: String,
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

/// `POST /v1/jobs` and `queue_job` (jobs-api spec, "Routing (M2)"):
/// exactly one of `printer_id` and `printer: "best"` (a model file only).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueueRequest {
    /// The printer.
    #[serde(default)]
    pub printer_id: Option<PrinterId>,
    /// `best`: the router picks the printer, before slicing.
    #[serde(default)]
    pub printer: Option<Best>,
    /// An uploaded G-code or model file (`fil_…`).
    pub file_id: String,
    /// Display name; defaults to the file's name.
    #[serde(default)]
    pub name: Option<String>,
}

/// Create a job from a [`QueueRequest`]: on the printer named, or on the
/// one the router picks (`routing: best`; for a model only, before it is
/// sliced). With `best` and no printer that qualifies, nothing is made
/// (`no_printer_available`).
pub async fn queue_request(
    app: &AppState,
    who: &Principal,
    req: QueueRequest,
) -> Result<JobView, ServiceError> {
    let printer_id = match (req.printer_id, req.printer) {
        (Some(p), None) => p,
        (None, Some(Best::Best)) => {
            let file = crate::files::get_file(app, who, &req.file_id).await?;
            let p = route::pick_for_model(app, who, &file, None).await?;
            let view = queue(
                app,
                who,
                QueueJob {
                    printer_id: p,
                    file_id: req.file_id,
                    name: req.name,
                },
            )
            .await?;
            route::mark_picked(app, &view.job_id, ActorRef::from(who)).await?;
            return view_of(app, &view.job_id).await;
        }
        _ => {
            return Err(ServiceError::BadRequest(
                "give exactly one of printer_id and printer: \"best\"".into(),
            ));
        }
    };
    queue(
        app,
        who,
        QueueJob {
            printer_id,
            file_id: req.file_id,
            name: req.name,
        },
    )
    .await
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

/// The job runtime, once the hub has started.
pub(crate) fn runtime(app: &AppState) -> Option<Arc<Runtime>> {
    app.jobs.get().cloned()
}

/// Run `printer`'s queue now (no-op before the runtime starts).
pub(crate) fn wake(app: &AppState, printer: &PrinterId) {
    if let Some(rt) = runtime(app) {
        rt.wake(printer);
    }
}

fn require(who: &Principal, scope: GrantScope) -> Result<(), ServiceError> {
    if who.may(scope) {
        Ok(())
    } else {
        Err(ServiceError::Forbidden {
            code: "scope_missing",
            message: format!("the agent grant lacks the {scope:?} scope"),
        })
    }
}

fn now_s(app: &AppState) -> i64 {
    app.clock.now().unix_seconds()
}

/// A refused or person-needing decision as the caller's error.
pub(crate) fn refusal(decision: &refab_policy::Decision) -> ServiceError {
    match &decision.outcome {
        refab_policy::Outcome::NeedsHuman(r) => ServiceError::Forbidden {
            code: "needs_human",
            message: r.to_string(),
        },
        refab_policy::Outcome::Refuse(r) => ServiceError::Forbidden {
            code: r.code(),
            message: r.to_string(),
        },
        refab_policy::Outcome::Allow(_) => ServiceError::internal("an allowed decision"),
    }
}

/// Decide `action` on `printer` for `actor` now, and log it.
pub(crate) async fn decide(
    app: &AppState,
    actor: &Actor,
    printer: Option<&PrinterId>,
    ctx: Option<&facts::PrinterCtx>,
    action: &Action,
) -> Result<refab_policy::Decision, ServiceError> {
    let mut tx = app.db.read().await?;
    let install = facts::install_facts(&mut tx, app.clock.now()).await?;
    let standing_starts_24h = match ctx {
        Some(c) => auto_approve::standing_starts_24h(&mut tx, &c.printer_id, now_s(app)).await?,
        None => 0,
    };
    tx.rollback().await?;
    let printer = match (ctx, printer) {
        (Some(c), _) => PrinterRef::OnInstall(PrinterFacts {
            printer_id: &c.printer_id,
            settings: &c.settings,
            local: &c.local,
            state: &c.state,
            standing_starts_24h,
        }),
        (None, Some(p)) => PrinterRef::NotOnInstall(p),
        (None, None) => PrinterRef::NotNamed,
    };
    Ok(policy::decide_and_log(app, actor, &install, printer, action).await)
}

pub(crate) async fn ctx_of(
    app: &AppState,
    printer: &PrinterId,
) -> Result<Option<facts::PrinterCtx>, ServiceError> {
    let mut tx = app.db.read().await?;
    let ctx = facts::printer_ctx(&mut tx, printer).await;
    tx.rollback().await?;
    ctx
}

pub(crate) async fn load(app: &AppState, job: &JobId) -> Result<JobRow, ServiceError> {
    let mut tx = app.db.read().await?;
    let row = store::load(&mut tx, job).await;
    tx.rollback().await?;
    row
}

pub(crate) async fn view_of(app: &AppState, job: &JobId) -> Result<JobView, ServiceError> {
    let mut tx = app.db.read().await?;
    let row = store::load(&mut tx, job).await?;
    let view = store::view(&mut tx, &row).await?;
    tx.rollback().await?;
    Ok(view)
}

/// Hold a job that is queued while the kill switch is engaged.
pub(crate) async fn hold_if_engaged(tx: &mut Tx, job: &JobId) -> Result<(), ServiceError> {
    sqlx::query(
        "UPDATE jobs SET held = 1 WHERE job_id = ?
         AND (SELECT engaged FROM kill_switch WHERE singleton = 1) = 1",
    )
    .bind(job.as_str())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Expire the job's pending approval request, if any (it left
/// `awaiting_approval` another way).
pub(crate) async fn expire_pending(tx: &mut Tx, job: &JobId, now: i64) -> Result<(), ServiceError> {
    sqlx::query(
        "UPDATE approval_requests SET status = 'expired', decided_at = ?
         WHERE job_id = ? AND status = 'pending'",
    )
    .bind(now)
    .bind(job.as_str())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Expire the job's pending approval request with `reason` (`rerouted`).
pub(crate) async fn expire_pending_because(
    tx: &mut Tx,
    job: &JobId,
    now: i64,
    reason: &str,
) -> Result<(), ServiceError> {
    sqlx::query(
        "UPDATE approval_requests SET status = 'expired', decided_at = ?, expired_reason = ?
         WHERE job_id = ? AND status = 'pending'",
    )
    .bind(now)
    .bind(reason)
    .bind(job.as_str())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Open a new approval request for `job` as it is now, inside the caller's
/// transaction: it names the job's printer and G-code (what approving it
/// approves, ADR-0046) and whether the router chose the printer. The job's
/// `approval` is set to `code` and `message`. The caller has moved the job
/// to `awaiting_approval` and expired any earlier request. Returns the
/// request's ID and the printer's name.
pub(crate) async fn open_request_in(
    tx: &mut Tx,
    job: &JobRow,
    code: &str,
    message: &str,
    actor: &ActorRef,
    now: i64,
) -> Result<(String, Option<String>), ServiceError> {
    let id = crate::ids::new_id("apr");
    sqlx::query("UPDATE jobs SET approval_code = ?, approval_message = ? WHERE job_id = ?")
        .bind(code)
        .bind(message)
        .bind(job.job_id.as_str())
        .execute(&mut **tx)
        .await?;
    let kind = match job.requested_by_kind.as_deref() {
        Some("agent") => "agent",
        Some("person") => "person",
        _ if actor.kind == "agent" => "agent",
        _ => "person",
    };
    let id_of = job.requested_by_id.as_deref().or(actor.id.as_deref());
    let name = facts::requester_name(tx, kind, id_of).await?;
    sqlx::query(
        "INSERT INTO approval_requests (approval_request_id, job_id, reason_code, reason_message,
                                        requested_by_kind, requested_by_name, created_at,
                                        printer_id, gcode_sha256, routed)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(job.job_id.as_str())
    .bind(code)
    .bind(message)
    .bind(kind)
    .bind(&name)
    .bind(now)
    .bind(job.printer_id.as_str())
    .bind(job.gcode_sha256.as_str())
    .bind(job.routing == "best")
    .execute(&mut **tx)
    .await?;
    let printer_name: Option<(String,)> = sqlx::query_as(concat!(
        "SELECT ",
        crate::fleet::display_name_sql!(),
        " FROM printers p WHERE p.printer_id = ?"
    ))
    .bind(job.printer_id.as_str())
    .fetch_optional(&mut **tx)
    .await?;
    Ok((id, printer_name.map(|(n,)| n)))
}

/// Tell the app and the PC that `job` waits for approval request `id`.
pub(crate) async fn notify_awaiting(
    app: &AppState,
    job: &JobRow,
    id: &str,
    printer_name: Option<&str>,
    message: &str,
) {
    let on = printer_name.map_or_else(String::new, |n| format!(" on {n}"));
    notifications::notify(
        app,
        NewEvent::new(
            EventKind::JobAwaitingApproval,
            format!("Approve {}{on}?", job.name),
        )
        .detail(message)
        .job(&job.job_id, &job.printer_id)
        .approval(id),
    )
    .await;
}

/// Move a job to `awaiting_approval` with a new approval request, and tell
/// the app and the PC. Returns the request's ID.
pub(crate) async fn ask_approval(
    app: &AppState,
    job: &JobRow,
    code: &str,
    message: &str,
    actor: ActorRef,
) -> Result<String, ServiceError> {
    let now = now_s(app);
    let mut tx = app.db.write().await?;
    store::transition(
        &mut tx,
        &job.job_id,
        &Change::new(Event::AskApproval, actor.clone()),
        now,
    )
    .await?;
    expire_pending(&mut tx, &job.job_id, now).await?;
    // The request names the job as it is now (its printer may have moved).
    let current = store::load(&mut tx, &job.job_id).await?;
    let (id, printer_name) = open_request_in(&mut tx, &current, code, message, &actor, now).await?;
    tx.commit().await?;
    notify_awaiting(app, &current, &id, printer_name.as_deref(), message).await;
    Ok(id)
}

/// Create a job (`prepare`). It starts in `ready` (ready G-code) and is not
/// started until [`request_print`].
pub async fn queue(
    app: &AppState,
    who: &Principal,
    req: QueueJob,
) -> Result<JobView, ServiceError> {
    let actor = facts::actor(app, who).await?;
    let ctx = ctx_of(app, &req.printer_id).await?;
    let decision = decide(
        app,
        &actor,
        Some(&req.printer_id),
        ctx.as_ref(),
        &Action::Prepare,
    )
    .await?;
    if !decision.is_allow() {
        return Err(refusal(&decision));
    }
    if ctx.is_none() {
        return Err(ServiceError::NotFound("printer"));
    }
    let file = crate::files::get_file(app, who, &req.file_id).await?;
    let name = req.name.as_deref().unwrap_or(&file.name).trim().to_owned();
    if !(1..=255).contains(&name.chars().count()) {
        return Err(ServiceError::BadRequest(
            "name must be 1 to 255 characters".into(),
        ));
    }
    if file.kind != "gcode" {
        // A model is sliced (job-lifecycle spec, "Slicing"), with the
        // printer's loaded material and the install's default quality.
        let ctx = ctx.ok_or(ServiceError::NotFound("printer"))?;
        return crate::slicing::start_checked(
            app,
            who,
            &ctx,
            file,
            crate::slicing::Source::File,
            Some(name),
            None,
            None,
        )
        .await;
    }
    let (_, bytes) = crate::files::content(app, who, &req.file_id).await?;
    let gcode = gcode::read(&bytes);
    let sha = Sha256Hex::parse(&file.sha256).map_err(ServiceError::internal)?;
    let job_id = JobId::parse(&crate::ids::new_id("job")).map_err(ServiceError::internal)?;
    let by = ActorRef::from(who);
    let now = now_s(app);
    let mut tx = app.db.write().await?;
    insert_draft(
        &mut tx,
        &job_id,
        &req.printer_id,
        &file.file_id,
        &name,
        &sha,
        &gcode,
        &by,
        now,
    )
    .await?;
    store::transition(
        &mut tx,
        &job_id,
        &Change::new(Event::Prepared, by.clone()),
        now,
    )
    .await?;
    hold_if_engaged(&mut tx, &job_id).await?;
    tx.commit().await?;
    view_of(app, &job_id).await
}

// --- The slicing hand-off (job-lifecycle spec, "Slicing"; P1-10) -------------

/// Insert a new job in `draft` for `file_id`, with its creation transition,
/// inside the caller's transaction. Ready G-code and models both start here.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn insert_draft(
    tx: &mut Tx,
    job_id: &JobId,
    printer: &PrinterId,
    file_id: &str,
    name: &str,
    sha: &Sha256Hex,
    facts: &gcode::GcodeFacts,
    by: &ActorRef,
    now: i64,
) -> Result<(), ServiceError> {
    sqlx::query(
        "INSERT INTO jobs (job_id, printer_id, file_id, name, state, gcode_sha256, facts,
                           queued_by_kind, queued_by_id, created_at, updated_at)
         VALUES (?, ?, ?, ?, 'draft', ?, ?, ?, ?, ?, ?)",
    )
    .bind(job_id.as_str())
    .bind(printer.as_str())
    .bind(file_id)
    .bind(name)
    .bind(sha.as_str())
    .bind(serde_json::to_string(facts).map_err(ServiceError::internal)?)
    .bind(by.kind)
    .bind(by.id.as_deref())
    .bind(now)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO job_transitions (job_id, from_state, to_state, event, actor_kind, actor_id, at)
         VALUES (?, NULL, 'draft', 'create', ?, ?, ?)",
    )
    .bind(job_id.as_str())
    .bind(by.kind)
    .bind(by.id.as_deref())
    .bind(now)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// `draft` -> `slicing`, inside the caller's transaction.
pub(crate) async fn start_slicing_in(
    tx: &mut Tx,
    job: &JobId,
    by: ActorRef,
    now: i64,
) -> Result<(), ServiceError> {
    store::transition(tx, job, &Change::new(Event::StartSlicing, by), now).await?;
    Ok(())
}

/// Slicing made `file_id` (G-code with hash `sha` and `facts`): the job
/// prints it from now on and moves to `ready`, by the system. `false`, and
/// nothing changed, if the job is no longer `slicing` (it was cancelled).
pub(crate) async fn sliced_in(
    tx: &mut Tx,
    job: &JobId,
    file_id: &str,
    sha: &Sha256Hex,
    facts: &gcode::GcodeFacts,
    now: i64,
) -> Result<bool, ServiceError> {
    if store::load(tx, job).await?.state != JobState::Slicing {
        return Ok(false);
    }
    sqlx::query("UPDATE jobs SET file_id = ?, gcode_sha256 = ?, facts = ? WHERE job_id = ?")
        .bind(file_id)
        .bind(sha.as_str())
        .bind(serde_json::to_string(facts).map_err(ServiceError::internal)?)
        .bind(job.as_str())
        .execute(&mut **tx)
        .await?;
    store::transition(
        tx,
        job,
        &Change::new(Event::Prepared, ActorRef::system()),
        now,
    )
    .await?;
    hold_if_engaged(tx, job).await?;
    Ok(true)
}

/// Slicing failed: the job moves to `failed` with `reason`, by the system.
/// `false`, and nothing changed, if the job is no longer `slicing`.
pub(crate) async fn slice_failed_in(
    tx: &mut Tx,
    job: &JobId,
    reason: &str,
    now: i64,
) -> Result<bool, ServiceError> {
    if store::load(tx, job).await?.state != JobState::Slicing {
        return Ok(false);
    }
    store::transition(
        tx,
        job,
        &Change::new(Event::SliceFailed, ActorRef::system()).reason(reason),
        now,
    )
    .await?;
    Ok(true)
}

/// Ask to start a job (`print`). Returns the job in `awaiting_approval`
/// (with [`JobView::approval`] saying why), `queued`, or a later state if it
/// started at once, per the printer's policy.
pub async fn request_print(
    app: &AppState,
    who: &Principal,
    job: &JobId,
) -> Result<JobView, ServiceError> {
    request_print_with(app, who, job, None).await
}

/// [`request_print`], with `printer: "best"` (ADR-0046): a `ready` job Refab
/// sliced may first move to a printer with the same slicing profile and
/// fewer jobs ahead, and is marked `routing: best`; the policy then decides
/// for the printer it is on.
pub async fn request_print_with(
    app: &AppState,
    who: &Principal,
    job: &JobId,
    best: Option<Best>,
) -> Result<JobView, ServiceError> {
    if best.is_some() {
        route::best_at_request(app, who, job).await?;
    }
    let row = load(app, job).await?;
    let actor = facts::actor(app, who).await?;
    let ctx = ctx_of(app, &row.printer_id).await?;
    let action = Action::Start(StartRequest {
        job: runtime::job_facts(&row),
        human_approval: None,
    });
    let decision = decide(app, &actor, Some(&row.printer_id), ctx.as_ref(), &action).await?;
    if decision.is_refuse() {
        return Err(refusal(&decision));
    }
    if row.state != JobState::Ready {
        return Err(ServiceError::Conflict {
            code: "job_not_ready",
            message: format!("the job is {}, not ready", machine::state_name(row.state)),
        });
    }
    let by = ActorRef::from(who);
    let now = now_s(app);
    let mut tx = app.db.write().await?;
    sqlx::query("UPDATE jobs SET requested_by_kind = ?, requested_by_id = ? WHERE job_id = ?")
        .bind(by.kind)
        .bind(by.id.as_deref())
        .bind(job.as_str())
        .execute(&mut *tx)
        .await?;
    let ask = match decision.outcome {
        refab_policy::Outcome::Allow(Grounds::Person { by_user, at, .. }) => {
            sqlx::query(
                "UPDATE jobs SET approved_by_user = ?, approved_by_id = ?, approved_at = ?,
                        approval_code = NULL, approval_message = NULL,
                        approved_printer_id = printer_id, approved_gcode_sha256 = gcode_sha256
                 WHERE job_id = ?",
            )
            .bind(by_user.as_str())
            .bind(by.id.as_deref())
            .bind(ts(at))
            .bind(job.as_str())
            .execute(&mut *tx)
            .await?;
            store::transition(&mut tx, job, &Change::new(Event::Approve, by.clone()), now).await?;
            hold_if_engaged(&mut tx, job).await?;
            None
        }
        refab_policy::Outcome::NeedsHuman(r) => Some((r.code(), r.to_string())),
        // A standing approval (ADR-0047): queued with no approval request
        // and no person's approval on it; the policy is checked again, and
        // the standing token minted, when it is next on an idle printer.
        refab_policy::Outcome::Allow(Grounds::Standing { .. }) => {
            sqlx::query(
                "UPDATE jobs SET approved_by_user = NULL, approved_by_id = NULL, approved_at = NULL,
                        approval_code = NULL, approval_message = NULL,
                        approved_printer_id = printer_id, approved_gcode_sha256 = gcode_sha256
                 WHERE job_id = ?",
            )
            .bind(job.as_str())
            .execute(&mut *tx)
            .await?;
            store::transition(&mut tx, job, &Change::new(Event::Approve, by.clone()), now).await?;
            hold_if_engaged(&mut tx, job).await?;
            None
        }
        refab_policy::Outcome::Allow(_) => Some((
            "approval_required",
            "a person approves this print".to_owned(),
        )),
        refab_policy::Outcome::Refuse(_) => None,
    };
    tx.commit().await?;
    match ask {
        Some((code, message)) => {
            let row = load(app, job).await?;
            ask_approval(app, &row, code, &message, by).await?;
        }
        None => wake(app, &row.printer_id),
    }
    view_of(app, job).await
}

/// One job (`view`).
pub async fn get(app: &AppState, who: &Principal, job: &JobId) -> Result<JobView, ServiceError> {
    require(who, GrantScope::View)?;
    let view = view_of(app, job).await?;
    if view.state == JobState::Slicing {
        crate::slicing::ensure_running(app, job);
    }
    Ok(view)
}

/// Jobs, newest first (`view`).
pub async fn list(
    app: &AppState,
    who: &Principal,
    filter: ListJobs,
) -> Result<Vec<JobView>, ServiceError> {
    require(who, GrantScope::View)?;
    let limit = filter.limit.unwrap_or(50).clamp(1, 200);
    let mut tx = app.db.read().await?;
    let rows = store::list(
        &mut tx,
        filter.printer_id.as_ref(),
        filter.active_only,
        limit,
    )
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        out.push(store::view(&mut tx, row).await?);
    }
    tx.rollback().await?;
    for view in &out {
        if view.state == JobState::Slicing {
            crate::slicing::ensure_running(app, &view.job_id);
        }
    }
    Ok(out)
}

/// Cancel a job from any active state (`control` for an agent; any person).
pub async fn cancel(app: &AppState, who: &Principal, job: &JobId) -> Result<JobView, ServiceError> {
    let row = load(app, job).await?;
    let actor = facts::actor(app, who).await?;
    let ctx = ctx_of(app, &row.printer_id).await?;
    // A person may always cancel (the stop direction), even on a printer
    // that was removed; anyone else goes through the policy.
    let person_on_removed = ctx.is_none() && matches!(who, Principal::Person(_));
    if !person_on_removed {
        let decision = decide(
            app,
            &actor,
            Some(&row.printer_id),
            ctx.as_ref(),
            &Action::Cancel,
        )
        .await?;
        if !decision.is_allow() {
            return Err(refusal(&decision));
        }
    }
    if row.state.is_final() {
        return Err(ServiceError::Conflict {
            code: "job_final",
            message: format!("the job is already {}", machine::state_name(row.state)),
        });
    }
    let reason = match who {
        Principal::Person(_) => "cancelled by a person",
        Principal::Agent(_) => "cancelled by an agent",
    };
    cancel_row(app, &row, ctx.as_ref(), ActorRef::from(who), reason).await?;
    view_of(app, job).await
}

/// Cancel one job: the transition, its pending approval request expired,
/// `job.cancel` to the bridge if the job reached it, and the event.
pub(crate) async fn cancel_row(
    app: &AppState,
    row: &JobRow,
    ctx: Option<&facts::PrinterCtx>,
    by: ActorRef,
    reason: &str,
) -> Result<(), ServiceError> {
    let now = now_s(app);
    let mut tx = app.db.write().await?;
    let from = cancel_in(&mut tx, &row.job_id, by, reason, now).await?;
    tx.commit().await?;
    after_cancel(app, row, from, ctx, reason).await;
    Ok(())
}

/// The stored half of a cancel, inside the caller's transaction: the
/// transition and the pending approval request expired. Returns the state
/// it left.
pub(crate) async fn cancel_in(
    tx: &mut Tx,
    job: &JobId,
    by: ActorRef,
    reason: &str,
    now: i64,
) -> Result<JobState, ServiceError> {
    let (from, _) =
        store::transition(tx, job, &Change::new(Event::Cancel, by).reason(reason), now).await?;
    expire_pending(tx, job, now).await?;
    Ok(from)
}

/// The rest of a cancel, once stored: `job.cancel` to the bridge if the job
/// reached it, the event, and the printer's queue run.
pub(crate) async fn after_cancel(
    app: &AppState,
    row: &JobRow,
    from: JobState,
    ctx: Option<&facts::PrinterCtx>,
    reason: &str,
) {
    if from == JobState::Slicing {
        crate::slicing::stop(app, &row.job_id);
    }
    if machine::on_printer(from)
        && let (Some(ctx), Some(rt)) = (ctx, runtime(app))
    {
        rt.send_cancel(ctx, &row.job_id).await;
    }
    // A print cancelled after it started ends auto-approve on its printer:
    // the bed may hold a part (ADR-0047).
    if runtime::started(from)
        && let Err(e) = auto_approve::end(app, &row.printer_id, EndReason::JobCancelled).await
    {
        tracing::error!(printer_id = %row.printer_id, error = %e, "cannot turn auto-approve off");
    }
    notifications::notify(
        app,
        NewEvent::new(
            EventKind::JobCancelled,
            format!("{} was cancelled", row.name),
        )
        .detail(reason)
        .job(&row.job_id, &row.printer_id),
    )
    .await;
    wake(app, &row.printer_id);
}

/// Pause a printing job (Control class, the stop direction: `control` for
/// an agent; any person). Sends `job.pause` once (jobs-api spec, "Pause");
/// a repeat while that command is still open sends nothing more. The job
/// moves to `paused` when the bridge reports the printer paused.
pub async fn pause(app: &AppState, who: &Principal, job: &JobId) -> Result<JobView, ServiceError> {
    let row = load(app, job).await?;
    let actor = facts::actor(app, who).await?;
    let ctx = ctx_of(app, &row.printer_id).await?;
    let decision = decide(
        app,
        &actor,
        Some(&row.printer_id),
        ctx.as_ref(),
        &Action::Pause,
    )
    .await?;
    if !decision.is_allow() {
        return Err(refusal(&decision));
    }
    if row.state != JobState::Printing {
        return Err(ServiceError::Conflict {
            code: "job_not_printing",
            message: format!(
                "the job is {}, not printing",
                machine::state_name(row.state)
            ),
        });
    }
    let (Some(ctx), Some(rt)) = (ctx, runtime(app)) else {
        return Err(ServiceError::Unavailable(
            "the printer is not reachable".into(),
        ));
    };
    if ctx.state != PrinterState::Printing {
        return Err(ServiceError::Conflict {
            code: "printer_not_printing",
            message: "the printer does not report printing".into(),
        });
    }
    rt.send_pause(&ctx, &row, ActorRef::from(who)).await?;
    view_of(app, job).await
}

/// Resume a paused job. After a fault pause only a person may (in every
/// approval mode), and the server sends a `human` approval token with
/// `job.resume` (gate rule 8); an agent is answered `needs_human`. After a
/// plain pause, `control` is enough and no token is sent.
pub async fn resume(app: &AppState, who: &Principal, job: &JobId) -> Result<JobView, ServiceError> {
    let row = load(app, job).await?;
    let actor = facts::actor(app, who).await?;
    let ctx = ctx_of(app, &row.printer_id).await?;
    let decision = decide(
        app,
        &actor,
        Some(&row.printer_id),
        ctx.as_ref(),
        &Action::Resume {
            human_approval: None,
        },
    )
    .await?;
    let human = match decision.grounds() {
        Some(Grounds::Person { by_user, at, .. }) => Some(HumanApproval {
            by_user: by_user.clone(),
            at: *at,
        }),
        Some(_) => None,
        None => return Err(refusal(&decision)),
    };
    if row.state != JobState::Paused {
        return Err(ServiceError::Conflict {
            code: "job_not_paused",
            message: format!("the job is {}, not paused", machine::state_name(row.state)),
        });
    }
    let (Some(ctx), Some(rt)) = (ctx, runtime(app)) else {
        return Err(ServiceError::Unavailable(
            "the printer is not reachable".into(),
        ));
    };
    if !matches!(ctx.state, PrinterState::Paused { .. }) {
        return Err(ServiceError::Conflict {
            code: "printer_not_paused",
            message: "the printer does not report a pause".into(),
        });
    }
    rt.send_resume(&ctx, &row, human).await?;
    view_of(app, job).await
}

/// A job as the app shows it: the view, its printer's name and its open
/// approval request (jobs-api spec, "Job").
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct JobRecord {
    /// The job.
    #[serde(flatten)]
    pub job: JobView,
    /// The printer's name.
    pub printer_name: Option<String>,
    /// The pending approval request, while `awaiting_approval`.
    pub approval_request_id: Option<String>,
    /// M2: the name of the printer it was moved from (`Moved from …`), if
    /// the router moved it and that printer still exists.
    pub routed_from_name: Option<String>,
}

/// The app's record of a job view.
pub async fn record(app: &AppState, job: JobView) -> Result<JobRecord, ServiceError> {
    let mut tx = app.db.read().await?;
    let printer: Option<(String,)> = sqlx::query_as(concat!(
        "SELECT ",
        crate::fleet::display_name_sql!(),
        " FROM printers p WHERE p.printer_id = ?"
    ))
    .bind(job.printer_id.as_str())
    .fetch_optional(&mut *tx)
    .await?;
    let from = job.routed.as_ref().and_then(|r| r.from_printer_id.as_ref());
    let from_name: Option<(String,)> = match from {
        Some(from) => {
            sqlx::query_as(concat!(
                "SELECT ",
                crate::fleet::display_name_sql!(),
                " FROM printers p WHERE p.printer_id = ?"
            ))
            .bind(from.as_str())
            .fetch_optional(&mut *tx)
            .await?
        }
        None => None,
    };
    let apr: Option<(String,)> = sqlx::query_as(
        "SELECT approval_request_id FROM approval_requests WHERE job_id = ? AND status = 'pending'",
    )
    .bind(job.job_id.as_str())
    .fetch_optional(&mut *tx)
    .await?;
    tx.rollback().await?;
    Ok(JobRecord {
        job,
        printer_name: printer.map(|(n,)| n),
        approval_request_id: apr.map(|(a,)| a),
        routed_from_name: from_name.map(|(n,)| n),
    })
}
