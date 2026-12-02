//! The HTTP API: the app's front door for what a person does (architecture
//! "Components", ADR-0021). Handlers parse, authenticate and call one
//! application service; they hold no business rule.
//!
//! Human-only endpoints take a [`HumanUser`]: approve, deny, bed-clear,
//! cancel, Stop Printer, the kill switch, settings, grants and secrets (a
//! printer's access code). An agent credential gets `403 human_only`.

pub mod error;
pub mod extract;

use std::time::Instant;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, MatchedPath, Path, Query, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use bytes::Bytes;
use refab_config::GrantScope;
use refab_protocol::{AgentId, PrinterId};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::auth::{HumanUser, Principal};
use crate::config::{self, ChangeRequest, Target};
use crate::error::ServiceError;
use crate::files::{self, LOCAL_MAX_BYTES, NewFile};
use crate::fleet::{self, AddPrinter};
use crate::state::AppState;
use crate::{accounts, activity};
use error::ApiError;

type ApiResult<T> = Result<T, ApiError>;
type JsonBody<T> = Result<Json<T>, axum::extract::rejection::JsonRejection>;

/// The router with every route.
pub fn router(state: AppState) -> Router {
    let local_objects = Router::new()
        .route("/v1/local-objects/{*key}", put(local_put).get(local_get))
        .layer(DefaultBodyLimit::max(LOCAL_MAX_BYTES));
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/v1/me", get(me))
        .route("/v1/grants", get(list_grants))
        .route("/v1/grants/{agent_id}", axum::routing::patch(change_grant))
        .route("/v1/devices", get(list_devices))
        .route("/v1/printers", get(list_printers).post(add_printer))
        .route(
            "/v1/printers/{printer_id}",
            get(get_printer).delete(remove_printer),
        )
        .route("/v1/printers/{printer_id}/stop", post(stop_printer))
        .route(
            "/v1/settings/{scope}/{id}",
            get(get_settings).patch(patch_settings),
        )
        .route("/v1/settings/{scope}/{id}/versions", get(settings_versions))
        .route("/v1/settings/{scope}/{id}/revert", post(revert_settings))
        .route("/v1/files", post(create_file))
        .route("/v1/files/{file_id}", get(get_file))
        .route("/v1/files/{file_id}/complete", post(complete_file))
        .route("/v1/files/{file_id}/download", get(download_file))
        .route("/v1/activity", get(list_activity))
        // Human-only job and account controls. Their logic is built by M1-10
        // (jobs, approvals, kill switch); the routes and the human-only gate
        // are here so no agent credential can ever reach them.
        .route("/v1/jobs/{job_id}/approve", post(job_approve))
        .route("/v1/jobs/{job_id}/deny", post(job_deny))
        .route("/v1/jobs/{job_id}/bed-clear", post(job_bed_clear))
        .route("/v1/jobs/{job_id}/cancel", post(job_cancel))
        .route("/v1/kill-switch", post(kill_switch))
        .merge(local_objects)
        .layer(middleware::from_fn(log_requests))
        .with_state(state)
}

/// One log line per request: method, route template, status, duration. Never
/// the URL (it may hold a signature), headers or body.
async fn log_requests(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "unmatched".to_owned(), |p| p.as_str().to_owned());
    let started = Instant::now();
    let res = next.run(req).await;
    tracing::info!(
        target: "refab_api::http",
        %method,
        route = %route,
        status = res.status().as_u16(),
        ms = started.elapsed().as_millis() as u64,
        "request"
    );
    res
}

fn need(principal: &Principal, scope: GrantScope) -> ApiResult<()> {
    if principal.may(scope) {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "scope_missing",
            format!("the agent grant lacks the {scope:?} scope"),
        ))
    }
}

fn parse_printer(id: &str) -> ApiResult<PrinterId> {
    PrinterId::parse(id).map_err(|_| ServiceError::NotFound("printer").into())
}

async fn me(principal: Principal) -> ApiResult<Json<Value>> {
    Ok(Json(match &principal {
        Principal::Human(h) => json!({
            "kind": "user",
            "account_id": h.account_id(),
            "user_id": h.user_id(),
        }),
        Principal::Agent(a) => json!({
            "kind": "agent",
            "account_id": a.account_id(),
            "agent_id": a.agent_id(),
        }),
    }))
}

async fn list_grants(State(app): State<AppState>, principal: Principal) -> ApiResult<Json<Value>> {
    need(&principal, GrantScope::View)?;
    let mut tx = app
        .db
        .tenant(principal.account_id())
        .await
        .map_err(ServiceError::from)?;
    let grants = accounts::list_grants(&mut tx).await?;
    tx.commit().await.map_err(ServiceError::from)?;
    Ok(Json(json!({ "grants": grants })))
}

