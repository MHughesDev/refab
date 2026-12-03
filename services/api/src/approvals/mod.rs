//! Approval requests and the human-only job actions: approve, deny and
//! confirm the bed is clear (safety policy, "Human-only actions"; ADR-0015,
//! ADR-0021, ADR-0022; jobs-api spec).
//!
//! Each function takes the caller as a [`Principal`] and asks the policy
//! first, so an agent is refused (`human_only`) and a phone that was removed
//! is refused (`phone_removed`) here, whatever the route did. Who approved is
//! recorded twice: the person's activity ID (`tray` or `phone:<id>`) and,
//! for the token, their `usr_…` ID.

use refab_config::GrantScope;
use refab_policy::{Action, Actor, HumanOnlyAction};
use refab_protocol::{JobId, PrinterId, Sha256Hex, Timestamp, UserId};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::db::from_epoch;
use crate::error::ServiceError;
use crate::jobs::machine::Event;
use crate::jobs::store::{self, Change};
use crate::jobs::{self, JobState, JobView};
use crate::notifications::{self, EventKind, NewEvent};
use crate::principal::Principal;
use crate::state::AppState;

/// Who asked for an approval.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RequestedBy {
    /// `agent` or `person`.
    pub kind: String,
    /// The agent grant's name, or `Tray` / `Phone`.
    pub name: String,
}

/// Why a person is asked.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ApprovalReason {
    /// The policy's reason code.
    pub code: String,
    /// For people.
    pub message: String,
}

/// An approval request: everything the approval card shows (ADR-0022).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ApprovalRequestView {
    /// `apr_…`.
    pub approval_request_id: String,
    /// The job.
    pub job_id: JobId,
    /// `pending`, `approved`, `denied` or `expired`.
    pub status: String,
    /// The job's name.
    pub job_name: String,
    /// The printer.
    pub printer_id: PrinterId,
    /// Its name.
    pub printer_name: String,
    /// The material, or `unknown`.
    pub material: String,
    /// Highest nozzle target, °C.
    pub nozzle_c: u16,
    /// Highest bed target, °C.
    pub bed_c: u16,
    /// The slicer's estimate, s, if known.
    pub estimated_s: Option<u32>,
    /// Who asked.
    pub requested_by: RequestedBy,
    /// Why a person is asked.
    pub reason: ApprovalReason,
    /// The printer's `safety.require_bed_clear`, resolved.
    pub bed_clear_required: bool,
    /// The G-code this request approves; with `printer_id`, what the
    /// approval is bound to (ADR-0046).
    pub gcode_sha256: Option<Sha256Hex>,
    /// The router chose the printer: the card says `Picked for you`.
    pub routed: bool,
    /// When it was made.
    pub created_at: Timestamp,
}

/// `POST /v1/jobs/{job_id}/approve`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approve {
    /// The request the card showed.
    pub approval_request_id: String,
    /// The person's tick on the card.
    #[serde(default)]
    pub bed_clear_confirmed: bool,
}

/// `POST /v1/jobs/{job_id}/deny`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deny {
    /// The request the card showed.
    pub approval_request_id: String,
}

/// A person, as the policy allowed them: their `usr_…` ID and activity
/// actor.
struct Approver {
    user: UserId,
    who: ActorRef,
}

/// Ask the policy whether `who` may take `action` (human-only). Agents and
/// removed phones are refused; the refusal is logged by the policy call.
async fn human(
    app: &AppState,
    who: &Principal,
    action: HumanOnlyAction,
) -> Result<Approver, ServiceError> {
    let actor = jobs::facts::actor(app, who).await?;
    let decision = jobs::decide(app, &actor, None, None, &Action::HumanOnly(action)).await?;
    if !decision.is_allow() {
        return Err(jobs::refusal(&decision));
    }
    match actor {
        Actor::Person { user, .. } => Ok(Approver {
            user,
            who: ActorRef::from(who),
        }),
        // The policy allows human-only actions to people only.
        _ => Err(ServiceError::Forbidden {
            code: "human_only",
            message: "only a person may do this".into(),
        }),
    }
}

type RequestRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
    Option<String>,
    Option<String>,
    bool,
);

