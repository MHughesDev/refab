//! The job runtime: the wiring between the job state machine and the Device
//! Hub (architecture "Agent starts a print"; job-lifecycle spec, "Rules";
//! ADR-0003, ADR-0015, ADR-0016).
//!
//! One task per printer runs its queue, so a printer has at most one job on
//! it at a time, in queue order, whoever queued it. The task wakes on a
//! service's request, on a bridge report (`Hub::subscribe`) and on an ack or
//! result of the job's open command. Each pass:
//! 1. if a job is on the printer, it waits for it (or, in
//!    `awaiting_bed_clear`, starts it once a person confirmed);
//! 2. otherwise it takes the next queued job that is not held, and only if
//!    the bridge is connected and the printer reports `idle`, checks it
//!    against the policy as it stands now (refused → `failed`; a person
//!    needed → `awaiting_approval`);
//! 3. sends `job.prepare` with a signed loopback URL (`delivering`);
//! 4. once the bridge has the file: asks a person to confirm the bed is
//!    clear if the printer requires it (never a rule), checks the policy
//!    and that the printer is idle again, mints the approval token bound to
//!    device, printer, job and G-code hash (life at most 10 minutes) and
//!    sends `job.start` (`starting`).
//!
//! Every command is new: a fresh ID, expiry and token from the hub and the
//! mint. A command is never sent twice: a retryable rejection (or a
//! `duplicate` or `expired` ack, "not run") returns the job to `queued`
//! for a fresh command later; no ack by expiry is `not_delivered`, never
//! retried. Acks are matched by the job's one open command, so an old
//! command's ack never moves a job.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use refab_policy::{Action, Decision, Grounds, HumanApproval, JobFacts, PrinterFacts, PrinterRef};
use refab_protocol::commands::{JobPrepare, JobRef, JobResume, JobStart};
use refab_protocol::events::{PauseReason, PrinterSnapshot, PrinterState};
use refab_protocol::token::{Approval, ApprovalClaims, ApprovalToken, BedClear};
use refab_protocol::{
    AckStatus, BridgeBody, CommandBody, JobId, MessageId, Outcome, PrinterId, TokenId, UserId,
};
use serde_json::json;
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::auto_approve::{self, EndReason};
use super::facts::{self, PrinterCtx};
use super::machine::Event;
use super::store::{self, Change, JobRow};
use super::{JobState, policy};
use crate::activity::{self, ActorRef, Entry, Outcome as ActOutcome};
use crate::db::from_epoch;
use crate::error::ServiceError;
use crate::hub::{Delivery, DispatchError, Hub, LiveEvent};
use crate::notifications::{self, EventKind, NewEvent};
use crate::state::AppState;

/// How long a per-print bed-clear confirmation stays fresh (jobs-api spec,
/// "Bed-clear at start time").
pub const BED_CLEAR_FRESH_S: i64 = 120;

/// After a retryable rejection, the next try waits this long unless the
/// printer reports `idle` again first.
pub const RETRY_AFTER: Duration = Duration::from_secs(15);

enum Msg {
    Wake,
    Live(BridgeBody),
    Snapshot(PrinterSnapshot),
    Delivery(MessageId, Delivery),
}

/// The job runtime. Build it with [`Runtime::start`] once the hub runs.
pub struct Runtime {
    app: AppState,
    hub: Arc<Hub>,
    runners: Mutex<HashMap<PrinterId, mpsc::UnboundedSender<Msg>>>,
    /// The `job.pause` last sent for each job, so a repeat while it is still
    /// open sends nothing more (jobs-api spec, "Pause"). Held across the
    /// check and the send, so two pauses at once send one command.
    pauses: tokio::sync::Mutex<HashMap<JobId, MessageId>>,
    /// Asks the re-route sweep to run now.
    reroute_kick: Arc<tokio::sync::Notify>,
    me: std::sync::Weak<Runtime>,
}

impl std::fmt::Debug for Runtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runtime").finish_non_exhaustive()
    }
}

fn system() -> ActorRef {
    ActorRef::system()
}

fn bridge(ctx: &PrinterCtx) -> ActorRef {
    ActorRef {
        kind: "bridge",
        id: Some(ctx.device_id.to_string()),
    }
}

fn pause_text(reason: PauseReason) -> String {
    match reason {
        PauseReason::Command => "command".into(),
        other => format!(
            "fault:{}",
            serde_json::to_value(other)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "error".into())
        ),
    }
}

fn fault_words(reason: PauseReason) -> &'static str {
    match reason {
        PauseReason::Command => "paused",
        PauseReason::Runout => "the filament ran out",
        PauseReason::Thermal => "a thermal warning",
        PauseReason::Error => "a printer error",
        PauseReason::FailedPrint => "failed-print detection",
        PauseReason::Interrupted => "the USB print was interrupted (bridge restart or sleep)",
        PauseReason::Panel => "it was paused on the printer itself",
    }
}

/// The token's lifetime: the printer's command lifetime, at most 10 min;
/// a standing token's at most 120 s (ADR-0047).
fn token_life_s(ctx: &PrinterCtx, approval: &Approval) -> i64 {
    let life = (ctx.settings.command_lifetime().as_secs() as i64).clamp(1, 600);
    match approval {
        Approval::Standing { .. } => life.min(auto_approve::STANDING_LIFE_S),
        Approval::Human { .. } => life,
    }
}

/// Had the job started on the printer (`starting`, `printing`, `paused`)?
/// A failure or cancel from here ends auto-approve (ADR-0047).
pub(crate) fn started(state: JobState) -> bool {
    matches!(
        state,
        JobState::Starting | JobState::Printing | JobState::Paused
    )
}

