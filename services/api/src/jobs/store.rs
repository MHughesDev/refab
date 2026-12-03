//! Jobs in SQLite (ADR-0007, ADR-0028): rows, views and transitions. Every
//! state change goes through [`transition`], inside the caller's write
//! transaction: the state machine decides, the change is appended to
//! `job_transitions` and the activity log with its actor, and nothing else
//! writes `state`.

use refab_protocol::{JobId, MessageId, PrinterId, Sha256Hex};
use serde_json::json;
use sqlx::Row;

use super::gcode::GcodeFacts;
use super::machine::{self, Event, Illegal, parse_state, state_name};
use super::{ApprovalNeed, JobState, JobView, Routed, Routing};
use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::db::{Tx, from_epoch};
use crate::error::ServiceError;

/// One job as stored.
#[derive(Clone, Debug)]
pub(crate) struct JobRow {
    pub job_id: JobId,
    pub printer_id: PrinterId,
    pub file_id: String,
    pub name: String,
    pub state: JobState,
    pub pause_reason: Option<String>,
    pub reason: Option<String>,
    pub held: bool,
    pub queue_seq: Option<i64>,
    pub gcode_sha256: Sha256Hex,
    pub facts: GcodeFacts,
    pub approval_code: Option<String>,
    pub approval_message: Option<String>,
    pub queued_by: ActorRef,
    pub requested_by_kind: Option<String>,
    pub requested_by_id: Option<String>,
    pub approved_by_user: Option<String>,
    pub approved_at: Option<i64>,
    pub bed_clear_by_user: Option<String>,
    pub bed_clear_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    /// `fixed` or `best` (ADR-0046).
    pub routing: String,
    pub routed_at: Option<i64>,
    pub routed_from: Option<String>,
    pub routed_reason: Option<String>,
    pub waiting_for: Option<String>,
    pub slice_profile_sha256: Option<String>,
    /// The printer and G-code the approval (a person's, or the standing
    /// decision) was for.
    pub approved_printer_id: Option<String>,
    pub approved_gcode_sha256: Option<String>,
}

impl JobRow {
    /// Is the job's approval for the printer and G-code it has now? A token
    /// is minted only then (ADR-0046).
    pub fn approval_bound_here(&self) -> bool {
        self.approved_printer_id.as_deref() == Some(self.printer_id.as_str())
            && self.approved_gcode_sha256.as_deref() == Some(self.gcode_sha256.as_str())
    }
}

/// The activity actor kinds, as `&'static str`.
pub(crate) fn actor_kind(kind: &str) -> &'static str {
    match kind {
        "person" => "person",
        "agent" => "agent",
        "bridge" => "bridge",
        _ => "system",
    }
}

macro_rules! job_select {
    ($rest:literal) => {
        concat!(
            "SELECT job_id, printer_id, file_id, name, state, pause_reason, reason, held,
             queue_seq, gcode_sha256, facts, approval_code, approval_message, queued_by_kind,
             queued_by_id, requested_by_kind, requested_by_id, approved_by_user, approved_at,
             bed_clear_by_user, bed_clear_at, command_id, created_at, updated_at, routing,
             routed_at, routed_from, routed_reason, waiting_for, slice_profile_sha256,
             approved_printer_id, approved_gcode_sha256 FROM jobs ",
            $rest
        )
    };
}

