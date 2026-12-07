//! The HTTP API: the app's and the tray's front door (architecture
//! "Components", ADR-0021, ADR-0028). Handlers parse, authenticate and call
//! one application service; they hold no business rule.
//!
//! Every route needs a credential (a person or an agent); without one the
//! answer is `401`. The phone's pairing request (`crate::pairing::http`) is
//! the only exception. Creating, editing and revoking agent grants and their
//! tokens (`crate::auth::tokens`) and pairing or removing phones are tray
//! only.
//! The bridge's file downloads carry a signed URL instead and are served only
//! over loopback, and so do an agent's one-time upload URLs (`upload_file`):
//! the token in the path is the credential.
//!
//! Human-only endpoints take a [`Person`]: approve, deny, bed-clear, cancel,
//! Stop Printer, the kill switch, settings changes, grants, adding a printer
//! (its access code) and secrets. An agent credential gets `403 human_only`.
//! So do the app socket and the Assistant's routes (`crate::assistant::http`).

pub mod designs;
pub mod error;
pub mod extract;
pub mod logbook;
pub mod projects;

use std::time::Instant;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, MatchedPath, Path, Query, Request, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use bytes::Bytes;
use refab_config::GrantScope;
use refab_protocol::{JobId, PrinterId, Secret};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::approvals;
use crate::config::{self, ChangeRequest, Target};
use crate::error::ServiceError;
use crate::files::{self, FileKind, FileRecord, MAX_BYTES, NewFile};
use crate::fleet::{self, AddPrinter};
use crate::grants;
use crate::jobs;
use crate::kill_switch;
use crate::notifications;
use crate::principal::{Person, PersonVia, Principal};
use crate::secrets::SecretName;
use crate::state::AppState;
use error::ApiError;

type ApiResult<T> = Result<T, ApiError>;
type JsonBody<T> = Result<Json<T>, axum::extract::rejection::JsonRejection>;

