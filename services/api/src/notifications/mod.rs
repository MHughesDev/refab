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

use refab_protocol::{JobId, PrinterId, Timestamp};
use serde::Serialize;
use tokio::sync::broadcast;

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
    /// A printer was added, removed, or changed state in a way people see.
    #[serde(rename = "printer.changed")]
    PrinterChanged,
    /// Settings changed (any scope).
    #[serde(rename = "settings.changed")]
    SettingsChanged,
    /// A person engaged the kill switch.
    #[serde(rename = "kill_switch.engaged")]
    KillSwitchEngaged,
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
}

/// The server's one event stream. Publishing never blocks and never fails:
/// with no subscriber an event is simply not shown live.
#[derive(Debug)]
pub struct Notifier {
    tx: broadcast::Sender<AppEvent>,
}

impl Default for Notifier {
    fn default() -> Self {
        Notifier {
            tx: broadcast::channel(CAPACITY).0,
        }
    }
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