/// Is the job's per-print bed-clear confirmation fresh at `now`?
pub(crate) fn bed_clear_fresh(job: &JobRow, now: i64) -> bool {
    job.bed_clear_by_user.is_some()
        && job
            .bed_clear_at
            .is_some_and(|at| at <= now && now - at <= BED_CLEAR_FRESH_S)
}

/// The policy's facts about a job.
pub(crate) fn job_facts(job: &JobRow) -> JobFacts {
    let f = &job.facts;
    JobFacts {
        job_id: job.job_id.clone(),
        material: f.material.clone().unwrap_or_else(|| "unknown".into()),
        nozzle_c: f.nozzle_c,
        bed_c: f.bed_c,
        // An unknown estimate stays unknown: auto-approve does not hold.
        duration_s: f.estimated_s,
        extents_mm: f
            .extents_mm
            .map(|[x, y, z]| refab_config::BuildVolume { x, y, z }),
        nozzle_diameter_mm: f.nozzle_diameter_mm,
    }
}

/// The person's approval stored on the job, if any.
fn stored_approval(job: &JobRow) -> Option<HumanApproval> {
    Some(HumanApproval {
        by_user: UserId::parse(job.approved_by_user.as_deref()?).ok()?,
        at: from_epoch(job.approved_at?),
    })
}

/// What a start check decided.
enum Verdict {
    /// Go ahead with a person's approval.
    Go,
    /// The job was failed or sent back for approval.
    Stopped,
}