/// The router with every route.
pub fn router(state: AppState) -> Router {
    let uploads = Router::new()
        .route("/v1/files", post(store_file))
        .route("/v1/uploads/{token}", put(receive_upload))
        .layer(DefaultBodyLimit::max(MAX_BYTES));
    Router::new()
        .route("/healthz", get(health))
        .route("/v1/me", get(me))
        .route(
            "/v1/grants",
            get(list_grants).post(crate::auth::tokens::create_grant),
        )
        .route(
            "/v1/grants/{agent_id}",
            axum::routing::patch(crate::auth::tokens::change_grant),
        )
        .route("/v1/devices", get(list_devices))
        .route("/v1/printers", get(list_printers).post(add_printer))
        // Finding printers (M1-19, printers-api spec): a person only.
        .route("/v1/printers/scan", post(scan_printers))
        .route(
            "/v1/printers/{printer_id}",
            get(get_printer)
                .patch(rename_printer)
                .delete(remove_printer),
        )
        .route("/v1/printers/{printer_id}/stop", post(stop_printer))
        // The printer profile (ADR-0033, printers-api spec): read-only.
        .route("/v1/printers/{printer_id}/profile", get(printer_profile))
        .route(
            "/v1/settings/install",
            get(get_install_settings).patch(patch_install_settings),
        )
        .route(
            "/v1/settings/install/versions",
            get(install_settings_versions),
        )
        .route("/v1/settings/install/revert", post(revert_install_settings))
        .route(
            "/v1/settings/{scope}/{id}",
            get(get_settings).patch(patch_settings),
        )
        .route("/v1/settings/{scope}/{id}/versions", get(settings_versions))
        .route("/v1/settings/{scope}/{id}/revert", post(revert_settings))
        .route("/v1/secrets", get(list_secrets))
        .route("/v1/secrets/{name}", put(put_secret).delete(delete_secret))
        .route("/v1/files/{file_id}", get(get_file))
        .route("/v1/files/{file_id}/content", get(file_content))
        .route("/v1/bridge-files/{file_id}", get(bridge_file))
        .route("/v1/activity", get(list_activity))
        // Jobs, approvals, the kill switch and notifications (M1-10,
        // jobs-api spec). Approve, deny, bed-clear, cancel, resume and the
        // kill switch take a [`Person`]: no agent credential reaches them.
        .route("/v1/jobs", get(list_jobs).post(queue_job))
        .route("/v1/jobs/{job_id}", get(get_job))
        .route("/v1/jobs/{job_id}/request-print", post(job_request_print))
        .route("/v1/jobs/{job_id}/route", get(job_route))
        .route("/v1/jobs/{job_id}/approve", post(job_approve))
        .route("/v1/jobs/{job_id}/deny", post(job_deny))
        .route("/v1/jobs/{job_id}/bed-clear", post(job_bed_clear))
        .route("/v1/jobs/{job_id}/cancel", post(job_cancel))
        .route("/v1/jobs/{job_id}/resume", post(job_resume))
        .route("/v1/approvals/{approval_request_id}", get(get_approval))
        .route("/v1/kill-switch", get(kill_switch_status).post(kill_switch))
        .route("/v1/kill-switch/release", post(kill_switch_release))
        .route("/v1/notifications", get(list_notifications))
        // Manual controls (M1-18, jobs-api spec "Pause" and "Printer
        // controls"): the person's own buttons. Not human-only actions,
        // but the routes take a [`Person`]; agents use the tools.
        .route("/v1/jobs/{job_id}/pause", post(job_pause))
        .route(
            "/v1/printers/{printer_id}/temperature",
            post(printer_temperature),
        )
        .route("/v1/printers/{printer_id}/home", post(printer_home))
        .route("/v1/printers/{printer_id}/move", post(printer_move))
        .route("/v1/printers/{printer_id}/query", post(printer_query))
        .merge(uploads)
        // Phone pairing and agent grant tokens (M1-16).
        .merge(crate::pairing::http::routes())
        // The remote link's switch (R-01), tray only.
        .merge(crate::remote::http::routes())
        .merge(crate::auth::tokens::routes())
        .merge(crate::auth::local::routes())
        // The one agent-access switch (W-10, ADR-0059): a person only.
        .merge(crate::auth::access::routes())
        // The Refab Assistant and the app socket (M1-14), for a person only.
        .merge(crate::assistant::http::routes())
        // Saved projects (P1-13, projects spec): reading with `view`; every
        // change is a person's (agents create and add notes through tools).
        .merge(projects::routes())
        // Network printers (M2-04, printers-api spec): a person only.
        .merge(fleet::network::routes())
        .merge(fleet::auto_add::routes())
        // The printer logbook, Undo, confirming and proposals (M1-26,
        // printers-api spec): reading with `view`, writing a person's.
        .merge(logbook::routes())
        // The compute routes (P1-04): the tier, the pin, detection.
        .merge(crate::workers::http::routes())
        // Designs (P1-09, jobs-api spec "Designs"): reading with `view`;
        // photos, capture, abandon and approval are a person's own.
        .merge(designs::routes())
        // Back-up and restore (W-04, jobs-api spec "Back-up and restore"):
        // tray only; the restore is staged, and the tray applies it.
        .merge(crate::backup::http::routes())
        // The slicer (G-01, jobs-api spec "Slicer"): a person reads it;
        // searching and choosing are tray only.
        .merge(crate::slicing::http::routes())
        // Support diagnostics (M4-01, desktop-app spec "Save diagnostics"):
        // tray only; the document is redacted, nothing is stored or sent.
        .merge(crate::diagnostics::routes())
        // Automatic upkeep (W-11, desktop-app spec "Automatic upkeep"):
        // tray only.
        .merge(crate::upkeep::routes())
        .layer(middleware::from_fn(log_requests))
        .with_state(state)
}

/// The MCP route block (M3-01; mcp-tools spec, "Transports"): Streamable
/// HTTP at `/v1/mcp` for agents on the PC, behind [`crate::mcp::guard`]
/// (loopback listener, `Host`, `Origin`, grant token). Served with the hub
/// on the loopback listener only (`crate::router_with_hub`); the
/// local-network listener never serves it (`listen::served_on_lan`).
pub fn mcp_routes(state: AppState) -> Router {
    Router::new()
        .route_service(crate::mcp::PATH, crate::mcp::service(state.clone()))
        .layer(middleware::from_fn_with_state(state, crate::mcp::guard))
        .layer(middleware::from_fn(log_requests))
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

async fn health(_principal: Principal) -> &'static str {
    "ok"
}

async fn me(State(app): State<AppState>, principal: Principal) -> Json<Value> {
    Json(match &principal {
        Principal::Person(p) => match p.via() {
            PersonVia::Tray => {
                json!({"kind": "person", "via": "tray", "install_id": app.install.install_id})
            }
            PersonVia::Phone(id) => {
                json!({"kind": "person", "via": "phone", "phone_id": id, "install_id": app.install.install_id})
            }
        },
        Principal::Agent(a) => json!({
            "kind": "agent",
            "agent_id": a.agent_id(),
            "install_id": app.install.install_id,
        }),
    })
}

