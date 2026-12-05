//! The compute routes (`jobs-api.md`, "Designs"): reading the status takes
//! `view`; the pin and a new detection are a person's own (an agent gets
//! `403 human_only` before the body is read, and the attempt is logged).
//! The tray and the app's Settings use them.
//!
//! The engine pack's hold and reload (`worker-protocol.md`, "Adding,
//! updating and removing it"; P1-26) are the tray's own: a phone gets
//! `403 tray_only` and an agent `403 human_only`, both logged; while a scan
//! runs, `409 scan_running`. So is the download's progress (W-11,
//! `PUT /v1/compute/engine/progress`); `GET /v1/compute` shows it beside
//! the status (`engine: {wanted, adding}`).

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use refab_config::GrantScope;
use refab_protocol::worker::Tier;
use serde::Deserialize;
use serde_json::{Value, json};

use super::engine_gate::ScanRunning;
use super::tier::parse_tier;
use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::http::error::ApiError;
use crate::principal::{Person, PersonVia, Principal};
use crate::state::AppState;

type ApiResult<T> = Result<T, ApiError>;
type JsonBody<T> = Result<Json<T>, axum::extract::rejection::JsonRejection>;

/// The compute routes.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/compute", get(status))
        .route("/v1/compute/pin", put(pin))
        .route("/v1/compute/detect", post(detect))
        .route("/v1/compute/engine/hold", post(engine_hold))
        .route("/v1/compute/engine/reload", post(engine_reload))
        .route("/v1/compute/engine/progress", put(engine_progress))
}

fn host(app: &AppState) -> ApiResult<std::sync::Arc<super::WorkerHost>> {
    app.workers.get().cloned().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "the worker host is not running",
        )
    })
}

async fn status(State(app): State<AppState>, principal: Principal) -> ApiResult<Json<Value>> {
    if !principal.may(GrantScope::View) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "scope_missing",
            "the agent grant lacks the View scope",
        ));
    }
    let host = host(&app)?;
    Ok(Json(
        json!({ "compute": host.compute_status(), "engine": host.engine_need() }),
    ))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PinBody {
    tier: Option<String>,
}

async fn pin(
    State(app): State<AppState>,
    person: Person,
    body: JsonBody<PinBody>,
) -> ApiResult<Json<Value>> {
    let Json(body) = body?;
    let tier = match body.tier.as_deref() {
        None => None,
        Some(t) => match parse_tier(t) {
            Some(tier @ (Tier::OtherGpu | Tier::Cpu)) => Some(tier),
            _ => {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    "tier is other_gpu, cpu or null",
                ));
            }
        },
    };
    let host = host(&app)?;
    let compute = host.set_pin(&person, tier).await?;
    Ok(Json(json!({ "compute": compute })))
}

async fn detect(
    State(app): State<AppState>,
    _person: Person,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let host = host(&app)?;
    let compute = host.detect();
    Ok((StatusCode::ACCEPTED, Json(json!({ "compute": compute }))))
}

/// Only the person at the PC, in the tray: a phone is refused and the
/// refusal logged.
async fn tray_only(app: &AppState, person: &Person, route: &str) -> ApiResult<()> {
    if *person.via() == PersonVia::Tray {
        return Ok(());
    }
    let entry = Entry::new(
        ActorRef::from(person),
        "tray_only.refused",
        Outcome::Refused,
    )
    .subject(route.to_owned())
    .detail(json!({"code": "tray_only"}));
    if let Err(e) = activity::record_alone(&app.db, entry).await {
        tracing::error!(error = %e, "could not log a refused tray-only request");
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        "tray_only",
        "The scan engine is added and removed in Refab on the PC.",
    ))
}

fn scan_running(e: ScanRunning) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, "scan_running", e.to_string())
}

/// `POST /v1/compute/engine/hold`: the tray is about to change the engine
/// pack's folder.
async fn engine_hold(State(app): State<AppState>, person: Person) -> ApiResult<Json<Value>> {
    tray_only(&app, &person, "POST /v1/compute/engine/hold").await?;
    let host = host(&app)?;
    let compute = host.hold_engine().map_err(scan_running)?;
    Ok(Json(json!({ "compute": compute })))
}

/// `POST /v1/compute/engine/reload`: the tray changed the engine pack's
/// folder; read its manifest again and end the hold.
async fn engine_reload(State(app): State<AppState>, person: Person) -> ApiResult<Json<Value>> {
    tray_only(&app, &person, "POST /v1/compute/engine/reload").await?;
    let host = host(&app)?;
    let compute = host.reload_engine().map_err(scan_running)?;
    Ok(Json(json!({ "compute": compute })))
}

/// `PUT /v1/compute/engine/progress` (W-11): the tray's download of the
/// scan engine wanted on first need; `done` or `failed` ends it.
async fn engine_progress(
    State(app): State<AppState>,
    person: Person,
    body: JsonBody<super::engine_need::Progress>,
) -> ApiResult<Json<Value>> {
    tray_only(&app, &person, "PUT /v1/compute/engine/progress").await?;
    let Json(body) = body?;
    let host = host(&app)?;
    let need = host.engine_progress(&body).map_err(|_| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "step is downloading, checking, moving, done or failed",
        )
    })?;
    Ok(Json(json!({ "engine": need })))
}
