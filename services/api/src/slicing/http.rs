//! The slicer routes (G-01; jobs-api spec, "Slicer"). Every route is a
//! person's: an agent gets `403 human_only` from the [`Person`] extractor.
//! Searching and choosing run programs on the PC, so they are tray only: a
//! paired phone gets `403 tray_only`, logged, before the body is read. The
//! phone reads `GET` for its one read-only line.

use std::path::PathBuf;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::error::ServiceError;
use crate::http::error::ApiError;
use crate::principal::{Person, PersonVia};
use crate::state::AppState;

type ApiResult<T> = Result<T, ApiError>;

/// The three routes.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/slicer", get(get_slicer).put(choose))
        .route("/v1/slicer/find", post(find_again))
}

/// Only the person at the PC: a phone is refused and the refusal logged.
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
        "The slicer is chosen in Refab on the PC.",
    ))
}

/// `not_a_slicer` is `422`; the rest as every route maps them.
fn slicer_error(e: ServiceError) -> ApiError {
    match e.code() {
        "not_a_slicer" => ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, e.code(), e.to_string()),
        _ => ApiError::from(e),
    }
}

/// `PUT /v1/slicer`'s body.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choose {
    path: PathBuf,
}

async fn get_slicer(State(app): State<AppState>, _person: Person) -> ApiResult<Json<Value>> {
    let slicer = super::status(&app, false).await;
    Ok(Json(json!({ "slicer": slicer })))
}

async fn find_again(State(app): State<AppState>, person: Person) -> ApiResult<Json<Value>> {
    tray_only(&app, &person, "POST /v1/slicer/find").await?;
    let slicer = super::find_again(&app, &person)
        .await
        .map_err(slicer_error)?;
    Ok(Json(json!({ "slicer": slicer })))
}

async fn choose(
    State(app): State<AppState>,
    person: Person,
    body: Result<Json<Choose>, axum::extract::rejection::JsonRejection>,
) -> ApiResult<Json<Value>> {
    tray_only(&app, &person, "PUT /v1/slicer").await?;
    let Json(req) = body?;
    let slicer = super::choose(&app, &person, req.path)
        .await
        .map_err(slicer_error)?;
    Ok(Json(json!({ "slicer": slicer })))
}