async fn list_grants(State(app): State<AppState>, principal: Principal) -> ApiResult<Json<Value>> {
    need(&principal, GrantScope::View)?;
    let mut tx = app.db.read().await.map_err(ServiceError::from)?;
    let grants = grants::list(&mut tx).await?;
    let local = grants::local_id(&mut tx).await?;
    tx.rollback().await.map_err(ServiceError::from)?;
    Ok(Json(json!({ "grants": grants, "local_agent_id": local })))
}

async fn list_devices(State(app): State<AppState>, principal: Principal) -> ApiResult<Json<Value>> {
    need(&principal, GrantScope::View)?;
    let mut tx = app.db.read().await.map_err(ServiceError::from)?;
    let devices = fleet::list_devices(&mut tx).await?;
    tx.rollback().await.map_err(ServiceError::from)?;
    Ok(Json(json!({ "devices": devices })))
}

async fn list_printers(
    State(app): State<AppState>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    need(&principal, GrantScope::View)?;
    let printers = fleet::list_printers_for(&app, &principal).await?;
    Ok(Json(json!({ "printers": printers })))
}

async fn get_printer(
    State(app): State<AppState>,
    principal: Principal,
    Path(printer_id): Path<String>,
) -> ApiResult<Json<Value>> {
    need(&principal, GrantScope::View)?;
    let printer = parse_printer(&printer_id)?;
    let record = fleet::get_printer_for(&app, &principal, &printer).await?;
    Ok(Json(json!({ "printer": record })))
}

/// `GET /v1/printers/{printer_id}/profile`: the printer's effective profile,
/// each value with its source (printers-api spec, "Printer profile").
async fn printer_profile(
    State(app): State<AppState>,
    principal: Principal,
    Path(printer_id): Path<String>,
) -> ApiResult<Json<Value>> {
    need(&principal, GrantScope::View)?;
    let printer = parse_printer(&printer_id)?;
    let profile = fleet::profile::versioned_printer_profile(&app, &principal, &printer).await?;
    Ok(Json(json!({ "profile": profile })))
}

/// `POST /v1/printers/scan`: ask every connected bridge for the printers it
/// sees (printers-api spec, "Finding printers"). The route is a person's:
/// agents get `403 human_only` and scan with the `scan_for_printers` tool.
async fn scan_printers(State(app): State<AppState>, person: Person) -> ApiResult<Json<Value>> {
    let found = fleet::discovery::scan(&app, &Principal::Person(person)).await?;
    Ok(Json(json!(found)))
}

async fn add_printer(
    State(app): State<AppState>,
    person: Person,
    body: JsonBody<AddPrinter>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let Json(req) = body?;
    let added = fleet::add_printer(&app, &person, req).await?;
    Ok((StatusCode::CREATED, Json(json!(added))))
}

/// `PATCH /v1/printers/{printer_id}` `{name}`: the person's Rename
/// (printers-api spec, "Renaming a printer"). Agents get `403 human_only`
/// and rename with `update_printer_setup`.
async fn rename_printer(
    State(app): State<AppState>,
    person: Person,
    Path(printer_id): Path<String>,
    body: JsonBody<fleet::Rename>,
) -> ApiResult<Json<Value>> {
    let printer = parse_printer(&printer_id)?;
    let Json(req) = body?;
    let record = fleet::rename_printer(&app, &person, &printer, req).await?;
    Ok(Json(json!({ "printer": record })))
}

async fn remove_printer(
    State(app): State<AppState>,
    person: Person,
    Path(printer_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let printer = parse_printer(&printer_id)?;
    let relayed = fleet::remove_printer(&app, &person, &printer).await?;
    Ok(Json(json!({ "removed": true, "relayed": relayed })))
}

async fn stop_printer(
    State(app): State<AppState>,
    person: Person,
    Path(printer_id): Path<String>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let printer = parse_printer(&printer_id)?;
    fleet::stop_printer(&app, &person, &printer).await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({ "sent": "printer.emergency_stop" })),
    ))
}

// --- Settings ----------------------------------------------------------------

