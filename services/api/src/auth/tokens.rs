//! Agent grant tokens (safety policy, "Agent credentials").
//!
//! Creating a grant in the tray makes its token, `rfa.<agent_id>.<64 hex>`,
//! shown once in the answer. The server keeps only the token's SHA-256,
//! held with DPAPI in the secret store under `agent-token.<agent id>`.
//! Rotating makes a new token and the old one is refused at once; revoking
//! the grant deletes the hash. Creating, rotating and revoking are tray only
//! (a phone gets `tray_only`, an agent `human_only`). The Refab Assistant
//! runs inside the server, so its grant has no token.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use refab_policy::HumanOnlyAction;
use refab_protocol::{AgentId, Secret};
use serde_json::{Map, Value, json};

use super::{AGENT_PREFIX, SECRET_BYTES, ct_eq, from_hex, hex, random_hex, sha256};
use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::error::ServiceError;
use crate::grants::{self, NewGrant};
use crate::http::error::ApiError;
use crate::principal::{AgentKind, AuthError, Identity, Person};
use crate::secrets::{SecretError, SecretName, SecretStore};
use crate::state::AppState;

type ApiResult<T> = Result<T, ApiError>;
type JsonBody<T> = Result<Json<T>, axum::extract::rejection::JsonRejection>;

/// Where a grant's token hash is kept.
pub fn secret_name(agent: &AgentId) -> SecretName {
    let name = format!(
        "agent-token.{}",
        agent.as_str().to_ascii_lowercase().replace('_', "-")
    );
    SecretName::new(&name).expect("an agent ID makes a valid secret name")
}

/// Make a new token for `agent`, replacing any earlier one. Returned once.
pub async fn issue(secrets: &dyn SecretStore, agent: &AgentId) -> Result<Secret, SecretError> {
    let token = Secret::new(format!(
        "{AGENT_PREFIX}.{}.{}",
        agent.as_str(),
        random_hex(SECRET_BYTES)
    ));
    let hash = hex(&sha256(token.expose().as_bytes()));
    secrets.put(&secret_name(agent), &Secret::new(hash)).await?;
    Ok(token)
}

/// Forget `agent`'s token: it is refused from now on.
pub async fn forget(secrets: &dyn SecretStore, agent: &AgentId) -> Result<bool, SecretError> {
    secrets.delete(&secret_name(agent)).await
}

/// Check an agent token against its stored hash. The grant itself (revoked
/// or not, its scopes) is loaded by the caller on every request.
pub async fn verify(secrets: &dyn SecretStore, bearer: &str) -> Result<Identity, AuthError> {
    let invalid = AuthError::Invalid("unknown credential");
    let parsed = super::parse(bearer).ok_or(invalid.clone())?;
    let agent = AgentId::parse(parsed.id).map_err(|_| invalid.clone())?;
    let stored = secrets
        .get(&secret_name(&agent))
        .await
        .map_err(|_| AuthError::Unavailable)?
        .ok_or(invalid.clone())?;
    let stored = from_hex::<32>(stored.expose()).ok_or(invalid.clone())?;
    if ct_eq(&stored, &sha256(bearer.as_bytes())) {
        Ok(Identity::Agent { agent_id: agent })
    } else {
        Err(invalid)
    }
}

// --- HTTP (tray only) --------------------------------------------------------

/// The token route, registered by `http::router` (creating and changing a
/// grant are the handlers below, registered there too).
pub fn routes() -> axum::Router<AppState> {
    axum::Router::new().route(
        "/v1/grants/{agent_id}/token",
        axum::routing::post(rotate_token),
    )
}

/// `POST /v1/grants`: create an outside agent's grant; the answer holds its
/// token, the only time it is shown.
pub async fn create_grant(
    State(app): State<AppState>,
    person: Person,
    body: JsonBody<NewGrant>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    super::tray_only(
        &app,
        &person,
        HumanOnlyAction::ManageGrants,
        "POST /v1/grants",
    )
    .await?;
    let Json(req) = body?;
    let record = grants::create(&app.db, &person, req).await?;
    let token = issue(&*app.secrets, &record.grant.agent_id)
        .await
        .map_err(super::store_unavailable)?;
    Ok((
        StatusCode::CREATED,
        Json(json!({ "grant": record, "token": token.expose() })),
    ))
}

/// `PATCH /v1/grants/{agent_id}`: edit or revoke a grant. Revoking deletes
/// its token's hash.
pub async fn change_grant(
    State(app): State<AppState>,
    person: Person,
    Path(agent_id): Path<String>,
    body: JsonBody<Map<String, Value>>,
) -> ApiResult<Json<Value>> {
    super::tray_only(
        &app,
        &person,
        HumanOnlyAction::ManageGrants,
        "PATCH /v1/grants/{agent_id}",
    )
    .await?;
    let Json(changes) = body?;
    let agent = AgentId::parse(&agent_id).map_err(|_| ServiceError::NotFound("agent grant"))?;
    let record = grants::change(&app.db, &person, &agent, &changes).await?;
    if record.grant.revoked {
        forget(&*app.secrets, &agent)
            .await
            .map_err(super::store_unavailable)?;
        // The local grant's stored token goes with it (W-08).
        super::local::forget_token_of(&*app.secrets, &agent)
            .await
            .map_err(super::store_unavailable)?;
    }
    Ok(Json(json!({ "grant": record })))
}

/// `POST /v1/grants/{agent_id}/token`: a new token for the grant; the old
/// one is refused at once.
pub async fn rotate_token(
    State(app): State<AppState>,
    person: Person,
    Path(agent_id): Path<String>,
) -> ApiResult<Json<Value>> {
    super::tray_only(
        &app,
        &person,
        HumanOnlyAction::ManageGrants,
        "POST /v1/grants/{agent_id}/token",
    )
    .await?;
    let agent = AgentId::parse(&agent_id).map_err(|_| ServiceError::NotFound("agent grant"))?;
    let mut tx = app.db.read().await.map_err(ServiceError::from)?;
    let record = grants::get(&mut tx, &agent).await?;
    tx.rollback().await.map_err(ServiceError::from)?;
    let record = record.ok_or(ServiceError::NotFound("agent grant"))?;
    if record.agent_kind() == AgentKind::Assistant {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "assistant_has_no_token",
            "the Refab Assistant runs inside the server and has no token",
        ));
    }
    let mut tx = app.db.read().await.map_err(ServiceError::from)?;
    let local = grants::local_id(&mut tx).await?;
    tx.rollback().await.map_err(ServiceError::from)?;
    if local.as_ref() == Some(&agent) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "local_grant_has_no_token",
            "Claude on this PC reads its token itself and it is never shown; turn it off and on again for a new one",
        ));
    }
    if record.grant.revoked {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "grant_revoked",
            "the grant is revoked; create a new grant instead",
        ));
    }
    let token = issue(&*app.secrets, &agent)
        .await
        .map_err(super::store_unavailable)?;
    activity::record_alone(
        &app.db,
        Entry::new(ActorRef::from(&person), "grant.token_rotated", Outcome::Ok)
            .subject(agent.as_str()),
    )
    .await
    .map_err(ServiceError::from)?;
    Ok(Json(json!({ "token": token.expose() })))
}
