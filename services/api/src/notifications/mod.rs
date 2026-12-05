//! Notifications (architecture "Notifications"; ADR-0028: no push): events
//! shown in the app while it is open and, on the PC, as Windows
//! notifications through the tray.
//!
//! **Interface first.** The orchestrator fixed [`AppEvent`] and
//! [`Notifier`] so work packages M1-10 (which owns this module: it
//! publishes job, approval and kill-switch events, keeps them, and sends
//! the tray's Windows notifications) and M1-14 (whose app socket forwards
//! every published event to the phone as an `event` frame, and adds a
//! short system note to the Assistant's conversation from job events) can
//! be built at the same time. M1-10 may add to this module; changing or
//! removing anything here needs the orchestrator.
//!
//! An event never carries a secret, and never tells an agent what a person
//! did on a human-only card: agents learn outcomes from the job and
//! settings APIs (mcp-tools spec, Behavior).

use refab_config::NotifyEvent;
use refab_protocol::{JobId, PrinterId, Timestamp};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use crate::db::from_epoch;
use crate::error::ServiceError;
use crate::state::AppState;

/// How many unread events a slow subscriber may fall behind by before it
/// misses some (it then re-reads state from the API).
pub const CAPACITY: usize = 256;

/// What happened. Serialized as the app's `AppEvent.kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum EventKind {
    /// A job waits for a person to approve it.
    #[serde(rename = "job.awaiting_approval")]
    JobAwaitingApproval,
    /// A job waits for a person to confirm the bed is clear.
    #[serde(rename = "job.awaiting_bed_clear")]
    JobAwaitingBedClear,
    /// A job started printing.
    #[serde(rename = "job.started")]
    JobStarted,
    /// A job finished.
    #[serde(rename = "job.completed")]
    JobCompleted,
    /// A job failed (including not delivered).
    #[serde(rename = "job.failed")]
    JobFailed,
    /// A job was cancelled.
    #[serde(rename = "job.cancelled")]
    JobCancelled,
    /// A fault pause or anything else a person must look at.
    #[serde(rename = "job.needs_attention")]
    JobNeedsAttention,
    /// A job was re-routed to another printer (M2, ADR-0046).
    #[serde(rename = "job.rerouted")]
    JobRerouted,
    /// A printer was added, removed, or changed state in a way people see.
    #[serde(rename = "printer.changed")]
    PrinterChanged,
    /// Settings changed (any scope).
    #[serde(rename = "settings.changed")]
    SettingsChanged,
    /// A person engaged the kill switch.
    #[serde(rename = "kill_switch.engaged")]
    KillSwitchEngaged,
    /// Auto-approve was turned off on a printer, with the reason (M2,
    /// ADR-0047).
    #[serde(rename = "auto_approve.off")]
    AutoApproveOff,
    /// A design went back to `capturing` for more photos, and why (P1).
    #[serde(rename = "design.needs_photos")]
    DesignNeedsPhotos,
    /// A design's scan or model is clean: it waits in `intake` (P1).
    #[serde(rename = "design.ready_for_intake")]
    DesignReadyForIntake,
    /// A design version is built and ready for review, with its number (P1).
    #[serde(rename = "design.version_built")]
    DesignVersionBuilt,
    /// A person approved a design version for printing (P1).
    #[serde(rename = "design.approved")]
    DesignApproved,
    /// A design failed, with the reason (P1).
    #[serde(rename = "design.failed")]
    DesignFailed,
}

/// One event, exactly the app's `AppEvent` shape
/// (`apps/mobile/src/api`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AppEvent {
    /// `evt_…`.
    pub event_id: String,
    /// When it happened (RFC 3339 on the wire).
    pub at: Timestamp,
    /// What happened.
    pub kind: EventKind,
    /// One line for people, e.g. "Bracket finished on Ender 3".
    pub title: String,
    /// More words for people, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The job, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job_id: Option<JobId>,
    /// The printer, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub printer_id: Option<PrinterId>,
    /// The approval request, for `job.awaiting_approval`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_request_id: Option<String>,
    /// The design (`dsn_…`), for the `design.*` kinds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub design_id: Option<String>,
    /// The design's project (`prj_…`), for the `design.*` kinds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
}

/// The server's one event stream. Publishing never blocks and never fails:
/// with no subscriber an event is simply not shown live.
#[derive(Debug)]
pub struct Notifier {
    tx: broadcast::Sender<AppEvent>,
    tray: broadcast::Sender<TrayNotification>,
    progress: broadcast::Sender<DesignProgressFrame>,
}

impl Default for Notifier {
    fn default() -> Self {
        Notifier {
            tx: broadcast::channel(CAPACITY).0,
            tray: broadcast::channel(CAPACITY).0,
            progress: broadcast::channel(CAPACITY).0,
        }
    }
}

