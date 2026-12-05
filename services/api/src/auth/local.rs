//! The install's local grant, "Claude on this PC" (ADR-0057, W-08;
//! `configuration.md`, "Agent grants").
//!
//! One grant at most, named `Claude on this PC`, with scopes exactly
//! `view, design, prepare, print` and every printer. Its token's hash is
//! kept like every grant's (`agent-token.<agent id>`); the token itself is
//! kept too, as the separate DPAPI secret `local-grant-token`, so that the
//! stdio launcher `refab-api mcp --local-grant`, run by Claude as the same
//! Windows user, can read it without any token in Claude's settings. No
//! route ever returns that token, and nothing logs it.
//!
//! All three routes are tray only (a phone gets `403 tray_only`, an agent
//! `403 human_only` from the [`Person`] extractor): only a person creates,
//! reads or removes the local grant, through the installer's checkbox or the
//! Windows app's switch (CLAUDE.md rule 6). No tool reaches them.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use refab_policy::HumanOnlyAction;
use refab_protocol::{AgentId, Secret};
use serde_json::{Map, Value, json};

use super::tokens;
use crate::error::ServiceError;
use crate::grants;
use crate::http::error::ApiError;
use crate::principal::Person;
use crate::secrets::{SecretError, SecretName, SecretStore};
use crate::state::AppState;

type ApiResult<T> = Result<T, ApiError>;

/// The secret holding the local grant's token.
pub fn token_name() -> SecretName {
    SecretName::new(SecretName::LOCAL_GRANT_TOKEN).expect("a valid secret name")
}

/// The grant the stored local token names, if it is shaped like a grant
/// token.
fn stored_agent(token: &Secret) -> Option<AgentId> {
    let parsed = super::parse(token.expose())?;
    (parsed.kind == super::Kind::Agent)
        .then(|| AgentId::parse(parsed.id).ok())
        .flatten()
}

/// Forget the stored local token if it is `agent`'s (a revoked grant).
pub async fn forget_token_of(
    secrets: &dyn SecretStore,
    agent: &AgentId,
) -> Result<(), SecretError> {
    let name = token_name();
    if let Some(token) = secrets.get(&name).await?
        && stored_agent(&token).is_none_or(|a| &a == agent)
    {
        secrets.delete(&name).await?;
    }
    Ok(())
}

/// The routes, registered by `http::router`.
pub fn routes() -> axum::Router<AppState> {
    axum::Router::new().route(
        "/v1/grants/local",
        axum::routing::get(get_local)
            .post(create_local)
            .delete(delete_local),
    )
}

async fn tray_only(app: &AppState, person: &Person, route: &str) -> ApiResult<()> {
    super::tray_only(app, person, HumanOnlyAction::ManageGrants, route).await
}

/// `GET /v1/grants/local` → `{grant}` (`null` when there is none).
pub async fn get_local(State(app): State<AppState>, person: Person) -> ApiResult<Json<Value>> {
    tray_only(&app, &person, "GET /v1/grants/local").await?;
    let mut tx = app.db.read().await.map_err(ServiceError::from)?;
    let grant = grants::local(&mut tx).await?;
    tx.rollback().await.map_err(ServiceError::from)?;
    Ok(Json(json!({ "grant": grant })))
}

/// `POST /v1/grants/local` → `201 {grant, created: true}` or
/// `200 {grant, created: false}`. Never the token.
pub async fn create_local(
    State(app): State<AppState>,
    person: Person,
) -> ApiResult<(StatusCode, Json<Value>)> {
    tray_only(&app, &person, "POST /v1/grants/local").await?;
    let (record, created) = grants::create_local(&app.db, &person).await?;
    let agent = &record.grant.agent_id;
    // A new grant gets its token; an existing one whose stored token is
    // missing or names another grant (lost, or a restored back-up) gets a
    // new one, so the launcher can always reach it.
    let name = token_name();
    let stored = app
        .secrets
        .get(&name)
        .await
        .map_err(super::store_unavailable)?;
    let current = !created && stored.as_ref().and_then(stored_agent).as_ref() == Some(agent);
    if !current {
        let token = tokens::issue(&*app.secrets, agent)
            .await
            .map_err(super::store_unavailable)?;
        app.secrets
            .put(&name, &token)
            .await
            .map_err(super::store_unavailable)?;
    }
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((status, Json(json!({ "grant": record, "created": created }))))
}

/// `DELETE /v1/grants/local` → `{revoked}`: the grant revoked, its token's
/// hash and the stored token deleted.
pub async fn delete_local(State(app): State<AppState>, person: Person) -> ApiResult<Json<Value>> {
    tray_only(&app, &person, "DELETE /v1/grants/local").await?;
    let mut tx = app.db.read().await.map_err(ServiceError::from)?;
    let local = grants::local(&mut tx).await?;
    tx.rollback().await.map_err(ServiceError::from)?;
    let Some(record) = local else {
        // Nothing to revoke; make sure no stray token is left.
        app.secrets
            .delete(&token_name())
            .await
            .map_err(super::store_unavailable)?;
        return Ok(Json(json!({ "revoked": false })));
    };
    let agent = record.grant.agent_id.clone();
    let mut changes = Map::new();
    changes.insert("revoked".into(), Value::Bool(true));
    grants::change(&app.db, &person, &agent, &changes).await?;
    tokens::forget(&*app.secrets, &agent)
        .await
        .map_err(super::store_unavailable)?;
    forget_token_of(&*app.secrets, &agent)
        .await
        .map_err(super::store_unavailable)?;
    Ok(Json(json!({ "revoked": true })))
}

#[cfg(test)]
mod tests;