async fn read_settings(
    app: &AppState,
    principal: &Principal,
    target: Target,
) -> ApiResult<Json<Value>> {
    need(principal, GrantScope::View)?;
    if let Target::Printer(p) = &target
        && !principal.reaches(p)
    {
        return Err(ServiceError::NotFound("printer").into());
    }
    let mut tx = app.db.read().await.map_err(ServiceError::from)?;
    let doc = config::get(&mut tx, &target).await?;
    // A printer's document also carries who set each key (ADR-0037).
    let marks = match &target {
        Target::Printer(p) => Some(fleet::setup::marks(&mut tx, p).await?),
        _ => None,
    };
    tx.rollback().await.map_err(ServiceError::from)?;
    let mut doc = json!(doc);
    if let Some(marks) = marks {
        doc["marks"] = Value::Object(marks);
    }
    Ok(Json(doc))
}

async fn read_versions(
    app: &AppState,
    principal: &Principal,
    target: Target,
) -> ApiResult<Json<Value>> {
    need(principal, GrantScope::View)?;
    if let Target::Printer(p) = &target
        && !principal.reaches(p)
    {
        return Err(ServiceError::NotFound("printer").into());
    }
    let mut tx = app.db.read().await.map_err(ServiceError::from)?;
    let versions = config::versions(&mut tx, &target).await?;
    // Each version also carries its reason, logbook entry, the proposal
    // saved with it and the version that undid it (ADR-0037).
    let mut out = Vec::with_capacity(versions.len());
    for v in versions {
        let notes = fleet::setup::version_notes(&mut tx, &target, v.version).await?;
        let mut v = json!(v);
        for (k, n) in json!(notes).as_object().into_iter().flatten() {
            v[k] = n.clone();
        }
        out.push(v);
    }
    tx.rollback().await.map_err(ServiceError::from)?;
    Ok(Json(json!({ "versions": out })))
}

