//! Auto-approve at the server (M2; ADR-0047; safety-policy spec, "Approval
//! modes"; jobs-api spec, "Auto-approve (M2)"): the daily count the policy
//! reads, and what ends auto-approve on a printer.
//!
//! The standing token itself is minted by the runtime
//! ([`super::runtime`]), only for the job next on an idle printer, after the
//! whole policy is checked again.

use refab_config::Applied;
use refab_protocol::{PrinterId, Timestamp};
use serde_json::{Value, json};

use super::store::{self, JobRow};
use super::{JobState, facts};
use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::config::{self, Target};
use crate::db::Tx;
use crate::error::ServiceError;
use crate::notifications::{self, EventKind, NewEvent};
use crate::state::AppState;

/// A standing token's longest life, s (ADR-0047).
pub(crate) const STANDING_LIFE_S: i64 = refab_protocol::MAX_STANDING_LIFETIME_SECS;

/// How long a standing start counts for the daily limit, s.
pub(crate) const DAY_S: i64 = 24 * 3600;

/// Was this job queued under a standing approval (an agent's job no person
/// approved)? A person's own job and a job a person approved carry the
/// person's approval.
pub(crate) fn is_standing(job: &JobRow) -> bool {
    job.approved_by_user.is_none()
}

/// The number of jobs started on `printer` under a standing approval in the
/// 24 hours before `now` (Unix seconds): each counted when the bridge acked
/// its `job.start` `accepted` (the job's `started` transition).
pub(crate) async fn standing_starts_24h(
    tx: &mut Tx,
    printer: &PrinterId,
    now: i64,
) -> Result<u32, ServiceError> {
    let (n,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM job_transitions t JOIN jobs j ON j.job_id = t.job_id
         WHERE j.printer_id = ? AND j.approved_by_user IS NULL
           AND t.event = 'started' AND t.at > ? AND t.at <= ?",
    )
    .bind(printer.as_str())
    .bind(now - DAY_S)
    .bind(now)
    .fetch_one(&mut **tx)
    .await?;
    Ok(u32::try_from(n).unwrap_or(u32::MAX))
}

/// Why auto-approve was turned off (`auto_approve.turned_off`,
/// `detail.reason`; jobs-api spec, "Auto-approve (M2)").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndReason {
    /// A fault pause on the printer.
    FaultPause,
    /// The printer reported `error` while a job was on it.
    PrinterError,
    /// A job on the printer failed after it started.
    JobFailed,
    /// A job on the printer was cancelled after it started.
    JobCancelled,
    /// Stop Printer.
    Stopped,
    /// The bridge reported an interruption newer than the acknowledgment.
    BridgeInterruption,
    /// The kill switch.
    KillSwitch,
    /// A person changed the printer's connection.
    ConnectionChanged,
    /// A network printer's identity check.
    IdentityCheck,
    /// The acknowledgment reached 7 days.
    AckExpired,
    /// The printer was removed.
    PrinterRemoved,
}

impl EndReason {
    /// The code in the activity log.
    pub fn code(self) -> &'static str {
        match self {
            EndReason::FaultPause => "fault_pause",
            EndReason::PrinterError => "printer_error",
            EndReason::JobFailed => "job_failed",
            EndReason::JobCancelled => "job_cancelled",
            EndReason::Stopped => "stopped",
            EndReason::BridgeInterruption => "bridge_interruption",
            EndReason::KillSwitch => "kill_switch",
            EndReason::ConnectionChanged => "connection_changed",
            EndReason::IdentityCheck => "identity_check",
            EndReason::AckExpired => "ack_expired",
            EndReason::PrinterRemoved => "printer_removed",
        }
    }

    /// For people: "Auto-approve is off on Ender 3: <words>".
    pub fn words(self) -> &'static str {
        match self {
            EndReason::FaultPause => "the print paused because of a fault",
            EndReason::PrinterError => "the printer reported an error during a print",
            EndReason::JobFailed => "a print failed",
            EndReason::JobCancelled => "a print was cancelled after it started",
            EndReason::Stopped => "the printer was stopped",
            EndReason::BridgeInterruption => "the PC reported an interruption on the printer",
            EndReason::KillSwitch => "the kill switch was engaged",
            EndReason::ConnectionChanged => "the printer's connection changed",
            EndReason::IdentityCheck => "the printer's identity needs checking",
            EndReason::AckExpired => "the bed-clear acknowledgment is 7 days old",
            EndReason::PrinterRemoved => "the printer was removed",
        }
    }
}

