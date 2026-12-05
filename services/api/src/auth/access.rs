//! The one agent-access switch (ADR-0059; safety policy, "Agent access"):
//!
//! - `GET /v1/agents/access` → `{"access": "limited" | "full"}`;
//! - `PUT /v1/agents/access` `{"access"}` → the level now; a change is
//!   logged as `agents.access_changed`.
//!
//! Human-only: a person from the tray or a paired phone. An agent's
//! credential, the Refab Assistant's included, gets `403 human_only` from
//! the [`Person`] extractor, which logs the attempt. No tool calls these.

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use refab_config::AgentAccess;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::grants;
use crate::http::error::ApiError;
use crate::principal::Person;
use crate::state::AppState;

type ApiResult<T> = Result<T, ApiError>;
type JsonBody<T> = Result<Json<T>, axum::extract::rejection::JsonRejection>;

/// The routes, registered by `http::router`.
pub fn routes() -> Router<AppState> {
    Router::new().route("/v1/agents/access", get(read).put(set))
}

async fn read(State(app): State<AppState>, _person: Person) -> ApiResult<Json<Value>> {
    let level = grants::access_now(&app.db).await?;
    Ok(Json(json!({ "access": level })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetAccess {
    access: AgentAccess,
}

async fn set(
    State(app): State<AppState>,
    person: Person,
    body: JsonBody<SetAccess>,
) -> ApiResult<Json<Value>> {
    let Json(req) = body?;
    let level = grants::set_access(&app.db, &person, req.access).await?;
    Ok(Json(json!({ "access": level })))
}
