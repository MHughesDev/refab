//! What people are told about a design (`jobs-api.md`, "Designs",
//! "Events"; P1-18): after a change of state is committed, the design
//! service publishes one [`AppEvent`](crate::notifications::AppEvent):
//! `design.needs_photos` (back to `capturing` for more photos, and why),
//! `design.ready_for_intake` (the scan or model is clean),
//! `design.version_built` (a version is ready for review, with its number),
//! `design.approved` (a person approved a version) and `design.failed`
//! (with the reason). Progress is not an event: it goes to the app socket
//! as `design.progress` (`Runtime::start`).
//!
//! Titles and details are the design's name and the reason the service
//! wrote for people; never a path, a file's content or a secret.

use super::machine::{Source, State};
use super::store::{DesignRow, VersionRow};
use crate::notifications::{self, EventKind, NewEvent};
use crate::state::AppState;

/// The event for a design that went from `from` to its state now, if
/// people are told about it.
pub(crate) fn event_for(from: State, row: &DesignRow, versions: &[VersionRow]) -> Option<NewEvent> {
    if from == row.state {
        return None;
    }
    let name = &row.d.name;
    let reason = row.d.state_reason.as_ref();
    let latest = versions.last().map(|v| v.version);
    let event = match row.state {
        State::Capturing
            if matches!(from, State::Reconstructing | State::Cleaning)
                && reason.is_some_and(|r| r.code == "more_photos_needed") =>
        {
            NewEvent::new(
                EventKind::DesignNeedsPhotos,
                format!("{name}: more photos needed"),
            )
        }
        State::Intake if from == State::Cleaning => {
            let what = match row.d.source {
                Source::Photos => "the scan",
                _ => "the model",
            };
            NewEvent::new(
                EventKind::DesignReadyForIntake,
                format!("{name}: {what} is ready"),
            )
        }
        State::Review if from == State::Modeling => NewEvent::new(
            EventKind::DesignVersionBuilt,
            format!(
                "{name}: version {} is ready for review",
                latest.unwrap_or(0)
            ),
        ),
        State::Approved => NewEvent::new(
            EventKind::DesignApproved,
            format!(
                "{name}: version {} approved for printing",
                latest.unwrap_or(0)
            ),
        ),
        State::Failed => NewEvent::new(EventKind::DesignFailed, format!("{name} failed")),
        _ => return None,
    };
    let event = event.design(&row.design_id, &row.project_id);
    Some(match reason {
        Some(r) if !r.message.is_empty() => event.detail(r.message.clone()),
        _ => event,
    })
}

/// Publish the event for a committed change from `from`, if any.
pub(crate) async fn announce(
    app: &AppState,
    from: State,
    row: &DesignRow,
    versions: &[VersionRow],
) {
    if let Some(event) = event_for(from, row, versions) {
        notifications::notify(app, event).await;
    }
}
