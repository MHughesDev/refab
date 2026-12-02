//! The Assistant's HTTP routes (app-socket.md), all for a person only (an
//! agent gets `403 human_only`):
//! - `GET /v1/app/socket`: the app socket ([`super::socket`]);
//! - `GET /v1/assistant`: settings, this month's usage and the status;
//! - `PATCH /v1/assistant/settings`: change the settings;
//! - `GET /v1/assistant/conversation`: the latest messages.

use axum::extract::{Query, State};
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::store::{self, SettingsChange};
use super::{for_app, socket};
use crate::error::ServiceError;
use crate::http::error::ApiError;
use crate::principal::Person;
use crate::state::AppState;

type JsonBody<T> = Result<Json<T>, axum::extract::rejection::JsonRejection>;

/// The routes, to merge into the API router.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(socket::APP_SOCKET_PATH, get(socket::upgrade))
        .route("/v1/assistant", get(overview))
        .route(
            "/v1/assistant/settings",
            axum::routing::patch(change_settings),
        )
        .route("/v1/assistant/conversation", get(conversation))
}

async fn overview(State(app): State<AppState>, _person: Person) -> Result<Json<Value>, ApiError> {
    let settings = store::settings(&app.db).await?;
    let month = store::month(app.clock.now());
    let used = store::usage(&app.db, &month).await?;
    let status = for_app(&app).refresh_status().await;
    Ok(Json(json!({
        "settings": settings,
        "usage": {"month": month, "used_tokens": used, "cap_tokens": settings.monthly_cap_tokens},
        "status": status,
    })))
}

async fn change_settings(
    State(app): State<AppState>,
    person: Person,
    body: JsonBody<SettingsChange>,
) -> Result<Json<Value>, ApiError> {
    let Json(change) = body?;
    let settings = store::change_settings(&app.db, &person, &change).await?;
    for_app(&app).refresh_status().await;
    Ok(Json(json!({ "settings": settings })))
}

#[derive(Deserialize)]
struct ConversationQuery {
    #[serde(default)]
    limit: Option<i64>,
}

async fn conversation(
    State(app): State<AppState>,
    _person: Person,
    Query(q): Query<ConversationQuery>,
) -> Result<Json<Value>, ApiError> {
    let limit = q.limit.unwrap_or(50);
    if !(1..=200).contains(&limit) {
        return Err(ServiceError::BadRequest("limit must be 1 to 200".into()).into());
    }
    let messages = store::recent(&app.db, limit).await?;
    Ok(Json(json!({ "messages": messages })))
}