fn from_row(r: &sqlx::sqlite::SqliteRow) -> Result<JobRow, ServiceError> {
    let bad = ServiceError::internal;
    let state: String = r.try_get("state")?;
    let kind: String = r.try_get("queued_by_kind")?;
    let facts: String = r.try_get("facts")?;
    Ok(JobRow {
        job_id: JobId::parse(&r.try_get::<String, _>("job_id")?).map_err(bad)?,
        printer_id: PrinterId::parse(&r.try_get::<String, _>("printer_id")?).map_err(bad)?,
        file_id: r.try_get("file_id")?,
        name: r.try_get("name")?,
        state: parse_state(&state)
            .ok_or_else(|| ServiceError::internal(format!("unknown job state {state}")))?,
        pause_reason: r.try_get("pause_reason")?,
        reason: r.try_get("reason")?,
        held: r.try_get("held")?,
        queue_seq: r.try_get("queue_seq")?,
        gcode_sha256: Sha256Hex::parse(&r.try_get::<String, _>("gcode_sha256")?).map_err(bad)?,
        facts: serde_json::from_str(&facts).unwrap_or_default(),
        approval_code: r.try_get("approval_code")?,
        approval_message: r.try_get("approval_message")?,
        queued_by: ActorRef {
            kind: actor_kind(&kind),
            id: r.try_get("queued_by_id")?,
        },
        requested_by_kind: r.try_get("requested_by_kind")?,
        requested_by_id: r.try_get("requested_by_id")?,
        approved_by_user: r.try_get("approved_by_user")?,
        approved_at: r.try_get("approved_at")?,
        bed_clear_by_user: r.try_get("bed_clear_by_user")?,
        bed_clear_at: r.try_get("bed_clear_at")?,
        created_at: r.try_get("created_at")?,
        updated_at: r.try_get("updated_at")?,
        routing: r.try_get("routing")?,
        routed_at: r.try_get("routed_at")?,
        routed_from: r.try_get("routed_from")?,
        routed_reason: r.try_get("routed_reason")?,
        waiting_for: r.try_get("waiting_for")?,
        slice_profile_sha256: r.try_get("slice_profile_sha256")?,
        approved_printer_id: r.try_get("approved_printer_id")?,
        approved_gcode_sha256: r.try_get("approved_gcode_sha256")?,
    })
}

/// One job, if it exists.
pub(crate) async fn find(tx: &mut Tx, job: &JobId) -> Result<Option<JobRow>, ServiceError> {
    let row = sqlx::query(job_select!("WHERE job_id = ?"))
        .bind(job.as_str())
        .fetch_optional(&mut **tx)
        .await?;
    row.as_ref().map(from_row).transpose()
}

/// One job, or `not_found`.
pub(crate) async fn load(tx: &mut Tx, job: &JobId) -> Result<JobRow, ServiceError> {
    find(tx, job).await?.ok_or(ServiceError::NotFound("job"))
}

/// The job whose open command is `command`.
pub(crate) async fn by_command(
    tx: &mut Tx,
    command: &MessageId,
) -> Result<Option<JobRow>, ServiceError> {
    let row = sqlx::query(job_select!("WHERE command_id = ?"))
        .bind(command.as_str())
        .fetch_optional(&mut **tx)
        .await?;
    row.as_ref().map(from_row).transpose()
}