/// The app socket's `design.progress` frame (`app-socket.md`, "Server →
/// app"): a design's worker run in progress, already paced by the design
/// service (each stage change, else at most every 2 s per design). Not
/// stored and not an [`AppEvent`].
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename = "design.progress")]
pub struct DesignProgressFrame {
    /// `dsn_…`.
    pub design_id: String,
    /// The run's task (`photogrammetry.reconstruct`, `cad.build`, …).
    pub task: String,
    /// Its stage.
    pub stage: String,
    /// Done so far, 0–1.
    pub fraction: f64,
    /// For people.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Waiting for the PC's workers.
    pub queued: bool,
}

impl Notifier {
    /// Send `event` to every live subscriber.
    pub fn publish(&self, event: AppEvent) {
        let _ = self.tx.send(event);
    }

    /// Every event published from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<AppEvent> {
        self.tx.subscribe()
    }

    /// Send a Windows notification to the tray (if it listens).
    pub fn publish_tray(&self, n: TrayNotification) {
        let _ = self.tray.send(n);
    }

    /// Send a design's paced progress to every open app socket.
    pub fn publish_design_progress(&self, frame: DesignProgressFrame) {
        let _ = self.progress.send(frame);
    }

    /// Every `design.progress` frame from now on, for the app socket.
    pub fn subscribe_design_progress(&self) -> broadcast::Receiver<DesignProgressFrame> {
        self.progress.subscribe()
    }

    /// The Windows notifications for the tray, from now on
    /// (supervision-channel spec, `notification`).
    pub fn subscribe_tray(&self) -> broadcast::Receiver<TrayNotification> {
        self.tray.subscribe()
    }
}

/// A Windows notification for the tray: the supervision channel's
/// `notification` message.
#[derive(Clone, Debug, PartialEq)]
pub struct TrayNotification {
    /// The event.
    pub event_id: String,
    /// One line.
    pub title: String,
    /// More words, if any.
    pub detail: Option<String>,
    /// The `notifications.windows` event it belongs to, or
    /// `remote_connected`.
    pub kind: TrayKind,
}

/// A tray notification's `kind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayKind {
    /// A `notifications.windows` event (filtered by that setting).
    Windows(NotifyEvent),
    /// A paired phone connected over the remote link for the first time or
    /// from a new network (`remote-link.md`, "Security requirements").
    /// Always sent: it is a security notice, not a preference.
    RemoteConnected,
}

impl From<NotifyEvent> for TrayKind {
    fn from(e: NotifyEvent) -> Self {
        TrayKind::Windows(e)
    }
}

impl Serialize for TrayKind {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            TrayKind::Windows(e) => e.serialize(s),
            TrayKind::RemoteConnected => s.serialize_str("remote_connected"),
        }
    }
}

impl TrayNotification {
    /// The supervision channel's `notification` message.
    pub fn message(&self) -> Value {
        let mut m = json!({
            "type": "notification",
            "v": 1,
            "event_id": self.event_id,
            "title": self.title,
            "kind": self.kind,
        });
        if let Some(d) = &self.detail {
            m["detail"] = json!(d);
        }
        m
    }
}

/// How many events `GET /v1/notifications` returns at most.
pub const RECENT: i64 = 200;
/// How many events the server keeps.
const KEEP: i64 = 1000;