/// A change body, with an optional `proposal_id`: the person saving an
/// agent's proposal (ADR-0037).
async fn write_settings(
    app: &AppState,
    person: &Person,
    target: Target,
    body: JsonBody<Map<String, Value>>,
) -> ApiResult<Json<Value>> {
    let Json(mut body) = body?;
    let proposal = match body.remove("proposal_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => Some(id),
        Some(_) => {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "proposal_id is a string",
            ));
        }
    };
    let req: ChangeRequest = serde_json::from_value(Value::Object(body))
        .map_err(|e| ApiError::new(StatusCode::BAD_REQUEST, "bad_request", e.to_string()))?;
    let changed = match proposal {
        Some(id) => fleet::setup::save_proposal(app, person, &target, &id, &req).await?,
        None => config::change_as_person(app, person, &target, &req).await?,
    };
    // A person's own set-up change shows in the printer's logbook.
    if let Target::Printer(printer) = &target {
        fleet::setup::log_person_change(app, person, printer, &changed).await?;
    }
    Ok(Json(json!(changed)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevertRequest {
    to_version: i64,
    #[serde(default)]
    base_version: Option<i64>,
}

async fn do_revert(
    app: &AppState,
    person: &Person,
    target: Target,
    body: JsonBody<RevertRequest>,
) -> ApiResult<Json<Value>> {
    let Json(req) = body?;
    let changed = config::revert(app, person, &target, req.to_version, req.base_version).await?;
    Ok(Json(json!(changed)))
}

async fn get_install_settings(
    State(app): State<AppState>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    read_settings(&app, &principal, Target::Install).await
}

async fn patch_install_settings(
    State(app): State<AppState>,
    person: Person,
    body: JsonBody<Map<String, Value>>,
) -> ApiResult<Json<Value>> {
    write_settings(&app, &person, Target::Install, body).await
}

async fn install_settings_versions(
    State(app): State<AppState>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    read_versions(&app, &principal, Target::Install).await
}

async fn revert_install_settings(
    State(app): State<AppState>,
    person: Person,
    body: JsonBody<RevertRequest>,
) -> ApiResult<Json<Value>> {
    do_revert(&app, &person, Target::Install, body).await
}

async fn get_settings(
    State(app): State<AppState>,
    principal: Principal,
    Path((scope, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let target = Target::parse(&scope, Some(&id))?;
    read_settings(&app, &principal, target).await
}

async fn patch_settings(
    State(app): State<AppState>,
    person: Person,
    Path((scope, id)): Path<(String, String)>,
    body: JsonBody<Map<String, Value>>,
) -> ApiResult<Json<Value>> {
    let target = Target::parse(&scope, Some(&id))?;
    write_settings(&app, &person, target, body).await
}

async fn settings_versions(
    State(app): State<AppState>,
    principal: Principal,
    Path((scope, id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let target = Target::parse(&scope, Some(&id))?;
    read_versions(&app, &principal, target).await
}

async fn revert_settings(
    State(app): State<AppState>,
    person: Person,
    Path((scope, id)): Path<(String, String)>,
    body: JsonBody<RevertRequest>,
) -> ApiResult<Json<Value>> {
    let target = Target::parse(&scope, Some(&id))?;
    do_revert(&app, &person, target, body).await
}

// --- Secrets (human-only; values are written, never read back) --------------

fn settable_secret(name: &str) -> ApiResult<SecretName> {
    if !SecretName::PERSON_SETTABLE.contains(&name) {
        return Err(ServiceError::NotFound("secret").into());
    }
    SecretName::new(name).map_err(|_| ServiceError::NotFound("secret").into())
}

fn secret_unavailable(e: crate::secrets::SecretError) -> ApiError {
    ServiceError::Unavailable(e.to_string()).into()
}

async fn list_secrets(State(app): State<AppState>, _person: Person) -> ApiResult<Json<Value>> {
    let mut out = Map::new();
    for name in SecretName::PERSON_SETTABLE {
        let set = app
            .secrets
            .get(&SecretName::new(name).map_err(secret_unavailable)?)
            .await
            .map_err(secret_unavailable)?
            .is_some();
        out.insert((*name).to_owned(), json!({ "set": set }));
    }
    Ok(Json(json!({ "secrets": out })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretBody {
    value: Secret,
    /// `openai-compatible-api-key` only: the origin of the address on the
    /// person's screen (ADR-0038).
    #[serde(default)]
    origin: Option<String>,
}

/// The origin an `openai-compatible-api-key` is stored for: the saved
/// address's, and it must be the one the person entered it for (`409
/// origin_changed`; `409 no_base_url` with no address).
async fn key_origin(app: &AppState, origin: Option<&str>) -> ApiResult<String> {
    let Some(origin) = origin else {
        return Err(ServiceError::BadRequest(
            "'origin' is required: the origin of the address the key is for".into(),
        )
        .into());
    };
    let settings = crate::assistant::store::settings(&app.db).await?;
    let Some(saved) = settings.origin() else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "no_base_url",
            "there is no saved address to enter a key for",
        ));
    };
    if crate::assistant::address::origin(origin).as_deref() != Some(saved.as_str()) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "origin_changed",
            "the saved address is not the one the key was entered for; nothing was stored",
        )
        .with("origin", saved));
    }
    Ok(saved)
}

async fn put_secret(
    State(app): State<AppState>,
    person: Person,
    Path(name): Path<String>,
    body: JsonBody<SecretBody>,
) -> ApiResult<StatusCode> {
    let name = settable_secret(&name)?;
    let Json(SecretBody { value, origin }) = body?;
    if value.expose().trim().is_empty() || value.expose().len() > 4096 {
        return Err(
            ServiceError::BadRequest("the value must be 1 to 4096 characters".into()).into(),
        );
    }
    let mut entry =
        Entry::new(ActorRef::from(&person), "secret.set", Outcome::Ok).subject(name.as_str());
    if name.as_str() == SecretName::OPENAI_COMPATIBLE_API_KEY {
        // It goes in an HTTP header: printable ASCII only.
        if !value.expose().bytes().all(|c| c.is_ascii_graphic()) {
            return Err(ServiceError::BadRequest(
                "the key must be printable characters without spaces".into(),
            )
            .into());
        }
        let origin = key_origin(&app, origin.as_deref()).await?;
        crate::secrets::bound::put(&*app.secrets, &origin, &value)
            .await
            .map_err(secret_unavailable)?;
        entry = entry.detail(json!({"origin": origin}));
    } else {
        if origin.is_some() {
            return Err(ServiceError::BadRequest("this key takes no 'origin'".into()).into());
        }
        app.secrets
            .put(&name, &value)
            .await
            .map_err(secret_unavailable)?;
    }
    activity::record_alone(&app.db, entry)
        .await
        .map_err(ServiceError::from)?;
    crate::assistant::for_app(&app).settings_changed().await;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_secret(
    State(app): State<AppState>,
    person: Person,
    Path(name): Path<String>,
) -> ApiResult<StatusCode> {
    let name = settable_secret(&name)?;
    let existed = app
        .secrets
        .delete(&name)
        .await
        .map_err(secret_unavailable)?;
    activity::record_alone(
        &app.db,
        Entry::new(ActorRef::from(&person), "secret.removed", Outcome::Ok)
            .subject(name.as_str())
            .detail(json!({"existed": existed})),
    )
    .await
    .map_err(ServiceError::from)?;
    crate::assistant::for_app(&app).settings_changed().await;
    Ok(StatusCode::NO_CONTENT)
}

// --- Files -------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileQuery {
    kind: FileKind,
    name: String,
}

async fn store_file(
    State(app): State<AppState>,
    principal: Principal,
    Query(q): Query<FileQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let req = NewFile {
        kind: q.kind,
        name: q.name,
        content_type: headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned),
    };
    let record = files::store(&app, &principal, &req, body).await?;
    Ok((StatusCode::CREATED, Json(json!({ "file": record }))))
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

fn bytes_response(record: &FileRecord, bytes: Bytes) -> Response {
    let mut res = (StatusCode::OK, Body::from(bytes)).into_response();
    let headers = res.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&record.sha256) {
        headers.insert("x-content-sha256", v);
    }
    let content_type = record
        .content_type
        .as_deref()
        .and_then(|c| HeaderValue::from_str(c).ok())
        .unwrap_or(HeaderValue::from_static("application/octet-stream"));
    headers.insert(header::CONTENT_TYPE, content_type);
    res
}

async fn file_content(
    State(app): State<AppState>,
    principal: Principal,
    Path(file_id): Path<String>,
) -> ApiResult<Response> {
    let (record, bytes) = files::content(&app, &principal, &file_id).await?;
    Ok(bytes_response(&record, bytes))
}

/// The `PUT` to a one-time upload URL (`upload_file`): loopback only,
/// once, before it expires; the token in the path is the credential. The
/// request log line names the route template only, never the token.
async fn receive_upload(
    State(app): State<AppState>,
    extensions: Extensions,
    Path(token): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let record =
        files::receive_upload(&app, extract::peer(&extensions), &token, content_type, body).await?;
    Ok((StatusCode::CREATED, Json(json!({ "file": record }))))
}

#[derive(Deserialize)]
struct BridgeFileQuery {
    exp: i64,
    sig: String,
}

/// The bridge's download of a signed URL: loopback only.
async fn bridge_file(
    State(app): State<AppState>,
    extensions: Extensions,
    Path(file_id): Path<String>,
    query: Result<Query<BridgeFileQuery>, axum::extract::rejection::QueryRejection>,
) -> ApiResult<Response> {
    let Ok(Query(q)) = query else {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "invalid_signature",
            "the URL is invalid, has expired, or was not used over loopback",
        ));
    };
    let (record, bytes) =
        files::serve_bridge(&app, extract::peer(&extensions), &file_id, q.exp, &q.sig).await?;
    Ok(bytes_response(&record, bytes))
}