/// One approval request (`view`).
pub async fn get(
    app: &AppState,
    who: &Principal,
    id: &str,
) -> Result<ApprovalRequestView, ServiceError> {
    if !who.may(GrantScope::View) {
        return Err(ServiceError::Forbidden {
            code: "scope_missing",
            message: "the agent grant lacks the View scope".into(),
        });
    }
    let mut tx = app.db.read().await?;
    let row: Option<RequestRow> = sqlx::query_as(
        "SELECT approval_request_id, job_id, status, reason_code, reason_message,
                requested_by_kind, requested_by_name, created_at, printer_id, gcode_sha256,
                routed
         FROM approval_requests WHERE approval_request_id = ?",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    tx.rollback().await?;
    let (
        approval_request_id,
        job_id,
        status,
        code,
        message,
        kind,
        name,
        created_at,
        bound_printer,
        gcode,
        routed,
    ) = row.ok_or(ServiceError::NotFound("approval request"))?;
    let job_id = JobId::parse(&job_id).map_err(ServiceError::internal)?;
    let job = jobs::load(app, &job_id).await?;
    // The printer the request names: what approving it approves.
    let printer_id = bound_printer
        .as_deref()
        .and_then(|p| PrinterId::parse(p).ok())
        .unwrap_or_else(|| job.printer_id.clone());
    let ctx = jobs::ctx_of(app, &printer_id).await.ok().flatten();
    let printer_name = match &ctx {
        Some(c) => c.name.clone(),
        None => {
            let mut tx = app.db.read().await?;
            let n: Option<(String,)> = sqlx::query_as(concat!(
                "SELECT ",
                crate::fleet::display_name_sql!(),
                " FROM printers p WHERE p.printer_id = ?"
            ))
            .bind(printer_id.as_str())
            .fetch_optional(&mut *tx)
            .await?;
            tx.rollback().await?;
            n.map_or_else(String::new, |(n,)| n)
        }
    };
    Ok(ApprovalRequestView {
        approval_request_id,
        job_id,
        status,
        job_name: job.name.clone(),
        printer_id,
        printer_name,
        material: job
            .facts
            .material
            .clone()
            .unwrap_or_else(|| "unknown".into()),
        nozzle_c: job.facts.nozzle_c,
        bed_c: job.facts.bed_c,
        estimated_s: job.facts.estimated_s,
        requested_by: RequestedBy { kind, name },
        reason: ApprovalReason { code, message },
        // Unknown settings: say a confirmation is needed (the safe side).
        bed_clear_required: ctx.is_none_or(|c| c.settings.safety.require_bed_clear),
        gcode_sha256: gcode.as_deref().and_then(|g| Sha256Hex::parse(g).ok()),
        routed,
        created_at: from_epoch(created_at),
    })
}

/// Is `id` the job's pending request?
async fn pending_matches(app: &AppState, job: &JobId, id: &str) -> Result<bool, ServiceError> {
    let mut tx = app.db.read().await?;
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT approval_request_id FROM approval_requests
         WHERE job_id = ? AND status = 'pending'",
    )
    .bind(job.as_str())
    .fetch_optional(&mut *tx)
    .await?;
    tx.rollback().await?;
    Ok(row.is_some_and(|(p,)| p == id))
}

fn not_pending() -> ServiceError {
    ServiceError::Conflict {
        code: "approval_not_pending",
        message: "that approval request is not this job's pending one".into(),
    }
}