impl EventKind {
    /// The stored name (the app's `kind`).
    pub fn name(self) -> &'static str {
        match self {
            EventKind::JobAwaitingApproval => "job.awaiting_approval",
            EventKind::JobAwaitingBedClear => "job.awaiting_bed_clear",
            EventKind::JobStarted => "job.started",
            EventKind::JobCompleted => "job.completed",
            EventKind::JobFailed => "job.failed",
            EventKind::JobCancelled => "job.cancelled",
            EventKind::JobNeedsAttention => "job.needs_attention",
            EventKind::JobRerouted => "job.rerouted",
            EventKind::PrinterChanged => "printer.changed",
            EventKind::SettingsChanged => "settings.changed",
            EventKind::KillSwitchEngaged => "kill_switch.engaged",
            EventKind::AutoApproveOff => "auto_approve.off",
            EventKind::DesignNeedsPhotos => "design.needs_photos",
            EventKind::DesignReadyForIntake => "design.ready_for_intake",
            EventKind::DesignVersionBuilt => "design.version_built",
            EventKind::DesignApproved => "design.approved",
            EventKind::DesignFailed => "design.failed",
        }
    }

    const ALL: [EventKind; 17] = [
        EventKind::JobAwaitingApproval,
        EventKind::JobAwaitingBedClear,
        EventKind::JobStarted,
        EventKind::JobCompleted,
        EventKind::JobFailed,
        EventKind::JobCancelled,
        EventKind::JobNeedsAttention,
        EventKind::JobRerouted,
        EventKind::PrinterChanged,
        EventKind::SettingsChanged,
        EventKind::KillSwitchEngaged,
        EventKind::AutoApproveOff,
        EventKind::DesignNeedsPhotos,
        EventKind::DesignReadyForIntake,
        EventKind::DesignVersionBuilt,
        EventKind::DesignApproved,
        EventKind::DesignFailed,
    ];

    fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.name() == s)
    }

    /// The `notifications.windows` event this kind belongs to, if any.
    pub fn windows(self) -> Option<NotifyEvent> {
        match self {
            EventKind::JobAwaitingApproval | EventKind::JobAwaitingBedClear => {
                Some(NotifyEvent::Approval)
            }
            EventKind::JobCompleted => Some(NotifyEvent::Done),
            EventKind::JobFailed => Some(NotifyEvent::Failed),
            EventKind::JobNeedsAttention
            | EventKind::KillSwitchEngaged
            | EventKind::AutoApproveOff => Some(NotifyEvent::NeedsAttention),
            // Design events show in the app; `notifications.windows` has
            // no design kind, so the tray does not show them.
            // A re-routed job asks for approval again; that event shows.
            EventKind::JobStarted
            | EventKind::JobCancelled
            | EventKind::JobRerouted
            | EventKind::PrinterChanged
            | EventKind::SettingsChanged
            | EventKind::DesignNeedsPhotos
            | EventKind::DesignReadyForIntake
            | EventKind::DesignVersionBuilt
            | EventKind::DesignApproved
            | EventKind::DesignFailed => None,
        }
    }
}

/// An event to send.
#[derive(Clone, Debug)]
pub struct NewEvent {
    /// What happened.
    pub kind: EventKind,
    /// One line for people.
    pub title: String,
    /// More words.
    pub detail: Option<String>,
    /// The job.
    pub job_id: Option<JobId>,
    /// The printer.
    pub printer_id: Option<PrinterId>,
    /// The approval request.
    pub approval_request_id: Option<String>,
    /// The design.
    pub design_id: Option<String>,
    /// The design's project.
    pub project_id: Option<String>,
}

impl NewEvent {
    /// An event with a title only.
    pub fn new(kind: EventKind, title: impl Into<String>) -> Self {
        NewEvent {
            kind,
            title: title.into(),
            detail: None,
            job_id: None,
            printer_id: None,
            approval_request_id: None,
            design_id: None,
            project_id: None,
        }
    }

    /// Add the detail.
    pub fn detail(mut self, d: impl Into<String>) -> Self {
        self.detail = Some(d.into());
        self
    }

    /// Add the job and its printer.
    pub fn job(mut self, job: &JobId, printer: &PrinterId) -> Self {
        self.job_id = Some(job.clone());
        self.printer_id = Some(printer.clone());
        self
    }

    /// Add the approval request.
    pub fn approval(mut self, id: impl Into<String>) -> Self {
        self.approval_request_id = Some(id.into());
        self
    }

    /// Add the design and its project.
    pub fn design(mut self, design: impl Into<String>, project: impl Into<String>) -> Self {
        self.design_id = Some(design.into());
        self.project_id = Some(project.into());
        self
    }
}

/// Should the tray show `kind` for `printer` now? Only the kinds
/// `notifications.windows` lists, and none during the printer's quiet hours
/// with `no_notifications` (sent when the local time cannot be known).
async fn windows_allowed(
    app: &AppState,
    kind: NotifyEvent,
    printer: Option<&PrinterId>,
) -> Result<bool, ServiceError> {
    let mut tx = app.db.read().await?;
    let install = crate::jobs::facts::install_settings(&mut tx).await?;
    if !install.notifications.windows.contains(&kind) {
        tx.rollback().await?;
        return Ok(false);
    }
    let quiet = match printer {
        Some(p) => match crate::jobs::facts::printer_ctx(&mut tx, p).await {
            Ok(Some(ctx)) => ctx.settings.quiet_hours,
            _ => None,
        },
        None => None,
    };
    tx.rollback().await?;
    let Some(q) = quiet.filter(|q| q.no_notifications) else {
        return Ok(true);
    };
    let facts = refab_policy::InstallFacts {
        kill_switch: false,
        // Only the local time is read here.
        agent_access: refab_config::AgentAccess::default(),
        utc_offset_s: crate::jobs::facts::utc_offset_s(
            install.time_zone.as_deref(),
            app.clock.now(),
        ),
    };
    let Some(local) = facts.local_time(app.clock.now()) else {
        return Ok(true);
    };
    let window = refab_config::TimeWindow {
        start: q.start,
        end: q.end,
    };
    Ok(!window.contains(local))
}