/// The printer's job on the printer (delivered or running), if any.
pub(crate) async fn on_printer(
    tx: &mut Tx,
    printer: &PrinterId,
) -> Result<Option<JobRow>, ServiceError> {
    let row = sqlx::query(job_select!(
        "WHERE printer_id = ? AND state IN
         ('delivering', 'awaiting_bed_clear', 'starting', 'printing', 'paused')
         ORDER BY queue_seq LIMIT 1"
    ))
    .bind(printer.as_str())
    .fetch_optional(&mut **tx)
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// The printer's next queued job that is not held, in queue order.
pub(crate) async fn next_queued(
    tx: &mut Tx,
    printer: &PrinterId,
) -> Result<Option<JobRow>, ServiceError> {
    let row = sqlx::query(job_select!(
        "WHERE printer_id = ? AND state = 'queued' AND held = 0
         ORDER BY queue_seq, created_at, job_id LIMIT 1"
    ))
    .bind(printer.as_str())
    .fetch_optional(&mut **tx)
    .await?;
    row.as_ref().map(from_row).transpose()
}

/// Jobs, newest first.
pub(crate) async fn list(
    tx: &mut Tx,
    printer: Option<&PrinterId>,
    active_only: bool,
    limit: u32,
) -> Result<Vec<JobRow>, ServiceError> {
    let rows = sqlx::query(job_select!(
        "WHERE (?1 IS NULL OR printer_id = ?1)
         AND (?2 = 0 OR state NOT IN ('completed', 'failed', 'cancelled', 'not_delivered'))
         ORDER BY created_at DESC, job_id DESC LIMIT ?3"
    ))
    .bind(printer.map(PrinterId::as_str))
    .bind(active_only)
    .bind(i64::from(limit))
    .fetch_all(&mut **tx)
    .await?;
    rows.iter().map(from_row).collect()
}

/// Every job in one of `states`, oldest first.
pub(crate) async fn in_states(
    tx: &mut Tx,
    states: &[JobState],
) -> Result<Vec<JobRow>, ServiceError> {
    let names: Vec<&str> = states.iter().map(|s| state_name(*s)).collect();
    let names = serde_json::to_string(&names).map_err(ServiceError::internal)?;
    let rows = sqlx::query(job_select!(
        "WHERE state IN (SELECT value FROM json_each(?)) ORDER BY queue_seq, created_at, job_id"
    ))
    .bind(names)
    .fetch_all(&mut **tx)
    .await?;
    rows.iter().map(from_row).collect()
}

/// The job's position among its printer's queued jobs (1 = next).
async fn queue_position(tx: &mut Tx, job: &JobRow) -> Result<Option<u32>, ServiceError> {
    if job.state != JobState::Queued {
        return Ok(None);
    }
    let (ahead,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM jobs WHERE printer_id = ? AND state = 'queued'
         AND (queue_seq < ? OR (queue_seq = ? AND (created_at, job_id) < (?, ?)))",
    )
    .bind(job.printer_id.as_str())
    .bind(job.queue_seq)
    .bind(job.queue_seq)
    .bind(job.created_at)
    .bind(job.job_id.as_str())
    .fetch_one(&mut **tx)
    .await?;
    Ok(Some(ahead.max(0) as u32 + 1))
}

/// The view every caller sees.
pub(crate) async fn view(tx: &mut Tx, job: &JobRow) -> Result<JobView, ServiceError> {
    Ok(JobView {
        job_id: job.job_id.clone(),
        printer_id: job.printer_id.clone(),
        file_id: job.file_id.clone(),
        name: job.name.clone(),
        state: job.state,
        pause_reason: job.pause_reason.clone(),
        reason: job.reason.clone(),
        held: job.held,
        queue_position: queue_position(tx, job).await?,
        approval: job.approval_code.clone().map(|code| ApprovalNeed {
            code,
            message: job.approval_message.clone().unwrap_or_default(),
        }),
        queued_by: job.queued_by.clone(),
        created_at: from_epoch(job.created_at),
        updated_at: from_epoch(job.updated_at),
        routing: if job.routing == "best" {
            Routing::Best
        } else {
            Routing::Fixed
        },
        routed: match (job.routed_at, job.routed_reason.as_deref()) {
            (Some(at), Some(reason)) => Some(Routed {
                at: from_epoch(at),
                from_printer_id: job
                    .routed_from
                    .as_deref()
                    .and_then(|p| PrinterId::parse(p).ok()),
                reason: reason.to_owned(),
            }),
            _ => None,
        },
        waiting_for: job.waiting_for.clone(),
        slice_profile_sha256: job
            .slice_profile_sha256
            .as_deref()
            .and_then(|h| Sha256Hex::parse(h).ok()),
    })
}

/// A state change to make.
#[derive(Clone, Debug)]
pub(crate) struct Change {
    pub event: Event,
    pub actor: ActorRef,
    /// Why, for people (stored as the job's `reason` when given).
    pub reason: Option<String>,
    /// The job's new open command (`job.prepare`, `job.start`), if any.
    pub command: Option<MessageId>,
    /// For `Pause`: the pause reason.
    pub pause_reason: Option<String>,
}

impl Change {
    pub fn new(event: Event, actor: ActorRef) -> Self {
        Change {
            event,
            actor,
            reason: None,
            command: None,
            pause_reason: None,
        }
    }

    pub fn reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    pub fn command(mut self, command: &MessageId) -> Self {
        self.command = Some(command.clone());
        self
    }

    pub fn pause_reason(mut self, reason: impl Into<String>) -> Self {
        self.pause_reason = Some(reason.into());
        self
    }
}

impl From<Illegal> for ServiceError {
    fn from(e: Illegal) -> Self {
        ServiceError::Conflict {
            code: "illegal_transition",
            message: e.to_string(),
        }
    }
}

/// Apply `change` to `job` in `tx`: the state machine decides; the row,
/// `job_transitions` and the activity log are written. Returns the new state.
pub(crate) async fn transition(
    tx: &mut Tx,
    job: &JobId,
    change: &Change,
    now: i64,
) -> Result<(JobState, JobState), ServiceError> {
    let current = load(tx, job).await?;
    let to = machine::next(current.state, change.event)?;
    let in_flight = matches!(to, JobState::Delivering | JobState::Starting);
    let command = if in_flight {
        change.command.as_ref().map(|c| c.to_string())
    } else {
        None
    };
    let pause = if to == JobState::Paused {
        change.pause_reason.clone()
    } else {
        None
    };
    sqlx::query(
        "UPDATE jobs SET state = ?, updated_at = ?, command_id = ?, pause_reason = ?,
                reason = COALESCE(?, reason),
                queue_seq = CASE WHEN ? = 'queued' AND queue_seq IS NULL
                    THEN (SELECT COALESCE(MAX(queue_seq), 0) + 1 FROM jobs) ELSE queue_seq END
         WHERE job_id = ?",
    )
    .bind(state_name(to))
    .bind(now)
    .bind(command.as_deref())
    .bind(pause.as_deref())
    .bind(change.reason.as_deref())
    .bind(state_name(to))
    .bind(job.as_str())
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO job_transitions (job_id, from_state, to_state, event, actor_kind, actor_id,
                                      reason, command_id, at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(job.as_str())
    .bind(state_name(current.state))
    .bind(state_name(to))
    .bind(change.event.name())
    .bind(change.actor.kind)
    .bind(change.actor.id.as_deref())
    .bind(change.reason.as_deref())
    .bind(command.as_deref())
    .bind(now)
    .execute(&mut **tx)
    .await?;
    activity::record(
        tx,
        Entry::new(change.actor.clone(), "job.transition", Outcome::Ok)
            .printer(&current.printer_id)
            .subject(job.as_str())
            .detail(json!({
                "from": state_name(current.state),
                "to": state_name(to),
                "event": change.event.name(),
                "reason": change.reason,
                "command_id": command,
            })),
    )
    .await?;
    Ok((current.state, to))
}

/// One logged transition.
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(crate) struct TransitionRecord {
    pub from_state: Option<String>,
    pub to_state: String,
    pub event: String,
    pub actor_kind: String,
    pub actor_id: Option<String>,
    pub reason: Option<String>,
}

/// A job's transitions, oldest first.
#[cfg(test)]
pub(crate) async fn transitions(
    tx: &mut Tx,
    job: &JobId,
) -> Result<Vec<TransitionRecord>, ServiceError> {
    type Row = (
        Option<String>,
        String,
        String,
        String,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT from_state, to_state, event, actor_kind, actor_id, reason
         FROM job_transitions WHERE job_id = ? ORDER BY seq",
    )
    .bind(job.as_str())
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(from_state, to_state, event, actor_kind, actor_id, reason)| TransitionRecord {
                from_state,
                to_state,
                event,
                actor_kind,
                actor_id,
                reason,
            },
        )
        .collect())
}
