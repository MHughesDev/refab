//! The project routes (projects spec, "HTTP API"; P1-13). Reading takes a
//! person or an agent with `view`; every change but creating a project and
//! adding a note through the tools is a person's own: these handlers take a
//! [`Person`], so an agent credential gets `403 human_only` before the body
//! is read, and the attempt is logged (`extract`). Each handler parses its
//! input and makes one call to `crate::projects`.

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use bytes::Bytes;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::error::ServiceError;
use crate::principal::{Person, Principal};
use crate::projects::{self, ImportSource, ListProjects, ProjectChange, manifest::Role};
use crate::state::AppState;

use super::error::ApiError;

type ApiResult<T> = Result<T, ApiError>;
type JsonBody<T> = Result<Json<T>, axum::extract::rejection::JsonRejection>;

/// The project routes.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/projects", get(list))
        // The archive is the body (up to 4 GiB), streamed to disk.
        .route(
            "/v1/projects/import",
            post(import).layer(DefaultBodyLimit::disable()),
        )
        .route("/v1/projects/rebuild", post(rebuild))
        .route(
            "/v1/projects/{project_id}",
            get(get_one).patch(change).delete(delete),
        )
        .route("/v1/projects/{project_id}/files", get(files))
        .route("/v1/projects/{project_id}/notes", post(add_note))
        .route(
            "/v1/projects/{project_id}/notes/{note_id}",
            patch(edit_note).delete(delete_note),
        )
        .route("/v1/projects/{project_id}/export", get(export))
}

/// A project service error as a response: `bad_project` is `422`, a body or
/// an export over 4 GiB is `413`; the rest as every route maps them.
fn project_error(e: ServiceError) -> ApiError {
    let status = match e.code() {
        "bad_project" => StatusCode::UNPROCESSABLE_ENTITY,
        "too_large" | "export_too_large" => StatusCode::PAYLOAD_TOO_LARGE,
        _ => return ApiError::from(e),
    };
    ApiError::new(status, e.code(), e.to_string())
}

async fn list(
    State(app): State<AppState>,
    principal: Principal,
    Query(q): Query<ListProjects>,
) -> ApiResult<Json<Value>> {
    let projects = projects::list(&app, &principal, q)
        .await
        .map_err(project_error)?;
    Ok(Json(json!({ "projects": projects })))
}