/// Keep an event, show it in the app (live) and, where the settings allow,
/// on the PC. Never fails the caller: an event that cannot be kept is still
/// published, and the failure logged.
pub async fn notify(app: &AppState, new: NewEvent) -> AppEvent {
    let event = AppEvent {
        event_id: crate::ids::new_id("evt"),
        at: app.clock.now(),
        kind: new.kind,
        title: new.title,
        detail: new.detail,
        job_id: new.job_id,
        printer_id: new.printer_id,
        approval_request_id: new.approval_request_id,
        design_id: new.design_id,
        project_id: new.project_id,
    };
    let kept = async {
        let mut tx = app.db.write().await?;
        sqlx::query(
            "INSERT INTO notifications (event_id, at, kind, title, detail, job_id, printer_id,
                                        approval_request_id, design_id, project_id)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&event.event_id)
        .bind(event.at.unix_seconds())
        .bind(event.kind.name())
        .bind(&event.title)
        .bind(event.detail.as_deref())
        .bind(event.job_id.as_ref().map(|j| j.as_str()))
        .bind(event.printer_id.as_ref().map(PrinterId::as_str))
        .bind(event.approval_request_id.as_deref())
        .bind(event.design_id.as_deref())
        .bind(event.project_id.as_deref())
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "DELETE FROM notifications WHERE seq <= (SELECT MAX(seq) FROM notifications) - ?",
        )
        .bind(KEEP)
        .execute(&mut *tx)
        .await?;
        tx.commit().await
    }
    .await;
    if let Err(e) = kept {
        tracing::error!(error = %e, kind = event.kind.name(), "cannot keep an event");
    }
    app.notifier.publish(event.clone());
    if let Some(kind) = event.kind.windows() {
        match windows_allowed(app, kind, event.printer_id.as_ref()).await {
            Ok(true) => app.notifier.publish_tray(TrayNotification {
                event_id: event.event_id.clone(),
                title: event.title.clone(),
                detail: event.detail.clone(),
                kind: kind.into(),
            }),
            Ok(false) => {}
            Err(e) => tracing::warn!(error = %e, "cannot check the Windows notification settings"),
        }
    }
    event
}

type EventRow = (
    String,
    i64,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// The newest [`RECENT`] events, oldest first; with `after`, only the ones
/// after that event (an unknown `after` gives the newest [`RECENT`]).
pub async fn recent(app: &AppState, after: Option<&str>) -> Result<Vec<AppEvent>, ServiceError> {
    let mut tx = app.db.read().await?;
    let after_seq: Option<i64> = match after {
        Some(id) => sqlx::query_as::<_, (i64,)>("SELECT seq FROM notifications WHERE event_id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .map(|(s,)| s),
        None => None,
    };
    let rows: Vec<EventRow> = sqlx::query_as(
        "SELECT event_id, at, kind, title, detail, job_id, printer_id, approval_request_id,
                design_id, project_id
         FROM notifications WHERE seq > ? ORDER BY seq DESC LIMIT ?",
    )
    .bind(after_seq.unwrap_or(0))
    .bind(RECENT)
    .fetch_all(&mut *tx)
    .await?;
    tx.rollback().await?;
    Ok(rows
        .into_iter()
        .rev()
        .filter_map(
            |(
                event_id,
                at,
                kind,
                title,
                detail,
                job_id,
                printer_id,
                approval_request_id,
                design_id,
                project_id,
            )| {
                Some(AppEvent {
                    event_id,
                    at: from_epoch(at),
                    kind: EventKind::parse(&kind)?,
                    title,
                    detail,
                    job_id: job_id.and_then(|j| JobId::parse(&j).ok()),
                    printer_id: printer_id.and_then(|p| PrinterId::parse(&p).ok()),
                    approval_request_id,
                    design_id,
                    project_id,
                })
            },
        )
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event() -> AppEvent {
        AppEvent {
            event_id: "evt_01ABCDEFGHJKMNPQRSTVWXYZ01".into(),
            at: Timestamp::from_unix_seconds(1_790_000_000).unwrap(),
            kind: EventKind::JobCompleted,
            title: "Bracket finished".into(),
            detail: None,
            job_id: None,
            printer_id: None,
            approval_request_id: None,
            design_id: None,
            project_id: None,
        }
    }

    #[tokio::test]
    async fn subscribers_get_published_events() {
        let n = Notifier::default();
        let mut rx = n.subscribe();
        n.publish(event());
        assert_eq!(rx.recv().await.unwrap(), event());
    }

    #[test]
    fn publish_without_subscribers_is_fine() {
        Notifier::default().publish(event());
    }

    #[test]
    fn kind_serializes_as_the_app_expects() {
        let v = serde_json::to_value(event()).unwrap();
        assert_eq!(v["kind"], "job.completed");
        assert!(v.get("job_id").is_none());
    }
}
