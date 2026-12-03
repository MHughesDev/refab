//! The Assistant's HTTP routes (app-socket.md), all for a person only (an
//! agent, the Assistant's own grant included, gets `403 human_only`):
//! - `GET /v1/app/socket`: the app socket ([`super::socket`]);
//! - `GET /v1/assistant`: settings, keys (whether set; never a value),
//!   this month's usage, the status and the last Check connection;
//! - `PATCH /v1/assistant/settings`: change the settings (provider,
//!   address, model, cap, retention: safety keys, ADR-0038), optionally
//!   saving an agent's proposal (`proposal_id`);
//! - `POST /v1/assistant/check`: Check connection;
//! - `GET /v1/assistant/models`: the OpenAI-compatible endpoint's models;
//! - `GET /v1/assistant/conversation`: the latest messages.

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::check::{self, NotRun};
use super::store::{self, Provider, SettingsChange, SettingsError};
use super::{for_app, net, socket};
use crate::error::ServiceError;
use crate::http::error::ApiError;
use crate::principal::Person;
use crate::secrets::{SecretName, bound};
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
        .route("/v1/assistant/check", post(check_connection))
        .route("/v1/assistant/models", get(list_models))
        .route("/v1/assistant/conversation", get(conversation))
}

fn unavailable(e: crate::secrets::SecretError) -> ApiError {
    ServiceError::Unavailable(e.to_string()).into()
}

/// `GET /v1/assistant`'s document (also `PATCH`'s answer).
pub async fn document(app: &AppState) -> Result<Value, ApiError> {
    let settings = store::settings(&app.db).await?;
    let month = store::month(app.clock.now());
    let (used, estimated) = store::usage_of(&app.db, &month).await?;
    let anthropic_set = app
        .secrets
        .get(&SecretName::new(SecretName::MODEL_API_KEY).map_err(unavailable)?)
        .await
        .map_err(unavailable)?
        .is_some();
    let openai_set = app
        .secrets
        .get(&SecretName::new(SecretName::OPENAI_COMPATIBLE_API_KEY).map_err(unavailable)?)
        .await
        .map_err(unavailable)?
        .is_some();
    let origin = bound::get(&*app.secrets)
        .await
        .map_err(unavailable)?
        .map(|b| b.origin);
    let matches = origin.is_some() && origin == settings.origin();
    let status = for_app(app).refresh_status().await;
    let check = store::last_check(&app.db, &settings).await?;
    Ok(json!({
        "settings": settings,
        "keys": {
            "model_api_key": {"set": anthropic_set},
            "openai_compatible_api_key": {"set": openai_set, "origin": origin, "matches": matches},
        },
        "usage": {
            "month": month,
            "used_tokens": used,
            "cap_tokens": settings.monthly_cap_tokens,
            "estimated": estimated,
        },
        "status": status,
        "check": check,
    }))
}

async fn overview(State(app): State<AppState>, _person: Person) -> Result<Json<Value>, ApiError> {
    Ok(Json(document(&app).await?))
}

async fn change_settings(
    State(app): State<AppState>,
    person: Person,
    body: JsonBody<SettingsChange>,
) -> Result<Json<Value>, ApiError> {
    let Json(change) = body?;
    let own = for_app(&app).providers.own.clone();
    let now = crate::db::ts(app.clock.now());
    match store::change_settings(&app.db, &person, &change, &own, now).await {
        Ok(_) => {}
        Err(SettingsError::Invalid {
            key,
            reason,
            message,
        }) => {
            let mut err = ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "invalid_value", message)
                .with("key", key);
            if let Some(reason) = reason {
                err = err.with("detail", json!({"reason": reason}));
            }
            return Err(err);
        }
        Err(SettingsError::VersionConflict) => {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "version_conflict",
                "the settings changed since they were read; nothing changed",
            ));
        }
        Err(SettingsError::Service(e)) => return Err(e.into()),
    }
    for_app(&app).settings_changed().await;
    Ok(Json(document(&app).await?))
}

async fn check_connection(
    State(app): State<AppState>,
    person: Person,
) -> Result<Json<Value>, ApiError> {
    match for_app(&app).check_connection(&person).await {
        Ok(record) => Ok(Json(json!(record))),
        Err(NotRun::TurnedOff) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "turned_off",
            "the Assistant is off: there is no model to check",
        )),
        Err(NotRun::UsageCapReached) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "usage_cap_reached",
            "this month's limit is reached",
        )),
        Err(NotRun::Running) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "check_running",
            "a check is already running",
        )),
        Err(NotRun::RateLimited) => Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "at most 6 checks a minute",
        )),
        Err(NotRun::Service(e)) => Err(e.into()),
    }
}

async fn list_models(
    State(app): State<AppState>,
    _person: Person,
) -> Result<Json<Value>, ApiError> {
    let settings = store::settings(&app.db).await?;
    let (Provider::OpenaiCompatible, Some(base)) =
        (settings.provider, settings.base_url.as_deref())
    else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_openai_compatible",
            "the list of models is for an OpenAI-compatible endpoint",
        ));
    };
    let assistant = for_app(&app);
    let Some(model) = assistant.providers.openai(base, net::CHECK_TIMEOUT) else {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "model_unreachable",
            check::unreachable_line("tls"),
        )
        .with("detail", "tls"));
    };
    let key = bound::get(&*app.secrets)
        .await
        .map_err(unavailable)?
        .and_then(|b| b.for_origin(settings.origin().as_deref()).cloned());
    match model.list_models(key.as_ref()).await {
        Ok(models) => Ok(Json(json!({ "models": models }))),
        Err(e) => {
            let detail = match &e {
                super::model::ModelError::Unreachable(u) => u.code(),
                super::model::ModelError::Unauthorized { .. } => "unauthorized",
                super::model::ModelError::Rejected { .. } => "rejected",
            };
            Err(ApiError::new(
                StatusCode::BAD_GATEWAY,
                "model_unreachable",
                check::unreachable_line(detail),
            )
            .with("detail", detail))
        }
    }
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