async fn get_one(
    State(app): State<AppState>,
    principal: Principal,
    Path(project_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let project = projects::get(&app, &principal, &project_id)
        .await
        .map_err(project_error)?;
    Ok(Json(json!({ "project": project })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FilesQuery {
    #[serde(default)]
    role: Option<Role>,
}

async fn files(
    State(app): State<AppState>,
    principal: Principal,
    Path(project_id): Path<String>,
    Query(q): Query<FilesQuery>,
) -> ApiResult<Json<Value>> {
    let files = projects::files(&app, &principal, &project_id, q.role)
        .await
        .map_err(project_error)?;
    Ok(Json(json!({ "files": files })))
}

async fn change(
    State(app): State<AppState>,
    person: Person,
    Path(project_id): Path<String>,
    body: JsonBody<ProjectChange>,
) -> ApiResult<Json<Value>> {
    let Json(req) = body?;
    let project = projects::change(&app, &person, &project_id, req)
        .await
        .map_err(project_error)?;
    Ok(Json(json!({ "project": project })))
}

async fn delete(
    State(app): State<AppState>,
    person: Person,
    Path(project_id): Path<String>,
) -> ApiResult<Json<Value>> {
    projects::delete(&app, &person, &project_id)
        .await
        .map_err(project_error)?;
    Ok(Json(json!({ "deleted": true })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoteBody {
    text: String,
}

async fn add_note(
    State(app): State<AppState>,
    person: Person,
    Path(project_id): Path<String>,
    body: JsonBody<NoteBody>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let Json(req) = body?;
    let note = projects::add_note(&app, &Principal::Person(person), &project_id, req.text)
        .await
        .map_err(project_error)?;
    Ok((StatusCode::CREATED, Json(json!({ "note": note }))))
}

async fn edit_note(
    State(app): State<AppState>,
    person: Person,
    Path((project_id, note_id)): Path<(String, String)>,
    body: JsonBody<NoteBody>,
) -> ApiResult<Json<Value>> {
    let Json(req) = body?;
    let note = projects::edit_note(&app, &person, &project_id, &note_id, req.text)
        .await
        .map_err(project_error)?;
    Ok(Json(json!({ "note": note })))
}

async fn delete_note(
    State(app): State<AppState>,
    person: Person,
    Path((project_id, note_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    projects::delete_note(&app, &person, &project_id, &note_id)
        .await
        .map_err(project_error)?;
    Ok(Json(json!({ "deleted": true })))
}

async fn rebuild(State(app): State<AppState>, _person: Person) -> ApiResult<Json<Value>> {
    let rebuilt = projects::rebuild(&app).await.map_err(project_error)?;
    Ok(Json(json!(rebuilt)))
}

/// The export, streamed from its temporary file, which is removed once the
/// response is sent (or dropped).
async fn export(
    State(app): State<AppState>,
    person: Person,
    Path(project_id): Path<String>,
) -> ApiResult<Response> {
    let export = projects::export(&app, &person, &project_id)
        .await
        .map_err(project_error)?;
    let file = tokio::fs::File::open(&export.path)
        .await
        .map_err(|e| ApiError::from(ServiceError::Unavailable(format!("export: {e}"))))?;
    let length = export.bytes;
    let disposition = format!("attachment; filename=\"{}\"", export.file_name);
    // The file is closed before the export's guard removes it (fields drop
    // in order), which Windows needs.
    struct Sending {
        file: tokio::fs::File,
        _export: projects::Export,
    }
    let stream = futures_util::stream::unfold(
        Some(Sending {
            file,
            _export: export,
        }),
        |state| async move {
            let mut s = state?;
            let mut buf = vec![0u8; 64 * 1024];
            match s.file.read(&mut buf).await {
                Ok(0) => None,
                Ok(n) => {
                    buf.truncate(n);
                    Some((Ok::<Bytes, std::io::Error>(Bytes::from(buf)), Some(s)))
                }
                Err(e) => Some((Err(e), None)),
            }
        },
    );
    let mut res = (StatusCode::OK, Body::from_stream(stream)).into_response();
    let headers = res.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    if let Ok(v) = HeaderValue::from_str(&disposition) {
        headers.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(res)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportByFile {
    file_id: String,
}

/// `POST /v1/projects/import`: the archive as the body, or `{file_id}` of
/// a file the person uploaded. The person is checked before the body is
/// read; the body goes to a temporary file, at most 4 GiB (`413
/// too_large`).
async fn import(
    State(app): State<AppState>,
    person: Person,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let json_body = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|c| c.starts_with("application/json"));
    let source = if json_body {
        let bytes = axum::body::to_bytes(body, 4096)
            .await
            .map_err(|_| ServiceError::BadRequest("the body must be {\"file_id\": …}".into()))?;
        let req: ImportByFile = serde_json::from_slice(&bytes)
            .map_err(|_| ServiceError::BadRequest("the body must be {\"file_id\": …}".into()))?;
        ImportSource::File(req.file_id)
    } else {
        let path = projects::staging_file(&app).map_err(project_error)?;
        let staged = receive(&path, body).await;
        if let Err(e) = staged {
            let _ = tokio::fs::remove_file(&path).await;
            return Err(project_error(e));
        }
        ImportSource::Staged(path)
    };
    let project = projects::import(&app, &person, source)
        .await
        .map_err(project_error)?;
    Ok((StatusCode::CREATED, Json(json!({ "project": project }))))
}

/// Write the request body to `path`, refusing more than 4 GiB.
async fn receive(path: &std::path::Path, body: Body) -> Result<(), ServiceError> {
    let unavailable = |e: std::io::Error| ServiceError::Unavailable(format!("import: {e}"));
    let mut file = tokio::fs::File::create(path).await.map_err(unavailable)?;
    let mut stream = body.into_data_stream();
    let mut total: u64 = 0;
    while let Some(chunk) = stream.next().await {
        let chunk =
            chunk.map_err(|_| ServiceError::BadRequest("the upload was interrupted".into()))?;
        total = total.saturating_add(chunk.len() as u64);
        if total > projects::archive::MAX_ARCHIVE_BYTES {
            return Err(ServiceError::Conflict {
                code: "too_large",
                message: "the archive is larger than 4 GiB".into(),
            });
        }
        file.write_all(&chunk).await.map_err(unavailable)?;
    }
    file.flush().await.map_err(unavailable)?;
    file.sync_all().await.map_err(unavailable)?;
    Ok(())
}
