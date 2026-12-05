//! The kill switch (safety policy, "Agent-specific protections"; ADR-0023;
//! jobs-api spec, "Kill switch"). `refab-policy` works out what engaging it
//! changes ([`refab_policy::plan_kill_switch`]); this module stores it:
//! cancel every running job (and send `job.cancel`), hold every queued job,
//! turn auto-approve off and clear the standing acknowledgment on every
//! printer (a settings version by the person, then `config.sync`), and
//! suspend every agent grant to `view`. Only a person may engage or release
//! it.

use refab_config::{AgentGrant, Applied, LayerStack, Scope};
use refab_policy::{Action, Actor, HumanOnlyAction, KillSwitchRequest};
use refab_protocol::{AgentId, DeviceId, JobId, PrinterId, Timestamp};
use serde::Serialize;
use serde_json::{Value, json};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::config::{self, Target};
use crate::db::{Tx, from_epoch};
use crate::error::ServiceError;
use crate::grants;
use crate::jobs::{self, JobState, facts, store};
use crate::notifications::{self, EventKind, NewEvent};
use crate::principal::Principal;
use crate::state::AppState;

/// Is the kill switch engaged?
pub async fn engaged(tx: &mut Tx) -> Result<bool, ServiceError> {
    let row: Option<(bool,)> =
        sqlx::query_as("SELECT engaged FROM kill_switch WHERE singleton = 1")
            .fetch_optional(&mut **tx)
            .await?;
    Ok(row.is_some_and(|(e,)| e))
}

/// The kill switch as the app shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct KillSwitchView {
    /// Engaged?
    pub engaged: bool,
    /// When it was last engaged.
    pub engaged_at: Option<Timestamp>,
    /// Who last engaged it (`tray` or `phone:<id>`).
    pub engaged_by: Option<String>,
}

/// What engaging it did.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Engaged {
    /// The kill switch now.
    pub kill_switch: KillSwitchView,
    /// The jobs cancelled.
    pub cancelled: Vec<JobId>,
    /// The jobs held.
    pub held: Vec<JobId>,
    /// The printers whose auto-approve was turned off.
    pub printers: Vec<PrinterId>,
    /// The grants suspended.
    pub grants: Vec<AgentId>,
}

/// What releasing it did.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Released {
    /// The kill switch now.
    pub kill_switch: KillSwitchView,
    /// The jobs released into the queue.
    pub released: Vec<JobId>,
    /// The grants given their scopes back.
    pub grants: Vec<AgentId>,
}

async fn view_tx(tx: &mut Tx) -> Result<KillSwitchView, ServiceError> {
    let row: Option<(bool, Option<i64>, Option<String>)> = sqlx::query_as(
        "SELECT engaged, engaged_at, engaged_by FROM kill_switch WHERE singleton = 1",
    )
    .fetch_optional(&mut **tx)
    .await?;
    let (engaged, at, by) = row.unwrap_or((false, None, None));
    Ok(KillSwitchView {
        engaged,
        engaged_at: at.map(from_epoch),
        engaged_by: by,
    })
}

/// The kill switch now (`view`).
pub async fn status(app: &AppState, who: &Principal) -> Result<KillSwitchView, ServiceError> {
    if !who.may(refab_config::GrantScope::View) {
        return Err(ServiceError::Forbidden {
            code: "scope_missing",
            message: "the agent grant lacks the View scope".into(),
        });
    }
    let mut tx = app.db.read().await?;
    let v = view_tx(&mut tx).await?;
    tx.rollback().await?;
    Ok(v)
}

/// Refuse anyone but a person (the policy logs the decision).
async fn person_only(app: &AppState, who: &Principal) -> Result<Actor, ServiceError> {
    let actor = facts::actor(app, who).await?;
    let decision = jobs::decide(
        app,
        &actor,
        None,
        None,
        &Action::HumanOnly(HumanOnlyAction::KillSwitch),
    )
    .await?;
    if !decision.is_allow() {
        return Err(jobs::refusal(&decision));
    }
    Ok(actor)
}

fn writes_json(applied: &Applied) -> Value {
    Value::Array(
        applied
            .writes
            .iter()
            .map(|w| match &w.value {
                Some(v) => json!({"key": w.key, "value": v}),
                None => json!({"key": w.key, "unset": true}),
            })
            .collect(),
    )
}