impl Runtime {
    /// Start the runtime for `app` on `hub`: close the books on jobs a
    /// previous run left mid-delivery, follow the hub's reports, and wake
    /// every printer with work.
    pub async fn start(app: &AppState, hub: Arc<Hub>) -> Result<Arc<Runtime>, String> {
        let rt = Arc::new_cyclic(|me| Runtime {
            app: app.clone(),
            hub: hub.clone(),
            runners: Mutex::new(HashMap::new()),
            pauses: tokio::sync::Mutex::new(HashMap::new()),
            reroute_kick: Arc::new(tokio::sync::Notify::new()),
            me: me.clone(),
        });
        rt.recover().await.map_err(|e| e.to_string())?;
        // An acknowledgment reaching 7 days turns auto-approve off, checked
        // every minute (and before each start).
        let sweeper = app.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(Duration::from_secs(60));
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                every.tick().await;
                if let Err(e) = auto_approve::sweep(&sweeper).await {
                    tracing::error!(error = %e, "auto-approve expiry sweep");
                }
            }
        });
        // Re-routing (ADR-0046): every 30 s, and after a queue pass.
        let rerouter = app.clone();
        let kick = rt.reroute_kick.clone();
        tokio::spawn(async move {
            let mut every = tokio::time::interval(super::route::SWEEP_EVERY);
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = every.tick() => {}
                    () = kick.notified() => {}
                }
                if let Err(e) = super::route::sweep(&rerouter).await {
                    tracing::error!(error = %e, "re-route sweep");
                }
            }
        });
        let mut live = hub.subscribe();
        let router = rt.clone();
        tokio::spawn(async move {
            use tokio::sync::broadcast::error::RecvError;
            loop {
                match live.recv().await {
                    Ok(LiveEvent::Bridge {
                        printer_id: Some(p),
                        body,
                        ..
                    }) => router.send(&p, Msg::Live(body)),
                    Ok(LiveEvent::Bridge {
                        printer_id: None,
                        body: BridgeBody::StateSnapshot(s),
                        ..
                    }) => {
                        for p in s.printers {
                            let id = p.printer_id.clone();
                            router.send(&id, Msg::Snapshot(p));
                        }
                    }
                    Ok(_) => {}
                    Err(RecvError::Lagged(n)) => {
                        tracing::warn!(missed = n, "job runtime fell behind the hub; re-reading");
                        router.wake_all().await;
                    }
                    Err(RecvError::Closed) => break,
                }
            }
        });
        rt.wake_all().await;
        Ok(rt)
    }

    /// The hub.
    pub fn hub(&self) -> &Arc<Hub> {
        &self.hub
    }

    /// Run `printer`'s queue now.
    pub fn wake(&self, printer: &PrinterId) {
        self.send(printer, Msg::Wake);
    }

    /// Wake every printer that has a job not in a final state.
    pub async fn wake_all(&self) {
        let printers: Result<Vec<(String,)>, sqlx::Error> = sqlx::query_as(
            "SELECT DISTINCT printer_id FROM jobs
             WHERE state NOT IN ('completed', 'failed', 'cancelled', 'not_delivered')",
        )
        .fetch_all(self.app.db.pool())
        .await;
        match printers {
            Ok(rows) => {
                for (p,) in rows {
                    if let Ok(p) = PrinterId::parse(&p) {
                        self.wake(&p);
                    }
                }
            }
            Err(e) => tracing::error!(error = %e, "cannot list printers with jobs"),
        }
    }

    fn send(&self, printer: &PrinterId, msg: Msg) {
        let mut runners = self.runners.lock().unwrap_or_else(|e| e.into_inner());
        let tx = runners.entry(printer.clone()).or_insert_with(|| {
            let (tx, rx) = mpsc::unbounded_channel();
            if let Some(me) = self.me.upgrade() {
                tokio::spawn(me.run(printer.clone(), rx));
            }
            tx
        });
        let _ = tx.send(msg);
    }

    async fn run(self: Arc<Self>, printer: PrinterId, mut rx: mpsc::UnboundedReceiver<Msg>) {
        let mut retry_at: Option<Instant> = None;
        while let Some(msg) = rx.recv().await {
            let result = match msg {
                Msg::Wake => Ok(()),
                Msg::Live(body) => self.on_live(&printer, body, &mut retry_at).await,
                Msg::Snapshot(s) => {
                    match self
                        .on_interrupted(&printer, s.local_settings.interrupted_at)
                        .await
                    {
                        Ok(()) => {
                            self.on_state(&printer, &s.state, s.job_id.as_ref(), &mut retry_at)
                                .await
                        }
                        Err(e) => Err(e),
                    }
                }
                Msg::Delivery(cmd, d) => self.on_delivery(&printer, &cmd, d, &mut retry_at).await,
            };
            if let Err(e) = result {
                tracing::error!(printer_id = %printer, error = %e, "job runtime");
            }
            if let Err(e) = self.step(&printer, &mut retry_at).await {
                tracing::error!(printer_id = %printer, error = %e, "job runtime");
            }
            self.reroute_kick.notify_one();
        }
    }

    fn now(&self) -> i64 {
        self.app.clock.now().unix_seconds()
    }

    async fn ctx(&self, printer: &PrinterId) -> Result<Option<PrinterCtx>, ServiceError> {
        let mut tx = self.app.db.read().await?;
        let ctx = facts::printer_ctx(&mut tx, printer).await;
        tx.rollback().await?;
        ctx
    }

    /// Apply one change to a job in its own transaction.
    async fn change(
        &self,
        job: &JobId,
        change: Change,
    ) -> Result<(JobState, JobState), ServiceError> {
        let mut tx = self.app.db.write().await?;
        let r = store::transition(&mut tx, job, &change, self.now()).await?;
        tx.commit().await?;
        Ok(r)
    }

    async fn notify(&self, kind: EventKind, job: &JobRow, title: String, detail: Option<String>) {
        let mut e = NewEvent::new(kind, title).job(&job.job_id, &job.printer_id);
        e.detail = detail;
        notifications::notify(&self.app, e).await;
    }

    /// Fail a job and tell the user (and, through the job, the agent).
    async fn fail(
        &self,
        job: &JobRow,
        ctx: Option<&PrinterCtx>,
        actor: ActorRef,
        reason: String,
    ) -> Result<(), ServiceError> {
        self.change(&job.job_id, Change::new(Event::Fail, actor).reason(&reason))
            .await?;
        // A print that failed after it started ends auto-approve.
        if started(job.state) {
            auto_approve::end(&self.app, &job.printer_id, EndReason::JobFailed).await?;
        }
        let on = ctx.map_or_else(String::new, |c| format!(" on {}", c.name));
        self.notify(
            EventKind::JobFailed,
            job,
            format!("{} failed{on}", job.name),
            Some(reason),
        )
        .await;
        Ok(())
    }

    /// Close the books on jobs a previous run left mid-delivery: a start
    /// that may have run is `not_delivered`; a delivery that had not started
    /// anything goes back to the queue (a fresh command later).
    async fn recover(&self) -> Result<(), ServiceError> {
        let mut tx = self.app.db.write().await?;
        let jobs = store::in_states(
            &mut tx,
            &[
                JobState::Delivering,
                JobState::AwaitingBedClear,
                JobState::Starting,
            ],
        )
        .await?;
        let now = self.now();
        for job in jobs {
            let change = if job.state == JobState::Starting {
                Change::new(Event::NotDelivered, system())
                    .reason("the server restarted before the bridge answered the start")
            } else {
                Change::new(Event::Requeue, system()).reason("the server restarted")
            };
            store::transition(&mut tx, &job.job_id, &change, now).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Check a start against the policy as it stands now, for the job's
    /// requester, with the person's approval stored on the job.
    async fn decide_start(&self, ctx: &PrinterCtx, job: &JobRow) -> Result<Decision, ServiceError> {
        let actor = facts::requester(&self.app, job).await?;
        let mut tx = self.app.db.read().await?;
        let install = facts::install_facts(&mut tx, self.app.clock.now()).await?;
        let standing_starts_24h =
            auto_approve::standing_starts_24h(&mut tx, &ctx.printer_id, self.now()).await?;
        tx.rollback().await?;
        let action = Action::Start(refab_policy::StartRequest {
            job: job_facts(job),
            human_approval: stored_approval(job),
        });
        let printer = PrinterRef::OnInstall(PrinterFacts {
            printer_id: &ctx.printer_id,
            settings: &ctx.settings,
            local: &ctx.local,
            state: &ctx.state,
            standing_starts_24h,
        });
        Ok(policy::decide_and_log(&self.app, &actor, &install, printer, &action).await)
    }

    /// The check before a delivery: go, or fail / ask a person.
    async fn check_queued(&self, ctx: &PrinterCtx, job: &JobRow) -> Result<Verdict, ServiceError> {
        // The approval is bound to a printer and a G-code (ADR-0046): a job
        // on another printer, or with another G-code, than its approval's
        // asks again before anything is sent.
        if !job.approval_bound_here() {
            super::ask_approval(
                &self.app,
                job,
                "approval_printer_changed",
                &format!(
                    "{} is now on {}, not the printer or G-code it was approved for; a person approves it on {}",
                    job.name, ctx.name, ctx.name
                ),
                system(),
            )
            .await?;
            return Ok(Verdict::Stopped);
        }
        let decision = self.decide_start(ctx, job).await?;
        match decision.outcome {
            refab_policy::Outcome::Allow(Grounds::Person { .. }) => {
                if self.approval_withdrawn(ctx, job).await? {
                    return Ok(Verdict::Stopped);
                }
                Ok(Verdict::Go)
            }
            refab_policy::Outcome::Allow(Grounds::Standing { .. }) => Ok(Verdict::Go),
            refab_policy::Outcome::Refuse(r) => {
                self.fail(job, Some(ctx), system(), format!("refused: {r}"))
                    .await?;
                Ok(Verdict::Stopped)
            }
            refab_policy::Outcome::NeedsHuman(r) => {
                super::ask_approval(&self.app, job, r.code(), &r.to_string(), system()).await?;
                Ok(Verdict::Stopped)
            }
            refab_policy::Outcome::Allow(_) => {
                super::ask_approval(
                    &self.app,
                    job,
                    "approval_required",
                    "a person approves this print",
                    system(),
                )
                .await?;
                Ok(Verdict::Stopped)
            }
        }
    }

    /// Was the person's approval stored on the job given from a phone that
    /// has been removed since? Then it is withdrawn (safety policy, "A
    /// removed phone's approval"): nothing is minted or sent, the job goes
    /// back to `awaiting_approval` (`approver_removed`) through `queued`,
    /// and `job.approval_withdrawn` is logged. `true` when it was.
    async fn approval_withdrawn(
        &self,
        ctx: &PrinterCtx,
        job: &JobRow,
    ) -> Result<bool, ServiceError> {
        let Some(approval) = stored_approval(job) else {
            return Ok(false);
        };
        if facts::person_still_paired(&self.app, &approval.by_user).await? {
            return Ok(false);
        }
        activity::record_alone(
            &self.app.db,
            Entry::new(system(), "job.approval_withdrawn", ActOutcome::Ok)
                .printer(&ctx.printer_id)
                .subject(job.job_id.as_str())
                .detail(json!({
                    "reason": "approver_removed",
                    "approved_by_user": approval.by_user,
                    "state": super::machine::state_name(job.state),
                })),
        )
        .await?;
        if job.state != JobState::Queued {
            self.change(
                &job.job_id,
                Change::new(Event::Requeue, system())
                    .reason("the phone that approved it was removed".to_owned()),
            )
            .await?;
        }
        super::ask_approval(
            &self.app,
            job,
            "approver_removed",
            &format!(
                "the phone that approved {} was removed; a person approves it again",
                job.name
            ),
            system(),
        )
        .await?;
        Ok(true)
    }

    /// Was the job's bed-clear confirmation given from a phone that has been
    /// removed since? Then it is withdrawn, as a removed phone's approval is
    /// (safety policy, "A removed phone's approval"): the confirmation is
    /// cleared, nothing is minted or sent, `job.bed_clear_withdrawn` is
    /// logged and a person confirms again. `true` when it was.
    async fn bed_clear_withdrawn(
        &self,
        ctx: &PrinterCtx,
        job: &JobRow,
    ) -> Result<bool, ServiceError> {
        let Some(user) = job
            .bed_clear_by_user
            .as_deref()
            .and_then(|u| UserId::parse(u).ok())
        else {
            return Ok(false);
        };
        if facts::person_still_paired(&self.app, &user).await? {
            return Ok(false);
        }
        let mut tx = self.app.db.write().await?;
        sqlx::query(
            "UPDATE jobs SET bed_clear_by_user = NULL, bed_clear_at = NULL WHERE job_id = ?",
        )
        .bind(job.job_id.as_str())
        .execute(&mut *tx)
        .await?;
        activity::record(
            &mut tx,
            Entry::new(system(), "job.bed_clear_withdrawn", ActOutcome::Ok)
                .printer(&ctx.printer_id)
                .subject(job.job_id.as_str())
                .detail(json!({
                    "reason": "confirmer_removed",
                    "confirmed_by_user": user.as_str(),
                    "state": super::machine::state_name(job.state),
                })),
        )
        .await?;
        tx.commit().await?;
        // A job still delivering is asked by the caller; one already
        // waiting is asked again here.
        if job.state == JobState::AwaitingBedClear {
            self.notify(
                EventKind::JobAwaitingBedClear,
                job,
                format!("Is the bed of {} clear?", ctx.name),
                Some(format!(
                    "the phone that confirmed the bed for {} was removed; a person confirms it again",
                    job.name
                )),
            )
            .await;
        }
        Ok(true)
    }

    /// One pass over the printer's queue.
    async fn step(
        &self,
        printer: &PrinterId,
        retry_at: &mut Option<Instant>,
    ) -> Result<(), ServiceError> {
        loop {
            // An acknowledgment 7 days old ends auto-approve before anything
            // is checked against it.
            if let Some(ctx) = self.ctx(printer).await?
                && auto_approve::end_if_expired(
                    &self.app,
                    printer,
                    ctx.settings.auto_approve.bed_clear_ack.as_ref(),
                    self.app.clock.now(),
                )
                .await?
            {
                continue;
            }
            let mut tx = self.app.db.read().await?;
            if crate::kill_switch::engaged(&mut tx).await? {
                tx.rollback().await?;
                return Ok(());
            }
            let Some(ctx) = facts::printer_ctx(&mut tx, printer).await? else {
                tx.rollback().await?;
                return Ok(());
            };
            if let Some(job) = store::on_printer(&mut tx, printer).await? {
                tx.rollback().await?;
                if job.state == JobState::AwaitingBedClear && bed_clear_fresh(&job, self.now()) {
                    self.start_job(&ctx, &job).await?;
                }
                return Ok(());
            }
            let Some(job) = store::next_queued(&mut tx, printer).await? else {
                tx.rollback().await?;
                return Ok(());
            };
            tx.rollback().await?;
            if let Some(at) = *retry_at {
                if Instant::now() < at {
                    return Ok(());
                }
                *retry_at = None;
            }
            if !self.hub.is_online(&ctx.device_id) || ctx.state != PrinterState::Idle {
                return Ok(());
            }
            match self.check_queued(&ctx, &job).await? {
                Verdict::Go => return self.deliver(&ctx, &job).await,
                Verdict::Stopped => continue,
            }
        }
    }

    fn forward(
        &self,
        printer: &PrinterId,
        command: MessageId,
        mut deliveries: mpsc::UnboundedReceiver<Delivery>,
    ) {
        let Some(me) = self.me.upgrade() else { return };
        let printer = printer.clone();
        tokio::spawn(async move {
            while let Some(d) = deliveries.recv().await {
                me.send(&printer, Msg::Delivery(command.clone(), d));
            }
        });
    }

    /// Send `job.prepare` with a signed loopback URL.
    async fn deliver(&self, ctx: &PrinterCtx, job: &JobRow) -> Result<(), ServiceError> {
        let download = crate::files::bridge_download(&self.app, &job.file_id).await?;
        if download.sha256 != job.gcode_sha256 {
            return self
                .fail(
                    job,
                    Some(ctx),
                    system(),
                    "the file changed after the job was made".into(),
                )
                .await;
        }
        let body = CommandBody::JobPrepare(JobPrepare {
            job_id: job.job_id.clone(),
            gcode_url: download.url,
            gcode_sha256: job.gcode_sha256.clone(),
            size_bytes: download.size_bytes,
        });
        let sent = self
            .hub
            .dispatch(
                &ctx.device_id,
                Some(&ctx.printer_id),
                body,
                Some(ctx.settings.command_lifetime()),
            )
            .await;
        match sent {
            Ok(d) => {
                self.change(
                    &job.job_id,
                    Change::new(Event::Deliver, system()).command(&d.command_id),
                )
                .await?;
                self.forward(&ctx.printer_id, d.command_id, d.deliveries);
                Ok(())
            }
            Err(DispatchError::NotConnected) => Ok(()),
            Err(e) => Err(ServiceError::Unavailable(e.to_string())),
        }
    }

    /// Mint the token and send `job.start`: only when the file is delivered,
    /// the printer is idle, the policy allows it with a person's approval
    /// and, if the printer requires it, a person has just confirmed the bed
    /// is clear.
    async fn start_job(&self, ctx: &PrinterCtx, job: &JobRow) -> Result<(), ServiceError> {
        let now = self.now();
        let requeue = |why: &str| Change::new(Event::Requeue, system()).reason(why.to_owned());
        if !self.hub.is_online(&ctx.device_id) || ctx.state != PrinterState::Idle {
            if job.state == JobState::Delivering {
                self.change(&job.job_id, requeue("the printer was not idle"))
                    .await?;
            }
            return Ok(());
        }
        let decision = self.decide_start(ctx, job).await?;
        let (by_user, at) = match decision.grounds().cloned() {
            // Refused at mint if the phone that approved it was removed.
            Some(Grounds::Person { .. }) if self.approval_withdrawn(ctx, job).await? => {
                return Ok(());
            }
            Some(Grounds::Person { by_user, at, .. }) => (by_user, at),
            // Auto-approve (ADR-0047): the whole policy held again just now,
            // with the facts as they are, so the standing token is minted
            // for this one start.
            Some(Grounds::Standing { ack, limits }) => {
                let bed_clear =
                    ctx.settings
                        .safety
                        .require_bed_clear
                        .then(|| BedClear::StandingAck {
                            by_user: ack.user.clone(),
                            at: ack.at,
                        });
                let approval = Approval::Standing {
                    ack_by_user: ack.user,
                    ack_at: ack.at,
                    limits,
                };
                return self.send_start(ctx, job, approval, bed_clear).await;
            }
            // No longer allowed as it was: back to the queue, where the
            // check asks a person (or fails it) with the reason.
            _ => {
                self.change(&job.job_id, requeue("checked again before the start"))
                    .await?;
                return Ok(());
            }
        };
        // The token names the person who approved this job, when they did.
        let (by_user, at) = stored_approval(job).map_or((by_user, at), |h| (h.by_user, h.at));
        let bed_clear = if ctx.settings.safety.require_bed_clear {
            if !bed_clear_fresh(job, now) || self.bed_clear_withdrawn(ctx, job).await? {
                if job.state == JobState::Delivering {
                    self.change(&job.job_id, Change::new(Event::AwaitBedClear, system()))
                        .await?;
                    self.notify(
                        EventKind::JobAwaitingBedClear,
                        job,
                        format!("Is the bed of {} clear?", ctx.name),
                        Some(format!(
                            "{} is ready to start; a person confirms the bed is clear in the app or the tray",
                            job.name
                        )),
                    )
                    .await;
                }
                return Ok(());
            }
            let user = job
                .bed_clear_by_user
                .as_deref()
                .and_then(|u| UserId::parse(u).ok())
                .ok_or_else(|| ServiceError::internal("bed-clear without a person"))?;
            Some(BedClear::Confirmed {
                by_user: user,
                at: from_epoch(job.bed_clear_at.unwrap_or(now)),
            })
        } else {
            None
        };
        self.send_start(ctx, job, Approval::Human { by_user, at }, bed_clear)
            .await
    }

    /// Mint the token and send `job.start` at once; the token is never kept.
    async fn send_start(
        &self,
        ctx: &PrinterCtx,
        job: &JobRow,
        approval: Approval,
        bed_clear: Option<BedClear>,
    ) -> Result<(), ServiceError> {
        let now = self.now();
        let requeue = |why: &str| Change::new(Event::Requeue, system()).reason(why.to_owned());
        let kind = match approval {
            Approval::Human { .. } => "human",
            Approval::Standing { .. } => "standing",
        };
        let has_bed_clear = bed_clear.is_some();
        // A token is never minted for another printer or G-code than the
        // approval's (ADR-0046): back to the queue, where the check asks a
        // person again.
        if !job.approval_bound_here() || job.printer_id != ctx.printer_id {
            self.change(
                &job.job_id,
                requeue("the approval is for another printer or G-code"),
            )
            .await?;
            return Ok(());
        }
        let token = self.mint(ctx, job, approval, bed_clear)?;
        let token_id = token.unverified_claims().token_id.clone();
        let body = CommandBody::JobStart(JobStart {
            job_id: job.job_id.clone(),
            token,
        });
        let sent = self
            .hub
            .dispatch(
                &ctx.device_id,
                Some(&ctx.printer_id),
                body,
                Some(ctx.settings.command_lifetime()),
            )
            .await;
        match sent {
            Ok(d) => {
                let mut tx = self.app.db.write().await?;
                activity::record(
                    &mut tx,
                    Entry::new(system(), "job.token_minted", ActOutcome::Ok)
                        .printer(&ctx.printer_id)
                        .subject(job.job_id.as_str())
                        .detail(json!({
                            "token_id": token_id,
                            "approval": kind,
                            "bed_clear": has_bed_clear,
                            "command_id": d.command_id,
                        })),
                )
                .await?;
                store::transition(
                    &mut tx,
                    &job.job_id,
                    &Change::new(Event::Start, system()).command(&d.command_id),
                    now,
                )
                .await?;
                // A confirmation is used by one start only.
                sqlx::query(
                    "UPDATE jobs SET bed_clear_by_user = NULL, bed_clear_at = NULL WHERE job_id = ?",
                )
                .bind(job.job_id.as_str())
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;
                self.forward(&ctx.printer_id, d.command_id, d.deliveries);
                Ok(())
            }
            Err(DispatchError::NotConnected) => {
                self.change(&job.job_id, requeue("the bridge was not connected"))
                    .await?;
                Ok(())
            }
            Err(e) => Err(ServiceError::Unavailable(e.to_string())),
        }
    }

    /// An approval token for this job on this printer: bound to the device,
    /// printer, job and G-code hash, life at most 10 minutes. Never logged.
    pub(crate) fn mint(
        &self,
        ctx: &PrinterCtx,
        job: &JobRow,
        approval: Approval,
        bed_clear: Option<BedClear>,
    ) -> Result<ApprovalToken, ServiceError> {
        let issued_at = self.app.clock.now();
        let expires_at = issued_at
            .checked_add_seconds(token_life_s(ctx, &approval))
            .ok_or_else(|| ServiceError::internal("time out of range"))?;
        let claims = ApprovalClaims {
            token_id: TokenId::parse(&crate::ids::new_id("tok")).map_err(ServiceError::internal)?,
            account_id: self.hub.account_id().clone(),
            device_id: ctx.device_id.clone(),
            printer_id: ctx.printer_id.clone(),
            job_id: job.job_id.clone(),
            gcode_sha256: job.gcode_sha256.clone(),
            approval,
            bed_clear,
            issued_at,
            expires_at,
        };
        ApprovalToken::mint(claims, self.hub.approval_key().signer())
            .map_err(|e| ServiceError::Internal(format!("cannot mint the token: {e:?}")))
    }

    /// Send `job.resume` for a paused job; after a fault it carries a
    /// `human` token for `by` (gate rule 8).
    pub(crate) async fn send_resume(
        &self,
        ctx: &PrinterCtx,
        job: &JobRow,
        human: Option<HumanApproval>,
    ) -> Result<MessageId, ServiceError> {
        let token = match human {
            Some(h) => Some(self.mint(
                ctx,
                job,
                Approval::Human {
                    by_user: h.by_user,
                    at: h.at,
                },
                None,
            )?),
            None => None,
        };
        let has_token = token.is_some();
        // A resume ends whatever pause was asked for before it.
        self.pauses.lock().await.remove(&job.job_id);
        let body = CommandBody::JobResume(JobResume {
            job_id: job.job_id.clone(),
            token,
        });
        let d = self
            .hub
            .dispatch(
                &ctx.device_id,
                Some(&ctx.printer_id),
                body,
                Some(ctx.settings.command_lifetime()),
            )
            .await
            .map_err(|e| match e {
                DispatchError::NotConnected => ServiceError::Conflict {
                    code: "bridge_offline",
                    message: "the bridge is not connected".into(),
                },
                other => ServiceError::Unavailable(other.to_string()),
            })?;
        activity::record_alone(
            &self.app.db,
            Entry::new(system(), "job.resume_sent", ActOutcome::Ok)
                .printer(&ctx.printer_id)
                .subject(job.job_id.as_str())
                .detail(json!({"command_id": d.command_id, "human_token": has_token})),
        )
        .await?;
        Ok(d.command_id)
    }

    /// Send `job.pause` for a printing job (stop direction), once: while the
    /// last `job.pause` sent for this job is still open (not expired, not
    /// acked as not run, not failed), nothing more is sent and the answer is
    /// `None`. Otherwise a new command with its own ID and the printer's
    /// command lifetime, logged as `job.pause_sent` by `by`.
    pub(crate) async fn send_pause(
        &self,
        ctx: &PrinterCtx,
        job: &JobRow,
        by: ActorRef,
    ) -> Result<Option<MessageId>, ServiceError> {
        let mut pauses = self.pauses.lock().await;
        if let Some(open) = pauses.get(&job.job_id)
            && self.command_open(open).await?
        {
            return Ok(None);
        }
        let body = CommandBody::JobPause(JobRef {
            job_id: job.job_id.clone(),
        });
        let d = self
            .hub
            .dispatch(
                &ctx.device_id,
                Some(&ctx.printer_id),
                body,
                Some(ctx.settings.command_lifetime()),
            )
            .await
            .map_err(|e| match e {
                DispatchError::NotConnected => ServiceError::Conflict {
                    code: "bridge_offline",
                    message: "the bridge is not connected".into(),
                },
                other => ServiceError::Unavailable(other.to_string()),
            })?;
        pauses.insert(job.job_id.clone(), d.command_id.clone());
        drop(pauses);
        activity::record_alone(
            &self.app.db,
            Entry::new(by, "job.pause_sent", ActOutcome::Ok)
                .printer(&ctx.printer_id)
                .subject(job.job_id.as_str())
                .detail(json!({"command_id": d.command_id})),
        )
        .await?;
        Ok(Some(d.command_id))
    }

    /// Is this command still open: sent or accepted, not failed, and not
    /// expired?
    async fn command_open(&self, command: &MessageId) -> Result<bool, ServiceError> {
        let row: Option<(String, Option<String>, i64)> = sqlx::query_as(
            "SELECT status, result, expires_at FROM hub_commands WHERE command_id = ?",
        )
        .bind(command.as_str())
        .fetch_optional(self.app.db.pool())
        .await?;
        Ok(row.is_some_and(|(status, result, expires_at)| {
            matches!(status.as_str(), "sent" | "accepted")
                && result.as_deref() != Some("error")
                && expires_at > self.now()
        }))
    }

    /// Send `job.cancel` (stop direction), once; best effort.
    pub(crate) async fn send_cancel(&self, ctx: &PrinterCtx, job: &JobId) {
        let body = CommandBody::JobCancel(JobRef {
            job_id: job.clone(),
        });
        if let Err(e) = self
            .hub
            .dispatch(
                &ctx.device_id,
                Some(&ctx.printer_id),
                body,
                Some(ctx.settings.command_lifetime()),
            )
            .await
        {
            tracing::warn!(job_id = %job, error = %e, "job.cancel not sent");
        }
    }

    async fn on_delivery(
        &self,
        printer: &PrinterId,
        command: &MessageId,
        d: Delivery,
        retry_at: &mut Option<Instant>,
    ) -> Result<(), ServiceError> {
        let mut tx = self.app.db.read().await?;
        let job = store::by_command(&mut tx, command).await?;
        tx.rollback().await?;
        // Only the job's one open command moves it.
        let Some(job) = job.filter(|j| &j.printer_id == printer) else {
            return Ok(());
        };
        let Some(ctx) = self.ctx(printer).await? else {
            return Ok(());
        };
        let by_bridge = bridge(&ctx);
        let requeue = |why: String| Change::new(Event::Requeue, by_bridge.clone()).reason(why);
        match (job.state, d) {
            (JobState::Delivering | JobState::Starting, Delivery::NotDelivered) => {
                self.change(
                    &job.job_id,
                    Change::new(Event::NotDelivered, system())
                        .reason("the bridge did not answer before the command expired; it is not sent again"),
                )
                .await?;
                self.notify(
                    EventKind::JobFailed,
                    &job,
                    format!("{} was not delivered to {}", job.name, ctx.name),
                    Some("the command expired without an answer from the bridge; nothing is sent again".into()),
                )
                .await;
            }
            (JobState::Delivering | JobState::Starting, Delivery::Ack { status, detail, .. }) => {
                match status {
                    AckStatus::Accepted if job.state == JobState::Starting => {
                        self.change(&job.job_id, Change::new(Event::Started, by_bridge.clone()))
                            .await?;
                        self.notify(
                            EventKind::JobStarted,
                            &job,
                            format!("{} started on {}", job.name, ctx.name),
                            None,
                        )
                        .await;
                    }
                    AckStatus::Accepted => {}
                    AckStatus::Expired | AckStatus::Duplicate => {
                        self.change(
                            &job.job_id,
                            requeue("the command did not run; a fresh one follows".into()),
                        )
                        .await?;
                        *retry_at = Some(Instant::now() + RETRY_AFTER);
                    }
                    AckStatus::Rejected { reason } => {
                        let code = serde_json::to_value(reason)
                            .ok()
                            .and_then(|v| v.as_str().map(str::to_owned))
                            .unwrap_or_default();
                        let words = match &detail {
                            Some(d) => format!("the bridge refused it ({code}): {d}"),
                            None => format!("the bridge refused it ({code})"),
                        };
                        if reason.is_retryable() {
                            self.change(&job.job_id, requeue(words)).await?;
                            *retry_at = Some(Instant::now() + RETRY_AFTER);
                        } else {
                            self.fail(&job, Some(&ctx), by_bridge.clone(), words)
                                .await?;
                        }
                    }
                }
            }
            (JobState::Delivering, Delivery::Result(Outcome::Ok)) => {
                let mut tx = self.app.db.read().await?;
                let fresh = store::load(&mut tx, &job.job_id).await?;
                tx.rollback().await?;
                self.start_job(&ctx, &fresh).await?;
            }
            (
                JobState::Delivering | JobState::Starting,
                Delivery::Result(Outcome::Error { code, message }),
            ) => {
                self.fail(
                    &job,
                    Some(&ctx),
                    by_bridge,
                    format!("the bridge could not do it ({code}): {message}"),
                )
                .await?;
            }
            _ => {}
        }
        Ok(())
    }

    async fn job_on(
        &self,
        printer: &PrinterId,
        job: &JobId,
    ) -> Result<Option<JobRow>, ServiceError> {
        let mut tx = self.app.db.read().await?;
        let row = store::find(&mut tx, job).await?;
        tx.rollback().await?;
        Ok(row.filter(|j| &j.printer_id == printer))
    }

    async fn on_live(
        &self,
        printer: &PrinterId,
        body: BridgeBody,
        retry_at: &mut Option<Instant>,
    ) -> Result<(), ServiceError> {
        match body {
            BridgeBody::PrinterState(change) => {
                self.on_state(printer, &change.state, change.job_id.as_ref(), retry_at)
                    .await
            }
            BridgeBody::PrinterLocalSettings(s) => {
                self.on_interrupted(printer, s.interrupted_at).await
            }
            BridgeBody::JobProgress(p) => {
                if let Some(job) = self.job_on(printer, &p.job_id).await?
                    && job.state == JobState::Starting
                    && let Some(ctx) = self.ctx(printer).await?
                {
                    self.change(&job.job_id, Change::new(Event::Started, bridge(&ctx)))
                        .await?;
                    self.notify(
                        EventKind::JobStarted,
                        &job,
                        format!("{} started on {}", job.name, ctx.name),
                        None,
                    )
                    .await;
                }
                Ok(())
            }
            BridgeBody::JobFinished(f) => {
                if let Some(job) = self.job_on(printer, &f.job_id).await?
                    && matches!(
                        job.state,
                        JobState::Starting | JobState::Printing | JobState::Paused
                    )
                    && let Some(ctx) = self.ctx(printer).await?
                {
                    self.change(&job.job_id, Change::new(Event::Finish, bridge(&ctx)))
                        .await?;
                    self.notify(
                        EventKind::JobCompleted,
                        &job,
                        format!("{} finished on {}", job.name, ctx.name),
                        None,
                    )
                    .await;
                }
                Ok(())
            }
            BridgeBody::PrinterCapabilities(_) => {
                // A report that held the printer for an identity check ends
                // auto-approve on it (safety-policy.md, "What ends it").
                if crate::fleet::network::identity_held(&self.app, printer).await? {
                    auto_approve::end(&self.app, printer, EndReason::IdentityCheck).await?;
                }
                Ok(())
            }
            BridgeBody::JobFailed(f) => {
                if let Some(job) = self.job_on(printer, &f.job_id).await?
                    && super::machine::on_printer(job.state)
                {
                    let ctx = self.ctx(printer).await?;
                    let actor = ctx.as_ref().map_or_else(system, bridge);
                    self.fail(
                        &job,
                        ctx.as_ref(),
                        actor,
                        format!("{} ({})", f.message, f.code),
                    )
                    .await?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// The bridge's last interruption on the printer (`interrupted_at` in
    /// `printer.local_settings` or a snapshot): one at or after the
    /// acknowledgment ends auto-approve, whatever the server saw.
    async fn on_interrupted(
        &self,
        printer: &PrinterId,
        interrupted_at: Option<refab_protocol::Timestamp>,
    ) -> Result<(), ServiceError> {
        let Some(at) = interrupted_at else {
            return Ok(());
        };
        let Some(ctx) = self.ctx(printer).await? else {
            return Ok(());
        };
        if ctx
            .settings
            .auto_approve
            .bed_clear_ack
            .as_ref()
            .is_some_and(|ack| at >= ack.at)
        {
            auto_approve::end(&self.app, printer, EndReason::BridgeInterruption).await?;
        }
        Ok(())
    }

    /// A reported printer state (a `printer.state` or a snapshot entry).
    async fn on_state(
        &self,
        printer: &PrinterId,
        state: &PrinterState,
        job: Option<&JobId>,
        retry_at: &mut Option<Instant>,
    ) -> Result<(), ServiceError> {
        if *state == PrinterState::Idle {
            // "When the printer is idle again": a retry need not wait.
            *retry_at = None;
        }
        // A fault pause, or an error while a job is on the printer, ends
        // auto-approve (ADR-0047).
        match state {
            PrinterState::Paused { reason } if reason.is_fault() => {
                auto_approve::end(&self.app, printer, EndReason::FaultPause).await?;
            }
            PrinterState::Error { .. } if job.is_some() => {
                auto_approve::end(&self.app, printer, EndReason::PrinterError).await?;
            }
            _ => {}
        }
        let Some(job) = job else { return Ok(()) };
        let Some(row) = self.job_on(printer, job).await? else {
            return Ok(());
        };
        let Some(ctx) = self.ctx(printer).await? else {
            return Ok(());
        };
        match (row.state, state) {
            (JobState::Printing, PrinterState::Paused { reason }) => {
                // Paused: whatever pause was asked for has happened.
                self.pauses.lock().await.remove(&row.job_id);
                self.change(
                    &row.job_id,
                    Change::new(Event::Pause, bridge(&ctx)).pause_reason(pause_text(*reason)),
                )
                .await?;
                if reason.is_fault() {
                    let words = fault_words(*reason);
                    self.notify(
                        EventKind::JobNeedsAttention,
                        &row,
                        format!("{} paused on {}: {words}", row.name, ctx.name),
                        Some(format!(
                            "Paused because {words}. Resuming needs a person, in the app or the tray."
                        )),
                    )
                    .await;
                }
            }
            (JobState::Paused, PrinterState::Printing) => {
                self.change(&row.job_id, Change::new(Event::Resume, bridge(&ctx)))
                    .await?;
            }
            (JobState::Starting, PrinterState::Printing) => {
                self.change(&row.job_id, Change::new(Event::Started, bridge(&ctx)))
                    .await?;
                self.notify(
                    EventKind::JobStarted,
                    &row,
                    format!("{} started on {}", row.name, ctx.name),
                    None,
                )
                .await;
            }
            _ => {}
        }
        Ok(())
    }
}