/// Store the printer layer as a new settings version by `system`.
async fn store_off(
    tx: &mut Tx,
    printer: &PrinterId,
    applied: &Applied,
    reason: EndReason,
    now: i64,
) -> Result<i64, ServiceError> {
    let (version,): (i64,) = sqlx::query_as(
        "SELECT version FROM settings_layers WHERE scope = 'printer' AND scope_id = ?",
    )
    .bind(printer.as_str())
    .fetch_one(&mut **tx)
    .await?;
    let version = version + 1;
    let layer = Value::Object(applied.layer.to_map()).to_string();
    let writes = Value::Array(
        applied
            .writes
            .iter()
            .map(|w| match &w.value {
                Some(v) => json!({"key": w.key, "value": v}),
                None => json!({"key": w.key, "unset": true}),
            })
            .collect(),
    );
    sqlx::query(
        "UPDATE settings_layers SET settings = ?, version = ?, updated_at = ?
         WHERE scope = 'printer' AND scope_id = ?",
    )
    .bind(&layer)
    .bind(version)
    .bind(now)
    .bind(printer.as_str())
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "INSERT INTO settings_versions (scope, scope_id, version, settings, writes,
                                        actor_kind, actor_id, reverts_version, created_at)
         VALUES ('printer', ?, ?, ?, ?, 'system', NULL, NULL, ?)",
    )
    .bind(printer.as_str())
    .bind(version)
    .bind(&layer)
    .bind(writes.to_string())
    .bind(now)
    .execute(&mut **tx)
    .await?;
    let keys: Vec<&str> = applied.writes.iter().map(|w| w.key.as_str()).collect();
    activity::record(
        tx,
        Entry::new(ActorRef::system(), "auto_approve.turned_off", Outcome::Ok)
            .printer(printer)
            .subject(format!("printer:{printer}"))
            .detail(json!({"reason": reason.code(), "version": version, "keys": keys})),
    )
    .await?;
    Ok(version)
}

/// Turn auto-approve off on `printer` for `reason` (safety-policy spec,
/// "What ends it"): `approval_mode: always_ask` and the acknowledgment
/// cleared as one settings version by `system`, `auto_approve.turned_off`
/// in the activity log, `config.sync` to the bridge, `auto_approve.off` to
/// the app and the PC, and each job queued on it under a standing approval
/// back to `awaiting_approval`. `false`, and nothing changed, when it was
/// already off.
pub async fn end(
    app: &AppState,
    printer: &PrinterId,
    reason: EndReason,
) -> Result<bool, ServiceError> {
    let now = app.clock.now().unix_seconds();
    let mut tx = app.db.write().await?;
    let row: Option<(String, String, Option<i64>)> =
        sqlx::query_as("SELECT device_id, name, removed_at FROM printers WHERE printer_id = ?")
            .bind(printer.as_str())
            .fetch_optional(&mut *tx)
            .await?;
    let Some((device, name, removed_at)) = row else {
        tx.rollback().await?;
        return Ok(false);
    };
    let device = refab_protocol::DeviceId::parse(&device).map_err(ServiceError::internal)?;
    let stack = facts::printer_stack(&mut tx, printer, &device).await?;
    let Some(applied) = refab_policy::auto_approve_off(&stack) else {
        tx.rollback().await?;
        return Ok(false);
    };
    store_off(&mut tx, printer, &applied, reason, now).await?;
    let syncs = if removed_at.is_none() {
        config::bump_and_build_syncs(&mut tx, &Target::Printer(printer.clone())).await?
    } else {
        // A removed printer is no longer in `config.sync`.
        config::bump_and_build_syncs(&mut tx, &Target::Bridge(device)).await?
    };
    let queued: Vec<JobRow> = store::in_states(&mut tx, &[JobState::Queued])
        .await?
        .into_iter()
        .filter(|j| &j.printer_id == printer && is_standing(j))
        .collect();
    tx.commit().await?;
    config::send_syncs(app, syncs).await;
    tracing::info!(printer_id = %printer, reason = reason.code(), "auto-approve turned off");

    let message = format!(
        "auto-approve was turned off on {name} ({}); a person approves this print",
        reason.words()
    );
    // Told first, then the queued jobs go back to a person.
    let mut event = NewEvent::new(
        EventKind::AutoApproveOff,
        format!("Auto-approve is off on {name}: {}", reason.words()),
    )
    .detail("Turning it on again needs a fresh bed-clear acknowledgment.");
    event.printer_id = Some(printer.clone());
    notifications::notify(app, event).await;
    for job in &queued {
        super::ask_approval(app, job, "approval_required", &message, ActorRef::system()).await?;
    }
    Ok(true)
}

/// Turn auto-approve off on `printer` when its acknowledgment is 7 days old
/// at `now` (or dated after it). `true` if it did.
pub(crate) async fn end_if_expired(
    app: &AppState,
    printer: &PrinterId,
    ack: Option<&refab_config::BedClearAck>,
    now: Timestamp,
) -> Result<bool, ServiceError> {
    match ack {
        Some(a) if !refab_config::ack_current(a, now) => {
            end(app, printer, EndReason::AckExpired).await
        }
        _ => Ok(false),
    }
}

/// Every printer whose acknowledgment has reached 7 days: auto-approve off
/// (the runtime runs this every minute, and before each start).
pub(crate) async fn sweep(app: &AppState) -> Result<(), ServiceError> {
    let printers: Vec<(String,)> =
        sqlx::query_as("SELECT printer_id FROM printers WHERE removed_at IS NULL")
            .fetch_all(app.db.pool())
            .await?;
    let now = app.clock.now();
    for (p,) in printers {
        let Ok(p) = PrinterId::parse(&p) else {
            continue;
        };
        let mut tx = app.db.read().await?;
        let ctx = facts::printer_ctx(&mut tx, &p).await?;
        tx.rollback().await?;
        if let Some(ctx) = ctx {
            end_if_expired(
                app,
                &p,
                ctx.settings.auto_approve.bed_clear_ack.as_ref(),
                now,
            )
            .await?;
        }
    }
    Ok(())
}
