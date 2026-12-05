//! The design routes (`jobs-api.md`, "Designs"; P1-09). Reading takes a
//! person or an agent with `view`. Photos, finishing the capture,
//! abandoning and approving are a person's own buttons: those handlers
//! take a [`Person`], so an agent credential gets `403 human_only` before
//! the body is read, and the attempt is logged (`extract`). Approving a
//! version is human-only (`safety-policy.md`, "Designs (P1)"). Each
//! handler parses its input and makes one call to `crate::designs`.

use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use bytes::Bytes;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::designs::{self, ListDesigns};
use crate::error::ServiceError;
use crate::principal::{Person, Principal};
use crate::state::AppState;

use super::error::ApiError;

type ApiResult<T> = Result<T, ApiError>;

/// The design routes.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/designs", get(list))
        .route("/v1/designs/{design_id}", get(get_one))
        .route("/v1/design-versions/{version_id}", get(get_version))
        .route(
            "/v1/designs/{design_id}/photos",
            get(photos)
                .post(add_photo)
                // A photo is at most 20 MiB; a little over lets the service
                // answer `413 too_large` itself.
                .layer(DefaultBodyLimit::max(designs::photos::MAX_BYTES + 1024)),
        )
        .route(
            "/v1/designs/{design_id}/photos/{file_id}",
            delete(delete_photo),
        )
        .route(
            "/v1/designs/{design_id}/capture/finish",
            post(finish_capture),
        )
        .route("/v1/designs/{design_id}/abandon", post(abandon))
        .route("/v1/design-versions/{version_id}/approve", post(approve))
        .route("/v1/scale-card.pdf", get(scale_card))
}

/// The scale card's PDFs (`photos-to-cad.md`, "The scale card"), as P1-06
/// generated and committed them beside the photogrammetry worker.
const SCALE_CARD_A4: &[u8] = include_bytes!(
    "../../../workers/src/refab_workers/photogrammetry/scale_card/scale-card-v1-a4.pdf"
);
const SCALE_CARD_LETTER: &[u8] = include_bytes!(
    "../../../workers/src/refab_workers/photogrammetry/scale_card/scale-card-v1-letter.pdf"
);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScaleCardQuery {
    #[serde(default)]
    paper: Option<String>,
}

/// `GET /v1/scale-card.pdf?paper=a4|letter` (`view`; `a4` by default).
async fn scale_card(principal: Principal, Query(q): Query<ScaleCardQuery>) -> ApiResult<Response> {
    if !principal.may(refab_config::GrantScope::View) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "scope_missing",
            "the agent grant lacks the View scope",
        ));
    }
    let (pdf, name) = match q.paper.as_deref().unwrap_or("a4") {
        "a4" => (SCALE_CARD_A4, "refab-scale-card-v1-a4.pdf"),
        "letter" => (SCALE_CARD_LETTER, "refab-scale-card-v1-letter.pdf"),
        _ => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "paper must be a4 or letter",
            ));
        }
    };
    Ok((
        [
            (
                axum::http::header::CONTENT_TYPE,
                "application/pdf".to_owned(),
            ),
            (
                axum::http::header::CONTENT_DISPOSITION,
                format!("inline; filename=\"{name}\""),
            ),
        ],
        pdf,
    )
        .into_response())
}

/// A design service error as a response: `too_large` is `413`, `bad_photo`
/// `422`; the rest as every route maps them.
fn design_error(e: ServiceError) -> ApiError {
    let status = match e.code() {
        "too_large" => StatusCode::PAYLOAD_TOO_LARGE,
        "bad_photo" => StatusCode::UNPROCESSABLE_ENTITY,
        _ => return ApiError::from(e),
    };
    ApiError::new(status, e.code(), e.to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListQuery {
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    limit: Option<u32>,
}

async fn list(
    State(app): State<AppState>,
    principal: Principal,
    Query(q): Query<ListQuery>,
) -> ApiResult<Json<Value>> {
    let q = ListDesigns {
        project_id: q.project_id,
        // The route lists the active designs unless told otherwise.
        state: Some(q.state.unwrap_or_else(|| "active".into())),
        active_only: None,
        limit: q.limit,
    };
    let designs = designs::list(&app, &principal, q)
        .await
        .map_err(design_error)?;
    Ok(Json(json!({ "designs": designs })))
}

async fn get_one(
    State(app): State<AppState>,
    principal: Principal,
    Path(design_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let shown = designs::get(&app, &principal, &design_id, None)
        .await
        .map_err(design_error)?;
    Ok(Json(
        json!({ "design": shown.design, "version": shown.version }),
    ))
}

async fn get_version(
    State(app): State<AppState>,
    principal: Principal,
    Path(version_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let version = designs::get_version(&app, &principal, &version_id)
        .await
        .map_err(design_error)?;
    Ok(Json(json!({ "version": version })))
}

async fn photos(
    State(app): State<AppState>,
    principal: Principal,
    Path(design_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let photos = designs::photos(&app, &principal, &design_id)
        .await
        .map_err(design_error)?;
    Ok(Json(json!({ "photos": photos })))
}

async fn add_photo(
    State(app): State<AppState>,
    person: Person,
    Path(design_id): Path<String>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let jpeg = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("image/jpeg"));
    if !jpeg {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_photo",
            "a photo is sent as Content-Type: image/jpeg",
        ));
    }
    let added = designs::add_photo(&app, &person, &design_id, body)
        .await
        .map_err(design_error)?;
    let status = if added.created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((
        status,
        Json(json!({ "photo": added.photo, "photos": added.count })),
    )
        .into_response())
}

async fn delete_photo(
    State(app): State<AppState>,
    person: Person,
    Path((design_id, file_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let left = designs::delete_photo(&app, &person, &design_id, &file_id)
        .await
        .map_err(design_error)?;
    Ok(Json(json!({ "photos": left })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FinishCapture {
    scale_bar_mm: f64,
}

async fn finish_capture(
    State(app): State<AppState>,
    person: Person,
    Path(design_id): Path<String>,
    body: Result<Json<FinishCapture>, axum::extract::rejection::JsonRejection>,
) -> ApiResult<Response> {
    let Json(req) = body?;
    let shown = designs::finish_capture(&app, &person, &design_id, req.scale_bar_mm)
        .await
        .map_err(design_error)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "design": shown.design })),
    )
        .into_response())
}

/// `{}` or no body.
fn empty_body(body: &Bytes) -> ApiResult<()> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(());
    }
    match serde_json::from_slice::<serde_json::Map<String, Value>>(body) {
        Ok(m) if m.is_empty() => Ok(()),
        _ => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "the body is {} or empty",
        )),
    }
}

async fn abandon(
    State(app): State<AppState>,
    person: Person,
    Path(design_id): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    empty_body(&body)?;
    let shown = designs::abandon(&app, &Principal::Person(person), &design_id)
        .await
        .map_err(design_error)?;
    Ok(Json(json!({ "design": shown.design })))
}

/// Human-only: the [`Person`] extractor refuses every agent credential
/// before the body is read, and logs the attempt.
async fn approve(
    State(app): State<AppState>,
    person: Person,
    Path(version_id): Path<String>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    empty_body(&body)?;
    let shown = designs::approve(&app, &person, &version_id)
        .await
        .map_err(design_error)?;
    Ok(Json(
        json!({ "design": shown.design, "version": shown.version }),
    ))
}