/// Store one printer layer the plan changed: a new settings version by the
/// person.
async fn store_layer(
    tx: &mut Tx,
    printer: &PrinterId,
    applied: &Applied,
    who: &ActorRef,
    now: i64,
) -> Result<(), ServiceError> {
    let (version,): (i64,) = sqlx::query_as(
        "SELECT version FROM settings_layers WHERE scope = 'printer' AND scope_id = ?",
    )
    .bind(printer.as_str())
    .fetch_one(&mut **tx)
    .await?;
    let version = version + 1;
    let layer = Value::Object(applied.layer.to_map()).to_string();
    let writes = writes_json(applied);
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
         VALUES ('printer', ?, ?, ?, ?, 'person', ?, NULL, ?)",
    )
    .bind(printer.as_str())
    .bind(version)
    .bind(&layer)
    .bind(writes.to_string())
    .bind(who.id.as_deref())
    .bind(now)
    .execute(&mut **tx)
    .await?;
    let keys: Vec<&str> = applied.writes.iter().map(|w| w.key.as_str()).collect();
    activity::record(
        tx,
        Entry::new(who.clone(), "settings.changed", Outcome::Ok)
            .printer(printer)
            .subject(format!("printer:{printer}"))
            .detail(json!({"version": version, "keys": keys, "by": "kill_switch"})),
    )
    .await?;
    Ok(())
}

