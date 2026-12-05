//! The back-up and restore routes (jobs-api spec, "Back-up and restore"):
//! tray only. An agent gets `403 human_only` from the [`Person`] extractor
//! and a paired phone `403 tray_only`, both logged, before the body is read.

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use bytes::Bytes;
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{BackupError, MAX_RESTORE_BYTES};
use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::error::ServiceError;
use crate::http::error::ApiError;
use crate::principal::{Person, PersonVia};
use crate::state::AppState;

/// The two routes.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/backup", post(backup))
        // The back-up is the body (up to 16 GiB), streamed to disk.
        .route(
            "/v1/restore",
            post(restore).layer(DefaultBodyLimit::disable()),
        )
}

fn api_error(e: BackupError) -> ApiError {
    match e {
        BackupError::Service(e) => e.into(),
        BackupError::Bad(why) => ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "bad_backup", why),
        BackupError::TooNew => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "backup_too_new",
            "This back-up was made by a newer Refab. Update Refab, then restore it.",
        ),
        BackupError::TooLarge => ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "The back-up is larger than 16 GiB.",
        ),
    }
}

/// Only the person at the PC, in the tray: a phone is refused and the
/// refusal logged.
async fn tray_only(app: &AppState, person: &Person, route: &str) -> Result<(), ApiError> {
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
        "Back-up and restore are done in Refab on the PC.",
    ))
}

/// `POST /v1/backup`: the archive, streamed from its temporary file, which
/// is removed once the response is sent (or dropped).
async fn backup(State(app): State<AppState>, person: Person) -> Result<Response, ApiError> {
    tray_only(&app, &person, "POST /v1/backup").await?;
    let made = super::create(&app, &person).await.map_err(api_error)?;
    let file = tokio::fs::File::open(&made.path)
        .await
        .map_err(|e| ApiError::from(ServiceError::Unavailable(format!("backup: {e}"))))?;
    let length = made.bytes;
    let disposition = format!("attachment; filename=\"{}\"", made.file_name);
    // The file is closed before the guard removes it (fields drop in
    // order), which Windows needs.
    struct Sending {
        file: tokio::fs::File,
        _made: super::Backup,
    }
    let stream =
        futures_util::stream::unfold(Some(Sending { file, _made: made }), |state| async move {
            let mut s = state?;
            let mut buf = vec![0u8; 256 * 1024];
            match s.file.read(&mut buf).await {
                Ok(0) => None,
                Ok(n) => {
                    buf.truncate(n);
                    Some((Ok::<Bytes, std::io::Error>(Bytes::from(buf)), Some(s)))
                }
                Err(e) => Some((Err(e), None)),
            }
        });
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

/// `POST /v1/restore`: the person and the printers are checked before the
/// body is read; the body goes to a temporary file, then is staged.
async fn restore(
    State(app): State<AppState>,
    person: Person,
    body: Body,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    tray_only(&app, &person, "POST /v1/restore").await?;
    super::restore_allowed(&app.db).await.map_err(api_error)?;
    let path = super::work_file(&app, "zip").map_err(api_error)?;
    let received = receive(&path, body).await;
    let staged = match received {
        Ok(()) => super::stage(&app, &person, &path).await,
        Err(e) => Err(e),
    };
    let _ = tokio::fs::remove_file(&path).await;
    let staged = staged.map_err(api_error)?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "restore": staged, "restart": true })),
    ))
}

/// Write the request body to `path`, refusing more than 16 GiB.
async fn receive(path: &std::path::Path, body: Body) -> Result<(), BackupError> {
    let unavailable = |e: std::io::Error| {
        BackupError::Service(ServiceError::Unavailable(format!("restore: {e}")))
    };
    let mut file = tokio::fs::File::create(path).await.map_err(unavailable)?;
    let mut stream = body.into_data_stream();
    let mut total: u64 = 0;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| {
            BackupError::Service(ServiceError::BadRequest(
                "the upload was interrupted".into(),
            ))
        })?;
        total = total.saturating_add(chunk.len() as u64);
        if total > MAX_RESTORE_BYTES {
            return Err(BackupError::TooLarge);
        }
        file.write_all(&chunk).await.map_err(unavailable)?;
    }
    file.flush().await.map_err(unavailable)?;
    file.sync_all().await.map_err(unavailable)?;
    Ok(())
}