async fn change_grant(
    State(app): State<AppState>,
    human: HumanUser,
    Path(agent_id): Path<String>,
    body: JsonBody<Map<String, Value>>,
) -> ApiResult<Json<Value>> {
    let Json(changes) = body?;
    let agent = AgentId::parse(&agent_id).map_err(|_| ServiceError::NotFound("agent grant"))?;
    let record = accounts::change_grant(&app.db, &human, &agent, &changes).await?;
    Ok(Json(json!({ "grant": record })))
}

async fn list_devices(State(app): State<AppState>, principal: Principal) -> ApiResult<Json<Value>> {
    need(&principal, GrantScope::View)?;
    let mut tx = app
        .db
        .tenant(principal.account_id())
        .await
        .map_err(ServiceError::from)?;
    let devices = fleet::list_devices(&mut tx).await?;
    tx.commit().await.map_err(ServiceError::from)?;
    Ok(Json(json!({ "devices": devices })))
}

async fn list_printers(
    State(app): State<AppState>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    need(&principal, GrantScope::View)?;
    let mut tx = app
        .db
        .tenant(principal.account_id())
        .await
        .map_err(ServiceError::from)?;
    let mut printers = fleet::list_printers(&mut tx).await?;
    tx.commit().await.map_err(ServiceError::from)?;
    if let Principal::Agent(a) = &principal {
        printers.retain(|p| PrinterId::parse(&p.printer_id).is_ok_and(|id| a.allows_printer(&id)));
    }
    Ok(Json(json!({ "printers": printers })))
}

async fn get_printer(
    State(app): State<AppState>,
    principal: Principal,
    Path(printer_id): Path<String>,
) -> ApiResult<Json<Value>> {
    need(&principal, GrantScope::View)?;
    let printer = parse_printer(&printer_id)?;
    if let Principal::Agent(a) = &principal
        && !a.allows_printer(&printer)
    {
        return Err(ServiceError::NotFound("printer").into());
    }
    let mut tx = app
        .db
        .tenant(principal.account_id())
        .await
        .map_err(ServiceError::from)?;
    let record = fleet::get_printer(&mut tx, &printer).await?;
    tx.commit().await.map_err(ServiceError::from)?;
    Ok(Json(json!({ "printer": record })))
}

async fn add_printer(
    State(app): State<AppState>,
    human: HumanUser,
    body: JsonBody<AddPrinter>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let Json(req) = body?;
    let added = fleet::add_printer(&app, &human, req).await?;
    Ok((StatusCode::CREATED, Json(json!(added))))
}

async fn remove_printer(
    State(app): State<AppState>,
    human: HumanUser,
    Path(printer_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let printer = parse_printer(&printer_id)?;
    let relayed = fleet::remove_printer(&app, &human, &printer).await?;
    Ok(Json(json!({ "removed": true, "relayed": relayed })))
}

async fn stop_printer(
    State(app): State<AppState>,
    human: HumanUser,
    Path(printer_id): Path<String>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let printer = parse_printer(&printer_id)?;
    fleet::stop_printer(&app, &human, &printer).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "sent": "printer.emergency_stop" })),
    ))
}