// --- Activity ----------------------------------------------------------------

/// `GET /v1/activity` (jobs-api spec, "Activity"): a person only (the
/// [`Person`] extractor answers an agent `403 human_only` and logs it before
/// the query is read); agents read the log with `get_activity_log`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActivityQuery {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    before: Option<String>,
    #[serde(default)]
    actor: Option<String>,
    #[serde(default)]
    printer_id: Option<String>,
    #[serde(default)]
    since: Option<i64>,
    #[serde(default)]
    until: Option<i64>,
}

fn activity_filter(q: ActivityQuery) -> Result<activity::Filter, ServiceError> {
    let bad = |what: &str| ServiceError::BadRequest(format!("{what} is not valid"));
    let plain_id = |s: &str| {
        (1..=80).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    };
    if let Some(l) = q.limit
        && !(1..=activity::MAX_PAGE).contains(&l)
    {
        return Err(bad("limit (1 to 500)"));
    }
    if q.before.as_deref().is_some_and(|b| !plain_id(b)) {
        return Err(bad("before"));
    }
    if q.printer_id.as_deref().is_some_and(|p| !plain_id(p)) {
        return Err(bad("printer_id"));
    }
    if q.since.is_some_and(|s| s < 0) || q.until.is_some_and(|u| u < 0) {
        return Err(bad("since or until"));
    }
    let actor = match q.actor.as_deref() {
        None => None,
        Some(a) => Some(activity::ActorFilter::parse(a).ok_or_else(|| bad("actor"))?),
    };
    Ok(activity::Filter {
        limit: q.limit,
        before: q.before,
        actor,
        printer_id: q.printer_id,
        since: q.since,
        until: q.until,
    })
}

