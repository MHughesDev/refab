//! The remote link's switch (`remote-link.md`, "The Windows app"):
//!
//! - `GET /v1/remote-link` → the status object.
//! - `POST /v1/remote-link` `{enabled}` → the status object after the
//!   change; logs `remote_link.enabled` or `remote_link.disabled`.
//!
//! Tray only and human only: a phone gets `403 tray_only` (on the local
//! network or over the link itself), an agent `403 human_only` (the
//! [`Person`] extractor). No tool calls these.

use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Extension, Json, Router};
use refab_policy::HumanOnlyAction;
use serde::Deserialize;
use serde_json::Value;

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::auth::tray_only;
use crate::error::ServiceError;
use crate::http::error::ApiError;
use crate::pairing::Pairing;
use crate::principal::Person;
use crate::state::AppState;

type ApiResult<T> = Result<T, ApiError>;
type JsonBody<T> = Result<Json<T>, axum::extract::rejection::JsonRejection>;

/// The routes, registered by `http::router`.
pub fn routes() -> Router<AppState> {
    Router::new().route("/v1/remote-link", get(status).post(switch))
}

fn link(ext: Option<Extension<Arc<Pairing>>>) -> ApiResult<Arc<super::RemoteLink>> {
    ext.and_then(|Extension(p)| p.remote().cloned())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "unavailable",
                "the remote link is not available",
            )
        })
}

async fn status(
    State(app): State<AppState>,
    person: Person,
    ext: Option<Extension<Arc<Pairing>>>,
) -> ApiResult<Json<Value>> {
    tray_only(
        &app,
        &person,
        HumanOnlyAction::RemoteLink,
        "GET /v1/remote-link",
    )
    .await?;
    Ok(Json(link(ext)?.status().await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Switch {
    enabled: bool,
}

async fn switch(
    State(app): State<AppState>,
    person: Person,
    ext: Option<Extension<Arc<Pairing>>>,
    body: JsonBody<Switch>,
) -> ApiResult<Json<Value>> {
    tray_only(
        &app,
        &person,
        HumanOnlyAction::RemoteLink,
        "POST /v1/remote-link",
    )
    .await?;
    let link = link(ext)?;
    let Json(req) = body?;
    link.set_enabled(req.enabled).await?;
    let entry = Entry::new(
        ActorRef::from(&person),
        if req.enabled {
            "remote_link.enabled"
        } else {
            "remote_link.disabled"
        },
        Outcome::Ok,
    );
    activity::record_alone(&app.db, entry)
        .await
        .map_err(ServiceError::from)?;
    Ok(Json(link.status().await?))
}

/// How long the link stays up after a phone engaged the kill switch over
/// it, so the phone gets the answer (R-04). The kill switch itself is
/// already engaged, the setting is already off, and no new phone or
/// address gets in meanwhile.
pub const KILL_SWITCH_ANSWER_GRACE: std::time::Duration = std::time::Duration::from_secs(1);

/// The kill switch turns the link off too (defence in depth: the Windows
/// app also sends `POST /v1/remote-link {enabled: false}`). Logs
/// `remote_link.disabled` with the reason when it was on.
///
/// When the kill switch came over the link itself (`over_link`), the
/// setting is turned off and the gate closed now, and the connections
/// [`KILL_SWITCH_ANSWER_GRACE`] later, so the phone's answer is not cut
/// off with them.
pub async fn kill_switch_engaged(app: &AppState, pairing: Option<&Arc<Pairing>>, over_link: bool) {
    let Some(link) = pairing.and_then(|p| p.remote()) else {
        return;
    };
    let was_on = super::load_settings(&app.db)
        .await
        .map(|s| s.enabled)
        .unwrap_or(true);
    let off = if over_link {
        link.turn_off_after(KILL_SWITCH_ANSWER_GRACE).await
    } else {
        link.set_enabled(false).await
    };
    if let Err(e) = off {
        tracing::error!(error = %e, "the kill switch could not turn the remote link off");
        return;
    }
    if was_on {
        let entry = Entry::new(super::system(), "remote_link.disabled", Outcome::Ok)
            .detail(serde_json::json!({"reason": "kill_switch"}));
        if let Err(e) = activity::record_alone(&app.db, entry).await {
            tracing::error!(error = %e, "could not log the remote link turned off");
        }
    }
}