/// Approve a job (human-only). With `bed_clear_confirmed`, the person's
/// tick counts for a start within 120 s.
pub async fn approve(
    app: &AppState,
    who: &Principal,
    job: &JobId,
    req: Approve,
) -> Result<JobView, ServiceError> {
    let person = human(app, who, HumanOnlyAction::Approve).await?;
    let row = jobs::load(app, job).await?;
    if row.state != JobState::AwaitingApproval
        || !pending_matches(app, job, &req.approval_request_id).await?
    {
        return Err(not_pending());
    }
    let now = app.clock.now().unix_seconds();
    let mut tx = app.db.write().await?;
    let updated = sqlx::query(
        "UPDATE approval_requests SET status = 'approved', decided_by_id = ?, decided_at = ?
         WHERE approval_request_id = ? AND status = 'pending'",
    )
    .bind(person.who.id.as_deref())
    .bind(now)
    .bind(&req.approval_request_id)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() != 1 {
        tx.rollback().await?;
        return Err(not_pending());
    }
    // The approval is for the printer and G-code the request named
    // (ADR-0046); the token is minted only while the job has them.
    sqlx::query(
        "UPDATE jobs SET approved_by_user = ?, approved_by_id = ?, approved_at = ?,
                bed_clear_by_user = CASE WHEN ? THEN ? ELSE NULL END,
                bed_clear_at = CASE WHEN ? THEN ? ELSE NULL END,
                approved_printer_id = (SELECT r.printer_id FROM approval_requests r
                                       WHERE r.approval_request_id = ?),
                approved_gcode_sha256 = (SELECT r.gcode_sha256 FROM approval_requests r
                                         WHERE r.approval_request_id = ?)
         WHERE job_id = ?",
    )
    .bind(person.user.as_str())
    .bind(person.who.id.as_deref())
    .bind(now)
    .bind(req.bed_clear_confirmed)
    .bind(person.user.as_str())
    .bind(req.bed_clear_confirmed)
    .bind(now)
    .bind(&req.approval_request_id)
    .bind(&req.approval_request_id)
    .bind(job.as_str())
    .execute(&mut *tx)
    .await?;
    store::transition(
        &mut tx,
        job,
        &Change::new(Event::Approve, person.who.clone()),
        now,
    )
    .await?;
    jobs::hold_if_engaged(&mut tx, job).await?;
    activity::record(
        &mut tx,
        Entry::new(person.who.clone(), "job.approved", Outcome::Ok)
            .printer(&row.printer_id)
            .subject(job.as_str())
            .detail(json!({
                "approval_request_id": req.approval_request_id,
                "bed_clear_confirmed": req.bed_clear_confirmed,
            })),
    )
    .await?;
    tx.commit().await?;
    jobs::wake(app, &row.printer_id);
    jobs::view_of(app, job).await
}

/// Deny a job (human-only): it is cancelled.
pub async fn deny(
    app: &AppState,
    who: &Principal,
    job: &JobId,
    req: Deny,
) -> Result<JobView, ServiceError> {
    let person = human(app, who, HumanOnlyAction::Deny).await?;
    let row = jobs::load(app, job).await?;
    if row.state != JobState::AwaitingApproval
        || !pending_matches(app, job, &req.approval_request_id).await?
    {
        return Err(not_pending());
    }
    let now = app.clock.now().unix_seconds();
    let mut tx = app.db.write().await?;
    sqlx::query(
        "UPDATE approval_requests SET status = 'denied', decided_by_id = ?, decided_at = ?
         WHERE approval_request_id = ? AND status = 'pending'",
    )
    .bind(person.who.id.as_deref())
    .bind(now)
    .bind(&req.approval_request_id)
    .execute(&mut *tx)
    .await?;
    store::transition(
        &mut tx,
        job,
        &Change::new(Event::Deny, person.who.clone()).reason("denied by a person"),
        now,
    )
    .await?;
    tx.commit().await?;
    notifications::notify(
        app,
        NewEvent::new(EventKind::JobCancelled, format!("{} was denied", row.name))
            .detail("denied by a person")
            .job(job, &row.printer_id),
    )
    .await;
    jobs::view_of(app, job).await
}

/// A person confirms the bed is clear for this start (human-only).
pub async fn confirm_bed_clear(
    app: &AppState,
    who: &Principal,
    job: &JobId,
) -> Result<JobView, ServiceError> {
    let person = human(app, who, HumanOnlyAction::ConfirmBedClear).await?;
    let row = jobs::load(app, job).await?;
    if row.state != JobState::AwaitingBedClear {
        return Err(ServiceError::Conflict {
            code: "not_awaiting_bed_clear",
            message: "the job is not waiting for a bed-clear confirmation".into(),
        });
    }
    let now = app.clock.now().unix_seconds();
    let mut tx = app.db.write().await?;
    sqlx::query("UPDATE jobs SET bed_clear_by_user = ?, bed_clear_at = ? WHERE job_id = ?")
        .bind(person.user.as_str())
        .bind(now)
        .bind(job.as_str())
        .execute(&mut *tx)
        .await?;
    activity::record(
        &mut tx,
        Entry::new(person.who, "job.bed_clear_confirmed", Outcome::Ok)
            .printer(&row.printer_id)
            .subject(job.as_str()),
    )
    .await?;
    tx.commit().await?;
    jobs::wake(app, &row.printer_id);
    jobs::view_of(app, job).await
}