async fn list_activity(
    State(app): State<AppState>,
    _person: Person,
    query: Result<Query<ActivityQuery>, axum::extract::rejection::QueryRejection>,
) -> ApiResult<Json<Value>> {
    let Ok(Query(q)) = query else {
        return Err(ServiceError::BadRequest("the query is not valid".into()).into());
    };
    let filter = activity_filter(q)?;
    let mut tx = app.db.read().await.map_err(ServiceError::from)?;
    let (entries, next) = activity::page(&mut tx, &filter)
        .await
        .map_err(ServiceError::from)?;
    tx.rollback().await.map_err(ServiceError::from)?;
    Ok(Json(json!({ "activity": entries, "next_before": next })))
}

// --- Jobs, approvals, kill switch, notifications (M1-10) ---------------------

fn parse_job(id: &str) -> ApiResult<JobId> {
    JobId::parse(id).map_err(|_| ServiceError::NotFound("job").into())
}

async fn job_json(app: &AppState, view: jobs::JobView) -> ApiResult<Json<Value>> {
    let record = jobs::record(app, view).await?;
    Ok(Json(json!({ "job": record })))
}

async fn list_jobs(
    State(app): State<AppState>,
    principal: Principal,
    Query(filter): Query<jobs::ListJobs>,
) -> ApiResult<Json<Value>> {
    let views = jobs::list(&app, &principal, filter).await?;
    let mut out = Vec::with_capacity(views.len());
    for v in views {
        out.push(jobs::record(&app, v).await?);
    }
    Ok(Json(json!({ "jobs": out })))
}

async fn queue_job(
    State(app): State<AppState>,
    principal: Principal,
    body: JsonBody<jobs::QueueRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let Json(req) = body?;
    let view = jobs::queue_request(&app, &principal, req).await?;
    Ok((StatusCode::CREATED, job_json(&app, view).await?))
}

async fn get_job(
    State(app): State<AppState>,
    principal: Principal,
    Path(job): Path<String>,
) -> ApiResult<Json<Value>> {
    let view = jobs::get(&app, &principal, &parse_job(&job)?).await?;
    job_json(&app, view).await
}

/// `request-print`'s body: `{}`, none, or `{printer: "best"}` (M2).
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RequestPrintBody {
    #[serde(default)]
    printer: Option<jobs::Best>,
}

async fn job_request_print(
    State(app): State<AppState>,
    principal: Principal,
    Path(job): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult<Json<Value>> {
    let req: RequestPrintBody = if body.iter().all(u8::is_ascii_whitespace) {
        RequestPrintBody::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|e| ServiceError::BadRequest(format!("invalid body: {e}")))?
    };
    let view = jobs::request_print_with(&app, &principal, &parse_job(&job)?, req.printer).await?;
    job_json(&app, view).await
}

/// `GET /v1/jobs/{job_id}/route` (M2): what the router would choose now.
async fn job_route(
    State(app): State<AppState>,
    principal: Principal,
    Path(job): Path<String>,
) -> ApiResult<Json<Value>> {
    let route = jobs::route::for_job(&app, &principal, &parse_job(&job)?).await?;
    Ok(Json(json!({ "route": route })))
}

async fn job_approve(
    State(app): State<AppState>,
    person: Person,
    Path(job): Path<String>,
    body: JsonBody<approvals::Approve>,
) -> ApiResult<Json<Value>> {
    let Json(req) = body?;
    let who = Principal::Person(person);
    let view = approvals::approve(&app, &who, &parse_job(&job)?, req).await?;
    job_json(&app, view).await
}

async fn job_deny(
    State(app): State<AppState>,
    person: Person,
    Path(job): Path<String>,
    body: JsonBody<approvals::Deny>,
) -> ApiResult<Json<Value>> {
    let Json(req) = body?;
    let who = Principal::Person(person);
    let view = approvals::deny(&app, &who, &parse_job(&job)?, req).await?;
    job_json(&app, view).await
}

/// `{confirmed: true}`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BedClearBody {
    confirmed: bool,
}

async fn job_bed_clear(
    State(app): State<AppState>,
    person: Person,
    Path(job): Path<String>,
    body: JsonBody<BedClearBody>,
) -> ApiResult<Json<Value>> {
    let Json(req) = body?;
    if !req.confirmed {
        return Err(ServiceError::BadRequest("confirmed must be true".into()).into());
    }
    let who = Principal::Person(person);
    let view = approvals::confirm_bed_clear(&app, &who, &parse_job(&job)?).await?;
    job_json(&app, view).await
}

