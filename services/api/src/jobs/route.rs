//! Routing as a service (ADR-0046; jobs-api spec, "Routing (M2)";
//! job-lifecycle spec, "Routing (M2)"): gather the router's inputs from the
//! database and the hub, run the pure router ([`super::routing`]), and act
//! on its answer: pick a printer when a job is made, move a `ready` job at
//! request time, and re-route a job whose printer can no longer run it.
//!
//! Routing never approves. A job it places is approved for that printer
//! like any other; a job it moves loses its approval and asks again (or,
//! under auto-approve, the standing decision is taken again for the new
//! printer). A job `delivering` or later, or held, is never moved.

use refab_config::{GrantScope, ResolvedPrinter};
use refab_policy::{Action, Actor, Grounds, Outcome as PolicyOutcome, StartRequest};
use refab_protocol::events::PrinterState;
use refab_protocol::{JobId, PrinterId, Sha256Hex};
use serde_json::json;

use super::facts::{self, PrinterCtx};
use super::machine::Event;
use super::routing::{self, Ask, JobAsk, PrinterIn, Route};
use super::store::{self, Change, JobRow};
use super::{JobState, runtime};
use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::error::{DetailStatus, ServiceError};
use crate::files::FileRecord;
use crate::notifications::{self, EventKind, NewEvent};
use crate::principal::Principal;
use crate::slicing::SlicerKind;
use crate::state::AppState;

/// A printer offline this long (its bridge or its own state) can no longer
/// run a job: the job is re-routed (job-lifecycle spec, "Routing (M2)").
pub const OFFLINE_FOR_S: i64 = 300;

/// How often the server checks for jobs to re-route.
pub const SWEEP_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

/// `routing_needs_a_model`: an uploaded G-code file is never routed.
pub(crate) fn needs_a_model() -> ServiceError {
    ServiceError::Detailed {
        status: DetailStatus::BadRequest,
        code: "routing_needs_a_model",
        message: "an uploaded G-code file is made for one printer and is never routed: name its printer with printer_id".into(),
        detail: None,
    }
}

fn suspended() -> ServiceError {
    ServiceError::Forbidden {
        code: "suspended_by_kill_switch",
        message: "the kill switch is engaged: nothing is routed until a person releases it".into(),
    }
}

fn no_printer(route: &Route) -> ServiceError {
    ServiceError::Detailed {
        status: DetailStatus::Conflict,
        code: "no_printer_available",
        message: "no printer can take this job now; nothing was made".into(),
        detail: Some(route.refusal_detail()),
    }
}

/// One printer of the install with what routing reads of it.
struct Row {
    ctx: PrinterCtx,
    online: bool,
    identity_held: bool,
    jobs_ahead: u32,
    last_finished_at: Option<i64>,
    profile: Option<Sha256Hex>,
}

/// Everything not about one job.
struct Fleet {
    rows: Vec<Row>,
    kill_switch: bool,
    local_time: Option<refab_config::ClockTime>,
}

fn online(app: &AppState, ctx: &PrinterCtx) -> bool {
    runtime(app).is_some_and(|rt| rt.hub().is_online(&ctx.device_id))
}