async fn get_settings(
    State(app): State<AppState>,
    principal: Principal,
    Path((scope, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    need(&principal, GrantScope::View)?;
    let account = principal.account_id();
    let target = Target::parse(&scope, &id, account)?;
    let mut tx = app.db.tenant(account).await.map_err(ServiceError::from)?;
    let doc = config::get(&mut tx, account, &target).await?;
    tx.commit().await.map_err(ServiceError::from)?;
    Ok(Json(json!(doc)))
}

async fn patch_settings(
    State(app): State<AppState>,
    human: HumanUser,
    Path((scope, id)): Path<(String, String)>,
    body: JsonBody<ChangeRequest>,
) -> ApiResult<Json<Value>> {
    let Json(req) = body?;
    let target = Target::parse(&scope, &id, human.account_id())?;
    let changed = config::change_as_user(&app, &human, &target, &req).await?;
    Ok(Json(json!(changed)))
}

async fn settings_versions(
    State(app): State<AppState>,
    principal: Principal,
    Path((scope, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    need(&principal, GrantScope::View)?;
    let account = principal.account_id();
    let target = Target::parse(&scope, &id, account)?;
    let mut tx = app.db.tenant(account).await.map_err(ServiceError::from)?;
    let versions = config::versions(&mut tx, account, &target).await?;
    tx.commit().await.map_err(ServiceError::from)?;
    Ok(Json(json!({ "versions": versions })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevertRequest {
    to_version: i64,
    #[serde(default)]
    base_version: Option<i64>,
}

async fn revert_settings(
    State(app): State<AppState>,
    human: HumanUser,
    Path((scope, id)): Path<(String, String)>,
    body: JsonBody<RevertRequest>,
) -> ApiResult<Json<Value>> {
    let Json(req) = body?;
    let target = Target::parse(&scope, &id, human.account_id())?;
    let changed = config::revert(&app, &human, &target, req.to_version, req.base_version).await?;
    Ok(Json(json!(changed)))
}

async fn create_file(
    State(app): State<AppState>,
    principal: Principal,
    body: JsonBody<NewFile>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let Json(req) = body?;
    let url = files::create_upload(&app, &principal, &req).await?;
    Ok((StatusCode::CREATED, Json(json!(url))))
}

async fn get_file(
    State(app): State<AppState>,
    principal: Principal,
    Path(file_id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        json!({ "file": files::get_file(&app, &principal, &file_id).await? }),
    ))
}

async fn complete_file(
    State(app): State<AppState>,
    principal: Principal,
    Path(file_id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(
        json!({ "file": files::complete_upload(&app, &principal, &file_id).await? }),
    ))
}

async fn download_file(
    State(app): State<AppState>,
    principal: Principal,
    Path(file_id): Path<String>,
) -> ApiResult<Json<Value>> {
    Ok(Json(json!(
        files::download_url(&app, &principal, &file_id).await?
    )))
}

#[derive(Deserialize)]
struct ActivityQuery {
    #[serde(default)]
    limit: Option<i64>,
}

async fn list_activity(
    State(app): State<AppState>,
    principal: Principal,
    Query(q): Query<ActivityQuery>,
) -> ApiResult<Json<Value>> {
    need(&principal, GrantScope::View)?;
    let mut tx = app
        .db
        .tenant(principal.account_id())
        .await
        .map_err(ServiceError::from)?;
    let entries = activity::recent(&mut tx, q.limit.unwrap_or(100))
        .await
        .map_err(ServiceError::from)?;
    tx.commit().await.map_err(ServiceError::from)?;
    Ok(Json(json!({ "activity": entries })))
}

fn not_built_yet(what: &str) -> ApiError {
    ApiError::new(
        StatusCode::NOT_IMPLEMENTED,
        "not_implemented",
        format!("{what} is not available yet (work package M1-10)"),
    )
}

async fn job_approve(_human: HumanUser, Path(_job): Path<String>) -> ApiError {
    not_built_yet("approving a job")
}

async fn job_deny(_human: HumanUser, Path(_job): Path<String>) -> ApiError {
    not_built_yet("denying a job")
}

async fn job_bed_clear(_human: HumanUser, Path(_job): Path<String>) -> ApiError {
    not_built_yet("confirming the bed is clear")
}

async fn job_cancel(_human: HumanUser, Path(_job): Path<String>) -> ApiError {
    not_built_yet("cancelling a job")
}

async fn kill_switch(_human: HumanUser) -> ApiError {
    not_built_yet("the kill switch")
}

#[derive(Deserialize)]
struct LocalQuery {
    exp: i64,
    sig: String,
}

fn local_forbidden() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "invalid_signature",
        "the URL is invalid or has expired",
    )
}

/// A presigned PUT for the local object store (local server mode, development).
async fn local_put(
    State(app): State<AppState>,
    Path(key): Path<String>,
    Query(q): Query<LocalQuery>,
    body: Bytes,
) -> ApiResult<StatusCode> {
    if !files::valid_key(&key)
        || !app
            .files
            .verify_local("PUT", &key, q.exp, &q.sig, app.clock.now())
    {
        return Err(local_forbidden());
    }
    app.files.put(&key, body).await?;
    Ok(StatusCode::OK)
}

/// A presigned GET for the local object store (local server mode, development).
async fn local_get(
    State(app): State<AppState>,
    Path(key): Path<String>,
    Query(q): Query<LocalQuery>,
) -> ApiResult<Response> {
    if !files::valid_key(&key)
        || !app
            .files
            .verify_local("GET", &key, q.exp, &q.sig, app.clock.now())
    {
        return Err(local_forbidden());
    }
    let bytes = app.files.get(&key).await?;
    Ok((StatusCode::OK, Body::from(bytes)).into_response())
}