/// Engage the kill switch (human-only). Engaging it again changes nothing
/// more.
pub async fn engage(app: &AppState, who: &Principal) -> Result<Engaged, ServiceError> {
    let actor = person_only(app, who).await?;
    let by = ActorRef::from(who);
    let now = app.clock.now();
    let now_s = now.unix_seconds();

    let mut tx = app.db.write().await?;
    if engaged(&mut tx).await? {
        let kill_switch = view_tx(&mut tx).await?;
        tx.rollback().await?;
        return Ok(Engaged {
            kill_switch,
            cancelled: vec![],
            held: vec![],
            printers: vec![],
            grants: vec![],
        });
    }
    let printers: Vec<(String, String)> = sqlx::query_as(
        "SELECT printer_id, device_id FROM printers WHERE removed_at IS NULL ORDER BY printer_id",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut stacks: Vec<LayerStack> = Vec::new();
    for (p, d) in &printers {
        let p = PrinterId::parse(p).map_err(ServiceError::internal)?;
        let d = DeviceId::parse(d).map_err(ServiceError::internal)?;
        stacks.push(facts::printer_stack(&mut tx, &p, &d).await?);
    }
    let running: Vec<store::JobRow> = store::in_states(
        &mut tx,
        &[
            JobState::Delivering,
            JobState::AwaitingBedClear,
            JobState::Starting,
            JobState::Printing,
            JobState::Paused,
        ],
    )
    .await?;
    let queued: Vec<store::JobRow> = store::in_states(&mut tx, &[JobState::Queued]).await?;
    let all_grants: Vec<AgentGrant> = grants::list(&mut tx)
        .await?
        .into_iter()
        .map(|g| g.grant)
        .collect();
    let running_ids: Vec<JobId> = running.iter().map(|j| j.job_id.clone()).collect();
    let queued_ids: Vec<JobId> = queued.iter().map(|j| j.job_id.clone()).collect();
    let plan = refab_policy::plan_kill_switch(&KillSwitchRequest {
        actor: &actor,
        now,
        printers: &stacks,
        running_jobs: &running_ids,
        queued_jobs: &queued_ids,
        grants: &all_grants,
    })
    .map_err(|r| ServiceError::Forbidden {
        code: r.code(),
        message: r.to_string(),
    })?;

    // Auto-approve off, acknowledgment cleared.
    let mut changed_printers = Vec::new();
    for applied in &plan.printers {
        if applied.layer.scope() != Scope::Printer {
            continue;
        }
        let Some(p) = applied.layer.printer().cloned() else {
            continue;
        };
        store_layer(&mut tx, &p, applied, &by, now_s).await?;
        changed_printers.push(p);
    }
    let mut syncs = Vec::new();
    for p in &changed_printers {
        syncs.extend(config::bump_and_build_syncs(&mut tx, &Target::Printer(p.clone())).await?);
    }

    // Every grant to `view`, the Assistant's too: `agent_grants.suspended`
    // is what every tool call reads (`grants::get` → `effective_scopes`).
    let mut suspended = Vec::new();
    for g in &plan.grants {
        sqlx::query("UPDATE agent_grants SET suspended = 1, updated_at = ? WHERE agent_id = ?")
            .bind(now_s)
            .bind(g.agent_id.as_str())
            .execute(&mut *tx)
            .await?;
        activity::record(
            &mut tx,
            Entry::new(by.clone(), "grant.suspended", Outcome::Ok)
                .subject(g.agent_id.as_str())
                .detail(json!({"by": "kill_switch"})),
        )
        .await?;
        suspended.push(g.agent_id.clone());
    }

    // Running jobs cancelled.
    let mut cancelled = Vec::new();
    for row in running.iter().filter(|r| plan.cancel.contains(&r.job_id)) {
        let from =
            jobs::cancel_in(&mut tx, &row.job_id, by.clone(), "the kill switch", now_s).await?;
        cancelled.push((row, from));
    }

    // Queued jobs held.
    for j in &plan.hold {
        sqlx::query("UPDATE jobs SET held = 1 WHERE job_id = ?")
            .bind(j.as_str())
            .execute(&mut *tx)
            .await?;
    }

    sqlx::query(
        "UPDATE kill_switch SET engaged = 1, engaged_at = ?, engaged_by = ?,
                suspended_grants = ?
         WHERE singleton = 1",
    )
    .bind(now_s)
    .bind(by.id.as_deref())
    .bind(serde_json::to_string(&suspended).map_err(ServiceError::internal)?)
    .execute(&mut *tx)
    .await?;
    activity::record(
        &mut tx,
        Entry::new(by.clone(), "kill_switch.engaged", Outcome::Ok).detail(json!({
            "cancelled": plan.cancel,
            "held": plan.hold,
            "printers": changed_printers,
            "grants": suspended,
        })),
    )
    .await?;
    let kill_switch = view_tx(&mut tx).await?;
    tx.commit().await?;
    config::send_syncs(app, syncs).await;

    // `job.cancel` to each bridge, and the events.
    for (row, from) in cancelled {
        let ctx = jobs::ctx_of(app, &row.printer_id).await.ok().flatten();
        jobs::after_cancel(app, row, from, ctx.as_ref(), "the kill switch").await;
    }
    notifications::notify(
        app,
        NewEvent::new(EventKind::KillSwitchEngaged, "Kill switch engaged").detail(format!(
            "{} job(s) cancelled, {} held; agents can only view until a person releases it",
            plan.cancel.len(),
            plan.hold.len()
        )),
    )
    .await;
    Ok(Engaged {
        kill_switch,
        cancelled: plan.cancel,
        held: plan.hold,
        printers: changed_printers,
        grants: suspended,
    })
}

/// Release the kill switch (human-only): held jobs back in the queue (each
/// checked against the policy again before it starts), and the grants it
/// suspended given their scopes back. Auto-approve stays off.
pub async fn release(app: &AppState, who: &Principal) -> Result<Released, ServiceError> {
    person_only(app, who).await?;
    let by = ActorRef::from(who);
    let now_s = app.clock.now().unix_seconds();
    let mut tx = app.db.write().await?;
    if !engaged(&mut tx).await? {
        let kill_switch = view_tx(&mut tx).await?;
        tx.rollback().await?;
        return Ok(Released {
            kill_switch,
            released: vec![],
            grants: vec![],
        });
    }
    let (list,): (String,) =
        sqlx::query_as("SELECT suspended_grants FROM kill_switch WHERE singleton = 1")
            .fetch_one(&mut *tx)
            .await?;
    let grant_ids: Vec<AgentId> = serde_json::from_str(&list).unwrap_or_default();
    for g in &grant_ids {
        sqlx::query("UPDATE agent_grants SET suspended = 0, updated_at = ? WHERE agent_id = ?")
            .bind(now_s)
            .bind(g.as_str())
            .execute(&mut *tx)
            .await?;
        activity::record(
            &mut tx,
            Entry::new(by.clone(), "grant.unsuspended", Outcome::Ok)
                .subject(g.as_str())
                .detail(json!({"by": "kill_switch_release"})),
        )
        .await?;
    }
    let held: Vec<(String, String)> =
        sqlx::query_as("SELECT job_id, printer_id FROM jobs WHERE held = 1 ORDER BY queue_seq")
            .fetch_all(&mut *tx)
            .await?;
    sqlx::query("UPDATE jobs SET held = 0 WHERE held = 1")
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE kill_switch SET engaged = 0, released_at = ?, released_by = ?,
                suspended_grants = '[]'
         WHERE singleton = 1",
    )
    .bind(now_s)
    .bind(by.id.as_deref())
    .execute(&mut *tx)
    .await?;
    let released: Vec<JobId> = held
        .iter()
        .filter_map(|(j, _)| JobId::parse(j).ok())
        .collect();
    activity::record(
        &mut tx,
        Entry::new(by, "kill_switch.released", Outcome::Ok)
            .detail(json!({"released": released, "grants": grant_ids})),
    )
    .await?;
    let kill_switch = view_tx(&mut tx).await?;
    tx.commit().await?;
    notifications::notify(
        app,
        NewEvent::new(EventKind::SettingsChanged, "Kill switch released")
            .detail("held jobs are back in the queue; auto-approve stays off"),
    )
    .await;
    for (_, p) in &held {
        if let Ok(p) = PrinterId::parse(p) {
            jobs::wake(app, &p);
        }
    }
    Ok(Released {
        kill_switch,
        released,
        grants: grant_ids,
    })
}