/// Every printer of the install, with its queue, for routing `job` (left
/// out of the counts). `profile_of`: the job's slicer, material and
/// quality, to compute each printer's profile hash (constraint 8).
async fn fleet(
    app: &AppState,
    job: Option<&JobId>,
    profile_of: Option<&(SlicerKind, String, String)>,
) -> Result<Fleet, ServiceError> {
    let now = app.clock.now();
    let mut tx = app.db.read().await?;
    let install = facts::install_facts(&mut tx, now).await?;
    let ids: Vec<(String,)> = sqlx::query_as(
        "SELECT printer_id FROM printers WHERE removed_at IS NULL ORDER BY printer_id",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut rows = Vec::with_capacity(ids.len());
    for (id,) in ids {
        let Ok(printer) = PrinterId::parse(&id) else {
            continue;
        };
        // A printer whose settings break a rule is never a candidate.
        let Ok(Some(ctx)) = facts::printer_ctx(&mut tx, &printer).await else {
            continue;
        };
        let (ahead,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM jobs WHERE printer_id = ?1 AND state IN
             ('slicing', 'awaiting_approval', 'queued', 'delivering', 'awaiting_bed_clear',
              'starting', 'printing', 'paused')
             AND (?2 IS NULL OR job_id <> ?2)",
        )
        .bind(printer.as_str())
        .bind(job.map(JobId::as_str))
        .fetch_one(&mut *tx)
        .await?;
        let (last,): (Option<i64>,) = sqlx::query_as(
            "SELECT max(updated_at) FROM jobs WHERE printer_id = ?
             AND state IN ('completed', 'failed', 'cancelled')",
        )
        .bind(printer.as_str())
        .fetch_one(&mut *tx)
        .await?;
        let profile = profile_of.and_then(|(slicer, material, quality)| {
            crate::slicing::plan::profile_sha256_for(&ctx.settings, *slicer, material, quality)
        });
        let identity_held = crate::fleet::network::identity_check(&mut tx, &printer).await?;
        rows.push(Row {
            online: online(app, &ctx),
            identity_held,
            jobs_ahead: u32::try_from(ahead.max(0)).unwrap_or(u32::MAX),
            last_finished_at: last,
            profile,
            ctx,
        });
    }
    tx.rollback().await?;
    Ok(Fleet {
        rows,
        kill_switch: install.kill_switch,
        local_time: install.local_time(now),
    })
}

/// Run the router over `fleet` for `job`, with `allows` the asking agent's
/// allow-list (every printer for a person).
fn run(
    fleet: &Fleet,
    job: &JobAsk,
    queued_by_person: bool,
    exclude: Option<&PrinterId>,
    allows: &dyn Fn(&PrinterId) -> bool,
) -> Route {
    let inputs: Vec<PrinterIn<'_>> = fleet
        .rows
        .iter()
        .map(|r| PrinterIn {
            printer_id: &r.ctx.printer_id,
            name: &r.ctx.name,
            settings: &r.ctx.settings,
            state: &r.ctx.state,
            bridge_online: r.online,
            identity_held: r.identity_held,
            allowed: allows(&r.ctx.printer_id),
            jobs_ahead: r.jobs_ahead,
            last_finished_at: r.last_finished_at,
            profile_sha256: r.profile.clone(),
        })
        .collect();
    routing::route(
        &Ask {
            job,
            queued_by_person,
            exclude,
            kill_switch: fleet.kill_switch,
            local_time: fleet.local_time,
        },
        &inputs,
    )
}

/// A sliced job as routing sees it.
fn sliced_ask(row: &JobRow) -> JobAsk {
    let f = &row.facts;
    JobAsk::Sliced {
        material: f.material.clone().unwrap_or_else(|| "unknown".into()),
        nozzle_c: f.nozzle_c,
        bed_c: f.bed_c,
        extents_mm: f.extents_mm,
        nozzle_diameter_mm: f.nozzle_diameter_mm,
        profile_sha256: row
            .slice_profile_sha256
            .as_deref()
            .and_then(|h| Sha256Hex::parse(h).ok()),
        own_printer: row.printer_id.clone(),
    }
}

/// The allow-list of whoever the job is routed for, as they stand now: a
/// person reaches every printer; an agent its grant's list; anyone else
/// none.
fn allows_actor(actor: &Actor) -> Box<dyn Fn(&PrinterId) -> bool + Send + Sync> {
    match actor {
        Actor::Person { .. } => Box::new(|_| true),
        Actor::Agent(grant) => {
            let grant = grant.clone();
            Box::new(move |p| grant.allows_printer(p))
        }
        _ => Box::new(|_| false),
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

/// `GET /v1/jobs/{job_id}/route` (`view`): what the router would choose for
/// `job` now, changing nothing. A job Refab sliced is ranked with the same
/// slicing profile; a job not sliced yet as a model; uploaded G-code has
/// only its own printer.
pub async fn for_job(app: &AppState, who: &Principal, job: &JobId) -> Result<Route, ServiceError> {
    require(who, GrantScope::View)?;
    let row = super::load(app, job).await?;
    let sliced = crate::slicing::sliced_with(app, job).await?;
    let ask = match row.state {
        JobState::Draft | JobState::Slicing => JobAsk::Model {
            material: sliced.as_ref().map(|(_, m, _)| m.clone()),
            size_mm: None,
        },
        _ => sliced_ask(&row),
    };
    let fleet = fleet(app, Some(job), sliced.as_ref()).await?;
    Ok(run(
        &fleet,
        &ask,
        row.queued_by.kind == "person",
        None,
        &|p| who.reaches(p),
    ))
}

/// The same for a model file not queued yet (`pick_best_printer` with a
/// `file_id`): where it would go with `printer: "best"`.
pub async fn for_file(
    app: &AppState,
    who: &Principal,
    file_id: &str,
) -> Result<Route, ServiceError> {
    require(who, GrantScope::View)?;
    let file = crate::files::get_file(app, who, file_id).await?;
    let size_mm = crate::slicing::model_size(app, who, &file).await?;
    let fleet = fleet(app, None, None).await?;
    Ok(run(
        &fleet,
        &JobAsk::Model {
            material: None,
            size_mm,
        },
        matches!(who, Principal::Person(_)),
        None,
        &|p| who.reaches(p),
    ))
}

/// Pick the best printer for a model before it is sliced (`queue_job` and
/// `slice` with `printer: "best"`). With none, `no_printer_available` with
/// each printer `who` may see and why, and nothing is made.
pub(crate) async fn pick_for_model(
    app: &AppState,
    who: &Principal,
    file: &FileRecord,
    material: Option<&str>,
) -> Result<PrinterId, ServiceError> {
    let size_mm = crate::slicing::model_size(app, who, file).await?;
    let fleet = fleet(app, None, None).await?;
    if fleet.kill_switch {
        return Err(suspended());
    }
    let route = run(
        &fleet,
        &JobAsk::Model {
            material: material.map(str::to_owned),
            size_mm,
        },
        matches!(who, Principal::Person(_)),
        None,
        &|p| who.reaches(p),
    );
    route.printer_id.clone().ok_or_else(|| no_printer(&route))
}

fn routed_entry(
    by: ActorRef,
    job: &JobId,
    from: Option<&PrinterId>,
    to: &PrinterId,
    reason: &str,
) -> Entry {
    Entry::new(by, "job.routed", Outcome::Ok)
        .printer(to)
        .subject(job.as_str())
        .detail(json!({"from": from, "to": to, "reason": reason}))
}

/// A job the router just placed (made with `printer: "best"`): `routing:
/// best`, `routed.reason: picked`, logged as `job.routed`.
pub(crate) async fn mark_picked(
    app: &AppState,
    job: &JobId,
    by: ActorRef,
) -> Result<(), ServiceError> {
    let now = app.clock.now().unix_seconds();
    let mut tx = app.db.write().await?;
    let row = store::load(&mut tx, job).await?;
    sqlx::query(
        "UPDATE jobs SET routing = 'best', routed_at = ?, routed_from = NULL,
                routed_reason = 'picked'
         WHERE job_id = ?",
    )
    .bind(now)
    .bind(job.as_str())
    .execute(&mut *tx)
    .await?;
    activity::record(
        &mut tx,
        routed_entry(by, job, None, &row.printer_id, "picked"),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// `request_print` with `printer: "best"` on a `ready` job: move it first
/// to a printer with the same slicing profile and fewer jobs ahead (or any
/// such printer when its own can no longer take it), and mark it `routing:
/// best`. Nothing moves for a job that is not `ready`
/// (`job_not_ready`) or made from uploaded G-code (`routing_needs_a_model`).
pub(crate) async fn best_at_request(
    app: &AppState,
    who: &Principal,
    job: &JobId,
) -> Result<(), ServiceError> {
    require(who, GrantScope::Print)?;
    let row = super::load(app, job).await?;
    if row.state != JobState::Ready {
        return Err(ServiceError::Conflict {
            code: "job_not_ready",
            message: format!(
                "the job is {}, not ready",
                super::machine::state_name(row.state)
            ),
        });
    }
    if row.slice_profile_sha256.is_none() {
        return Err(needs_a_model());
    }
    let sliced = crate::slicing::sliced_with(app, job).await?;
    let fleet = fleet(app, Some(job), sliced.as_ref()).await?;
    let route = run(
        &fleet,
        &sliced_ask(&row),
        row.queued_by.kind == "person",
        None,
        &|p| who.reaches(p),
    );
    let here = route
        .candidates
        .iter()
        .find(|c| c.printer_id == row.printer_id);
    let to = route
        .candidates
        .first()
        .filter(|c| c.eligible && c.printer_id != row.printer_id)
        .filter(|c| here.is_none_or(|h| !h.eligible || c.jobs_ahead < h.jobs_ahead))
        .map(|c| c.printer_id.clone());
    let now = app.clock.now().unix_seconds();
    let by = ActorRef::from(who);
    let mut tx = app.db.write().await?;
    // Read again inside the write: only a job still `ready` moves.
    let row = store::load(&mut tx, job).await?;
    if row.state != JobState::Ready {
        tx.rollback().await?;
        return Ok(());
    }
    let target = to.as_ref().unwrap_or(&row.printer_id);
    sqlx::query(
        "UPDATE jobs SET routing = 'best', printer_id = ?, routed_at = ?,
                routed_from = ?, routed_reason = 'picked'
         WHERE job_id = ?",
    )
    .bind(target.as_str())
    .bind(now)
    .bind(to.as_ref().map(|_| row.printer_id.as_str()))
    .bind(job.as_str())
    .execute(&mut *tx)
    .await?;
    let from = to.as_ref().map(|_| &row.printer_id);
    activity::record(&mut tx, routed_entry(by, job, from, target, "picked")).await?;
    tx.commit().await?;
    Ok(())
}

// --- Re-routing ------------------------------------------------------------

/// Why `row`'s printer can no longer run it (job-lifecycle spec, "Routing
/// (M2)"), or `None`.
async fn cannot_run(
    app: &AppState,
    row: &JobRow,
    now: i64,
) -> Result<Option<&'static str>, ServiceError> {
    let mut tx = app.db.read().await?;
    let ctx = facts::printer_ctx(&mut tx, &row.printer_id).await;
    let ctx = match ctx {
        Ok(Some(c)) => c,
        Ok(None) => {
            tx.rollback().await?;
            return Ok(Some("printer_removed"));
        }
        // Settings that break a rule: a person fixes them; nothing moves.
        Err(_) => {
            tx.rollback().await?;
            return Ok(None);
        }
    };
    let seen: Option<(Option<i64>,)> =
        sqlx::query_as("SELECT last_seen_at FROM devices WHERE device_id = ?")
            .bind(ctx.device_id.as_str())
            .fetch_optional(&mut *tx)
            .await?;
    let reported: Option<(i64,)> =
        sqlx::query_as("SELECT updated_at FROM printer_shadow WHERE printer_id = ?")
            .bind(row.printer_id.as_str())
            .fetch_optional(&mut *tx)
            .await?;
    let identity_held = crate::fleet::network::identity_check(&mut tx, &row.printer_id).await?;
    tx.rollback().await?;
    let s: &ResolvedPrinter = &ctx.settings;
    if !s.identity.enabled {
        return Ok(Some("printer_disabled"));
    }
    let long_ago = |at: Option<i64>| at.is_none_or(|t| now - t >= OFFLINE_FOR_S);
    if !online(app, &ctx) && long_ago(seen.and_then(|(t,)| t)) {
        return Ok(Some("printer_offline"));
    }
    match &ctx.state {
        PrinterState::Offline if long_ago(reported.map(|(t,)| t)) => {
            return Ok(Some("printer_offline"));
        }
        PrinterState::Error { .. } => return Ok(Some("printer_error")),
        PrinterState::Paused { reason } if reason.is_fault() => return Ok(Some("needs_person")),
        _ => {}
    }
    if identity_held {
        return Ok(Some("needs_person"));
    }
    let accepts = match s.queue.accept {
        refab_config::QueueAccept::Yes => true,
        refab_config::QueueAccept::OnlyMine => row.queued_by.kind == "person",
        _ => false,
    };
    Ok((!accepts).then_some("not_accepting"))
}

fn reason_words(reason: &str) -> &'static str {
    match reason {
        "printer_removed" => "was removed",
        "printer_disabled" => "is turned off in Refab",
        "printer_offline" => "is offline",
        "printer_error" => "is in an error state",
        "needs_person" => "needs a person",
        "not_accepting" => "is not accepting jobs",
        _ => "cannot run it",
    }
}

/// A printer's display name, or its ID when it is gone.
pub(crate) async fn printer_name(
    app: &AppState,
    printer: &PrinterId,
) -> Result<String, ServiceError> {
    let mut tx = app.db.read().await?;
    let n: Option<(String,)> = sqlx::query_as(concat!(
        "SELECT ",
        crate::fleet::display_name_sql!(),
        " FROM printers p WHERE p.printer_id = ?"
    ))
    .bind(printer.as_str())
    .fetch_optional(&mut *tx)
    .await?;
    tx.rollback().await?;
    Ok(n.map_or_else(|| printer.to_string(), |(n,)| n))
}

/// Re-route one job if its printer can no longer run it. Returns the
/// printer it moved to, if it moved.
pub(crate) async fn reroute_one(
    app: &AppState,
    row: &JobRow,
) -> Result<Option<PrinterId>, ServiceError> {
    // Only a job that asked for the best printer, not held, while it waits
    // for approval or in the queue. Never once delivering or later.
    if row.routing != "best"
        || row.held
        || !matches!(row.state, JobState::AwaitingApproval | JobState::Queued)
    {
        return Ok(None);
    }
    let now = app.clock.now().unix_seconds();
    let Some(why) = cannot_run(app, row, now).await? else {
        if row.waiting_for.is_some() {
            sqlx::query("UPDATE jobs SET waiting_for = NULL WHERE job_id = ?")
                .bind(row.job_id.as_str())
                .execute(app.db.pool())
                .await?;
        }
        return Ok(None);
    };
    // Never re-sliced: only a printer with the same slicing profile.
    if row.slice_profile_sha256.is_none() {
        return Ok(None);
    }
    let actor = facts::requester(app, row).await?;
    let sliced = crate::slicing::sliced_with(app, &row.job_id).await?;
    let fleet = fleet(app, Some(&row.job_id), sliced.as_ref()).await?;
    let allows = allows_actor(&actor);
    let route = run(
        &fleet,
        &sliced_ask(row),
        row.queued_by.kind == "person",
        Some(&row.printer_id),
        allows.as_ref(),
    );
    let Some(to) = route.printer_id else {
        if row.waiting_for.is_none() {
            sqlx::query("UPDATE jobs SET waiting_for = 'printer' WHERE job_id = ?")
                .bind(row.job_id.as_str())
                .execute(app.db.pool())
                .await?;
        }
        return Ok(None);
    };
    let Some(ctx) = fleet
        .rows
        .into_iter()
        .map(|r| r.ctx)
        .find(|c| c.printer_id == to)
    else {
        return Ok(None);
    };
    move_job(app, row, &actor, &ctx, why).await?;
    Ok(Some(to))
}

/// Move `row` to `ctx`'s printer because of `why`. A queued job under
/// auto-approve whose standing decision allows it on the new printer stays
/// queued at the end of that queue; every other moved job asks for
/// approval again on the new printer (`approval_printer_changed`).
async fn move_job(
    app: &AppState,
    row: &JobRow,
    actor: &Actor,
    ctx: &PrinterCtx,
    why: &'static str,
) -> Result<(), ServiceError> {
    let old_name = printer_name(app, &row.printer_id).await?;
    let mut need = None;
    let standing = if row.state == JobState::Queued {
        // The standing decision is taken again, for the new printer.
        let action = Action::Start(StartRequest {
            job: runtime::job_facts(row),
            human_approval: None,
        });
        let d = super::decide(app, actor, Some(&ctx.printer_id), Some(ctx), &action).await?;
        if let PolicyOutcome::NeedsHuman(r) = &d.outcome {
            need = Some(r.to_string());
        }
        matches!(d.outcome, PolicyOutcome::Allow(Grounds::Standing { .. }))
    } else {
        false
    };
    let words = reason_words(why);
    let mut message = format!(
        "Moved from {old_name} to {} because {old_name} {words}; a person approves it on {}",
        ctx.name, ctx.name
    );
    if let Some(n) = &need {
        message.push_str(&format!(": {n}"));
    }
    let now = app.clock.now().unix_seconds();
    let mut tx = app.db.write().await?;
    // Read again inside the write: only a job still waiting moves.
    let fresh = store::load(&mut tx, &row.job_id).await?;
    if fresh.printer_id != row.printer_id
        || fresh.held
        || !matches!(fresh.state, JobState::AwaitingApproval | JobState::Queued)
        || fresh.state != row.state
    {
        tx.rollback().await?;
        return Ok(());
    }
    sqlx::query(
        "UPDATE jobs SET printer_id = ?1, routed_at = ?2, routed_from = ?3, routed_reason = ?4,
                waiting_for = NULL, approved_by_user = NULL, approved_by_id = NULL,
                approved_at = NULL, bed_clear_by_user = NULL, bed_clear_at = NULL,
                approved_printer_id = CASE WHEN ?5 THEN ?1 ELSE NULL END,
                approved_gcode_sha256 = CASE WHEN ?5 THEN gcode_sha256 ELSE NULL END,
                approval_code = CASE WHEN ?5 THEN NULL ELSE approval_code END,
                approval_message = CASE WHEN ?5 THEN NULL ELSE approval_message END,
                queue_seq = CASE WHEN ?5 THEN NULL ELSE queue_seq END
         WHERE job_id = ?6",
    )
    .bind(ctx.printer_id.as_str())
    .bind(now)
    .bind(row.printer_id.as_str())
    .bind(why)
    .bind(standing)
    .bind(row.job_id.as_str())
    .execute(&mut *tx)
    .await?;
    let system = ActorRef::system();
    let request = if standing {
        store::transition(
            &mut tx,
            &row.job_id,
            &Change::new(Event::RerouteQueued, system.clone()).reason(&message),
            now,
        )
        .await?;
        None
    } else {
        super::expire_pending_because(&mut tx, &row.job_id, now, "rerouted").await?;
        store::transition(
            &mut tx,
            &row.job_id,
            &Change::new(Event::Reroute, system.clone()),
            now,
        )
        .await?;
        let current = store::load(&mut tx, &row.job_id).await?;
        let (id, name) = super::open_request_in(
            &mut tx,
            &current,
            "approval_printer_changed",
            &message,
            &system,
            now,
        )
        .await?;
        Some((current, id, name))
    };
    activity::record(
        &mut tx,
        routed_entry(
            system,
            &row.job_id,
            Some(&row.printer_id),
            &ctx.printer_id,
            why,
        ),
    )
    .await?;
    tx.commit().await?;
    notifications::notify(
        app,
        NewEvent::new(
            EventKind::JobRerouted,
            format!("{} moved to {}: {old_name} {words}", row.name, ctx.name),
        )
        .detail(format!("Moved from {old_name}"))
        .job(&row.job_id, &ctx.printer_id),
    )
    .await;
    if let Some((current, id, name)) = request {
        super::notify_awaiting(app, &current, &id, name.as_deref(), &message).await;
    }
    super::wake(app, &ctx.printer_id);
    super::wake(app, &row.printer_id);
    Ok(())
}

/// Check every job that may be re-routed (job-lifecycle spec, "Routing
/// (M2)"). Nothing is routed while the kill switch is engaged.
pub async fn sweep(app: &AppState) -> Result<(), ServiceError> {
    let mut tx = app.db.read().await?;
    let engaged = crate::kill_switch::engaged(&mut tx).await?;
    let rows = if engaged {
        Vec::new()
    } else {
        store::in_states(&mut tx, &[JobState::AwaitingApproval, JobState::Queued]).await?
    };
    tx.rollback().await?;
    for row in rows.iter().filter(|r| r.routing == "best" && !r.held) {
        if let Err(e) = reroute_one(app, row).await {
            tracing::error!(job_id = %row.job_id, error = %e, "re-route check");
        }
    }
    Ok(())
}