async fn job_cancel(
    State(app): State<AppState>,
    person: Person,
    Path(job): Path<String>,
) -> ApiResult<Json<Value>> {
    let who = Principal::Person(person);
    let view = jobs::cancel(&app, &who, &parse_job(&job)?).await?;
    job_json(&app, view).await
}

async fn job_resume(
    State(app): State<AppState>,
    person: Person,
    Path(job): Path<String>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let who = Principal::Person(person);
    let view = jobs::resume(&app, &who, &parse_job(&job)?).await?;
    Ok((StatusCode::ACCEPTED, job_json(&app, view).await?))
}

async fn job_pause(
    State(app): State<AppState>,
    person: Person,
    Path(job): Path<String>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let who = Principal::Person(person);
    let view = jobs::pause(&app, &who, &parse_job(&job)?).await?;
    Ok((StatusCode::ACCEPTED, job_json(&app, view).await?))
}

async fn printer_temperature(
    State(app): State<AppState>,
    person: Person,
    Path(printer_id): Path<String>,
    body: JsonBody<fleet::SetTemperatureRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let printer = parse_printer(&printer_id)?;
    let Json(req) = body?;
    let sent = fleet::set_temperature(&app, &Principal::Person(person), &printer, req).await?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "sent": sent }))))
}

async fn printer_home(
    State(app): State<AppState>,
    person: Person,
    Path(printer_id): Path<String>,
    body: JsonBody<fleet::HomeRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let printer = parse_printer(&printer_id)?;
    let Json(req) = body?;
    let sent = fleet::home(&app, &Principal::Person(person), &printer, req).await?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "sent": sent }))))
}

async fn printer_move(
    State(app): State<AppState>,
    person: Person,
    Path(printer_id): Path<String>,
    body: JsonBody<fleet::MoveRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let printer = parse_printer(&printer_id)?;
    let Json(req) = body?;
    let sent = fleet::move_axes(&app, &Principal::Person(person), &printer, req).await?;
    Ok((StatusCode::ACCEPTED, Json(json!({ "sent": sent }))))
}

async fn printer_query(
    State(app): State<AppState>,
    person: Person,
    Path(printer_id): Path<String>,
    body: JsonBody<fleet::query::QueryRequest>,
) -> ApiResult<Json<fleet::query::QueryAnswerView>> {
    let printer = parse_printer(&printer_id)?;
    let Json(req) = body?;
    let answer =
        fleet::query::query_printer(&app, &Principal::Person(person), &printer, req).await?;
    Ok(Json(answer))
}

async fn get_approval(
    State(app): State<AppState>,
    principal: Principal,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let request = approvals::get(&app, &principal, &id).await?;
    Ok(Json(json!({ "approval_request": request })))
}

async fn kill_switch_status(
    State(app): State<AppState>,
    principal: Principal,
) -> ApiResult<Json<Value>> {
    let view = kill_switch::status(&app, &principal).await?;
    Ok(Json(json!({ "kill_switch": view })))
}

async fn kill_switch(
    State(app): State<AppState>,
    person: Person,
    pairing: Option<axum::Extension<std::sync::Arc<crate::pairing::Pairing>>>,
    remote: Option<axum::Extension<crate::remote::Remote>>,
) -> ApiResult<Json<Value>> {
    let engaged = kill_switch::engage(&app, &Principal::Person(person)).await?;
    // Stop everything also turns the remote link off (remote-link.md,
    // "Security requirements"), whoever engaged it; over the link itself,
    // once this answer has gone out.
    crate::remote::http::kill_switch_engaged(
        &app,
        pairing.as_ref().map(|e| &e.0),
        remote.is_some(),
    )
    .await;
    Ok(Json(json!(engaged)))
}

async fn kill_switch_release(
    State(app): State<AppState>,
    person: Person,
) -> ApiResult<Json<Value>> {
    let released = kill_switch::release(&app, &Principal::Person(person)).await?;
    Ok(Json(json!(released)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotificationsQuery {
    #[serde(default)]
    after: Option<String>,
}

async fn list_notifications(
    State(app): State<AppState>,
    principal: Principal,
    Query(q): Query<NotificationsQuery>,
) -> ApiResult<Json<Value>> {
    need(&principal, GrantScope::View)?;
    let events = notifications::recent(&app, q.after.as_deref()).await?;
    Ok(Json(json!({ "events": events })))
}
