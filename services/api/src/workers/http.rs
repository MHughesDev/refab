//! The compute routes (`jobs-api.md`, "Designs"): reading the status takes
//! `view`; the pin and a new detection are a person's own (an agent gets
//! `403 human_only` before the body is read, and the attempt is logged).
//! The tray and the app's Settings use them.

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use refab_config::GrantScope;
use refab_protocol::worker::Tier;
use serde::Deserialize;
use serde_json::{Value, json};

use super::tier::parse_tier;
use crate::http::error::ApiError;
use crate::principal::{Person, Principal};
use crate::state::AppState;

type ApiResult<T> = Result<T, ApiError>;
type JsonBody<T> = Result<Json<T>, axum::extract::rejection::JsonRejection>;

/// The compute routes.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/compute", get(status))
        .route("/v1/compute/pin", put(pin))
        .route("/v1/compute/detect", post(detect))
}

fn host(app: &AppState) -> ApiResult<std::sync::Arc<super::WorkerHost>> {
    super::registered(&app.install.install_id.to_string()).ok_or_else(|| {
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
    Ok(Json(json!({ "compute": host.compute_status() })))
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
