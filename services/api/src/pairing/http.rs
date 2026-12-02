//! The pairing and phone routes (safety policy, "Pairing a phone").
//!
//! - `POST /v1/pairing/qr` (tray only) → `{payload, expires_at}`.
//! - `POST /v1/pairing/claim` `{code, name}` (local-network listener only,
//!   no credential) → `201 {phone_id, credential}`.
//! - `GET /v1/phones`, `PATCH /v1/phones/{phone_id}` `{name}`,
//!   `DELETE /v1/phones/{phone_id}` (tray only).
//!
//! Tray only: a phone gets `403 tray_only`, an agent `403 human_only`.

use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{Extensions, StatusCode};
use axum::routing::{patch, post};
use axum::{Extension, Json, Router};
use refab_policy::HumanOnlyAction;
use refab_protocol::Secret;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{ClaimError, Pairing, QrError, phones};
use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::auth::{store_unavailable, tray_only};
use crate::error::ServiceError;
use crate::http::error::ApiError;
use crate::http::extract::peer;
use crate::listen::Side;
use crate::principal::Person;
use crate::state::AppState;

type ApiResult<T> = Result<T, ApiError>;
type JsonBody<T> = Result<Json<T>, axum::extract::rejection::JsonRejection>;

/// The routes, registered by `http::router`. The listeners add the
/// [`Pairing`] and [`Side`] extensions (`crate::listen`).
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/pairing/qr", post(qr))
        .route("/v1/pairing/claim", post(claim))
        .route("/v1/phones", axum::routing::get(list))
        .route("/v1/phones/{phone_id}", patch(rename).delete(remove))
}

fn pairing(ext: Option<Extension<Arc<Pairing>>>) -> ApiResult<Arc<Pairing>> {
    ext.map(|Extension(p)| p).ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "unavailable",
            "phone pairing is not available",
        )
    })
}

async fn log(app: &AppState, entry: Entry) -> ApiResult<()> {
    activity::record_alone(&app.db, entry)
        .await
        .map_err(|e| ServiceError::from(e).into())
}

async fn qr(
    State(app): State<AppState>,
    person: Person,
    ext: Option<Extension<Arc<Pairing>>>,
) -> ApiResult<Json<Value>> {
    tray_only(
        &app,
        &person,
        HumanOnlyAction::PairPhone,
        "POST /v1/pairing/qr",
    )
    .await?;
    let pairing = pairing(ext)?;
    let qr = pairing.qr().map_err(|QrError::LanOff| {
        ApiError::new(
            StatusCode::CONFLICT,
            "lan_off",
            "the server is not listening on the local network; turn phone access on in the tray",
        )
    })?;
    log(
        &app,
        Entry::new(
            ActorRef::from(&person),
            "phone.pairing_started",
            Outcome::Ok,
        )
        .detail(json!({"expires_at": qr.expires_at})),
    )
    .await?;
    Ok(Json(json!({
        "payload": qr.payload.expose(),
        "expires_at": qr.expires_at,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClaimRequest {
    code: Secret,
    name: String,
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "not found")
}

async fn claim(
    State(app): State<AppState>,
    side: Option<Extension<Side>>,
    ext: Option<Extension<Arc<Pairing>>>,
    extensions: Extensions,
    body: JsonBody<ClaimRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    // Only phones pair, and only on the local-network listener.
    if !matches!(side, Some(Extension(Side::Lan))) {
        return Err(not_found());
    }
    let pairing = pairing(ext)?;
    let Json(req) = body?;
    let peer = peer(&extensions);
    match pairing.claim(peer, &req.code, &req.name).await {
        Ok((phone, credential)) => {
            // The phone is paired: a failure to log must not lose its
            // credential.
            let entry = Entry::new(
                ActorRef {
                    kind: "person",
                    id: Some(format!("phone:{}", phone.phone_id)),
                },
                "phone.paired",
                Outcome::Ok,
            )
            .subject(phone.phone_id.clone());
            if let Err(e) = activity::record_alone(&app.db, entry).await {
                tracing::error!(error = %e, "could not log a paired phone");
            }
            tracing::info!(phone_id = %phone.phone_id, "phone paired");
            Ok((
                StatusCode::CREATED,
                Json(json!({
                    "phone_id": phone.phone_id,
                    "credential": credential.expose(),
                })),
            ))
        }
        Err(ClaimError::RateLimited) => {
            tracing::warn!(peer = ?peer.map(|p| p.ip()), "pairing attempts rate-limited");
            Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "too many pairing attempts; wait a minute",
            ))
        }
        Err(ClaimError::InvalidCode) => {
            tracing::info!(peer = ?peer.map(|p| p.ip()), "pairing code refused");
            Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "invalid_code",
                "the pairing code is not valid; show a new QR code in the tray",
            ))
        }
        Err(ClaimError::BadName) => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "the phone's name must be 1 to 64 characters",
        )),
        Err(ClaimError::Unavailable(e)) => Err(store_unavailable(e)),
    }
}

async fn list(
    State(app): State<AppState>,
    person: Person,
    ext: Option<Extension<Arc<Pairing>>>,
) -> ApiResult<Json<Value>> {
    tray_only(&app, &person, HumanOnlyAction::PairPhone, "GET /v1/phones").await?;
    let phones = pairing(ext)?
        .phones()
        .list()
        .await
        .map_err(store_unavailable)?;
    Ok(Json(json!({ "phones": phones })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameRequest {
    name: String,
}

async fn rename(
    State(app): State<AppState>,
    person: Person,
    ext: Option<Extension<Arc<Pairing>>>,
    Path(phone_id): Path<String>,
    body: JsonBody<RenameRequest>,
) -> ApiResult<Json<Value>> {
    tray_only(
        &app,
        &person,
        HumanOnlyAction::PairPhone,
        "PATCH /v1/phones/{phone_id}",
    )
    .await?;
    let pairing = pairing(ext)?;
    let Json(req) = body?;
    let name = phones::clean_name(&req.name).ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "the phone's name must be 1 to 64 characters",
        )
    })?;
    let phone = pairing
        .phones()
        .rename(&phone_id, &name)
        .await
        .map_err(store_unavailable)?
        .ok_or_else(|| ApiError::from(ServiceError::NotFound("phone")))?;
    log(
        &app,
        Entry::new(ActorRef::from(&person), "phone.renamed", Outcome::Ok)
            .subject(phone.phone_id.clone()),
    )
    .await?;
    Ok(Json(json!({ "phone": phone })))
}

async fn remove(
    State(app): State<AppState>,
    person: Person,
    ext: Option<Extension<Arc<Pairing>>>,
    Path(phone_id): Path<String>,
) -> ApiResult<StatusCode> {
    tray_only(
        &app,
        &person,
        HumanOnlyAction::RemovePhone,
        "DELETE /v1/phones/{phone_id}",
    )
    .await?;
    let removed = pairing(ext)?
        .phones()
        .remove(&phone_id)
        .await
        .map_err(store_unavailable)?;
    if !removed {
        return Err(ServiceError::NotFound("phone").into());
    }
    log(
        &app,
        Entry::new(ActorRef::from(&person), "phone.removed", Outcome::Ok).subject(phone_id),
    )
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
