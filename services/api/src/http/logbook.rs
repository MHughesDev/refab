//! The printer logbook and the set-up additions to settings (printers-api
//! spec, "Logbook" and "Set-up changes, Undo, confirming and proposals";
//! ADR-0037). Built by M1-26.
//!
//! Reading takes `view` (an agent outside its allow-list gets `404`);
//! every route that writes takes a [`Person`], so an agent credential gets
//! `403 human_only`. Agents write through `log_printer_event`,
//! `update_printer_setup` and `request_settings_change`, which call the same
//! services.

use axum::Json;
use axum::Router;
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use refab_config::GrantScope;
use serde::Deserialize;
use serde_json::{Value, json};

use super::error::ApiError;
use super::{ApiResult, JsonBody, need, parse_printer};
use crate::error::ServiceError;
use crate::fleet::logbook::{self, EntryEdit, Kind, LogFilter, PersonAdd, Source, YesNo};
use crate::fleet::setup::{self, ConfirmRequest};
use crate::principal::{Person, Principal};
use crate::state::AppState;

/// The routes, merged into the router.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/printers/{printer_id}/log",
            get(get_log).post(add_entry),
        )
        .route(
            "/v1/printers/{printer_id}/log/{entry_id}",
            axum::routing::patch(edit_entry).delete(delete_entry),
        )
        .route(
            "/v1/printers/{printer_id}/log/{entry_id}/answer",
            post(answer_entry),
        )
        .route(
            "/v1/settings/printer/{printer_id}/versions/{version}/undo",
            post(undo),
        )
        .route("/v1/settings/printer/{printer_id}/confirm", post(confirm))
        .route("/v1/settings/proposals", get(list_proposals))
        .route("/v1/settings/proposals/{proposal_id}", get(get_proposal))
        .route(
            "/v1/settings/proposals/{proposal_id}/dismiss",
            post(dismiss_proposal),
        )
}

/// Decode one `application/x-www-form-urlencoded` component.
fn decode(s: &str) -> Result<String, ApiError> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = s
                    .get(i + 1..i + 3)
                    .and_then(|h| u8::from_str_radix(h, 16).ok())
                    .ok_or_else(|| bad("the query is not encoded right"))?;
                out.push(hex);
                i += 2;
            }
            b => out.push(b),
        }
        i += 1;
    }
    String::from_utf8(out).map_err(|_| bad("the query is not UTF-8"))
}

fn bad(why: &str) -> ApiError {
    ApiError::new(StatusCode::BAD_REQUEST, "bad_request", why)
}

fn enum_value<T: for<'de> Deserialize<'de>>(name: &str, v: &str) -> Result<T, ApiError> {
    serde_json::from_value(Value::String(v.to_owned()))
        .map_err(|_| bad(&format!("unknown {name} {v}")))
}

/// The logbook query: `kind` and `source` may repeat.
fn log_filter(query: Option<&str>) -> Result<LogFilter, ApiError> {
    let mut f = LogFilter::default();
    for pair in query
        .unwrap_or_default()
        .split('&')
        .filter(|p| !p.is_empty())
    {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let v = decode(v)?;
        match decode(k)?.as_str() {
            "kind" => f.kinds.push(enum_value::<Kind>("kind", &v)?),
            "source" => f.sources.push(enum_value::<Source>("source", &v)?),
            "open_questions" => {
                f.open_questions = match v.as_str() {
                    "true" | "1" => true,
                    "false" | "0" => false,
                    _ => return Err(bad("open_questions is true or false")),
                }
            }
            "before" => f.before = Some(v),
            "limit" => {
                let n: u32 = v.parse().map_err(|_| bad("limit is 1 to 200"))?;
                if !(1..=200).contains(&n) {
                    return Err(bad("limit is 1 to 200"));
                }
                f.limit = Some(n);
            }
            other => return Err(bad(&format!("unknown query parameter {other}"))),
        }
    }
    Ok(f)
}

async fn get_log(
    State(app): State<AppState>,
    principal: Principal,
    Path(printer_id): Path<String>,
    RawQuery(query): RawQuery,
) -> ApiResult<Json<Value>> {
    need(&principal, GrantScope::View)?;
    let printer = parse_printer(&printer_id)?;
    let filter = log_filter(query.as_deref())?;
    let page = logbook::get_log(&app, &principal, &printer, &filter).await?;
    Ok(Json(json!(page)))
}

async fn add_entry(
    State(app): State<AppState>,
    person: Person,
    Path(printer_id): Path<String>,
    body: JsonBody<PersonAdd>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let Json(req) = body?;
    let printer = parse_printer(&printer_id)?;
    let entry = logbook::add_as_person(&app, &person, &printer, req).await?;
    Ok((StatusCode::CREATED, Json(json!({ "entry": entry }))))
}

async fn edit_entry(
    State(app): State<AppState>,
    person: Person,
    Path((printer_id, entry_id)): Path<(String, String)>,
    body: JsonBody<EntryEdit>,
) -> ApiResult<Json<Value>> {
    let Json(edit) = body?;
    let printer = parse_printer(&printer_id)?;
    let entry = logbook::edit_as_person(&app, &person, &printer, &entry_id, edit).await?;
    Ok(Json(json!({ "entry": entry })))
}

async fn delete_entry(
    State(app): State<AppState>,
    person: Person,
    Path((printer_id, entry_id)): Path<(String, String)>,
) -> ApiResult<Json<Value>> {
    let printer = parse_printer(&printer_id)?;
    logbook::delete_as_person(&app, &person, &printer, &entry_id).await?;
    Ok(Json(json!({ "deleted": true })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerBody {
    answer: YesNo,
}

async fn answer_entry(
    State(app): State<AppState>,
    person: Person,
    Path((printer_id, entry_id)): Path<(String, String)>,
    body: JsonBody<AnswerBody>,
) -> ApiResult<Json<Value>> {
    let Json(req) = body?;
    let printer = parse_printer(&printer_id)?;
    let entry = logbook::answer_as_person(&app, &person, &printer, &entry_id, req.answer).await?;
    Ok(Json(json!({ "entry": entry })))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct UndoBody {
    #[serde(default)]
    base_version: Option<i64>,
}

async fn undo(
    State(app): State<AppState>,
    person: Person,
    Path((printer_id, version)): Path<(String, i64)>,
    body: JsonBody<UndoBody>,
) -> ApiResult<Json<Value>> {
    let Json(req) = body?;
    let printer = parse_printer(&printer_id)?;
    let changed = setup::undo(&app, &person, &printer, version, req.base_version).await?;
    Ok(Json(json!(changed)))
}

async fn confirm(
    State(app): State<AppState>,
    person: Person,
    Path(printer_id): Path<String>,
    body: JsonBody<ConfirmRequest>,
) -> ApiResult<Json<Value>> {
    let Json(req) = body?;
    let printer = parse_printer(&printer_id)?;
    let marks = setup::confirm(&app, &person, &printer, &req).await?;
    Ok(Json(json!({ "marks": marks })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposalQuery {
    #[serde(default)]
    printer_id: Option<String>,
    #[serde(default)]
    state: Option<String>,
}

async fn list_proposals(
    State(app): State<AppState>,
    principal: Principal,
    query: Result<axum::extract::Query<ProposalQuery>, axum::extract::rejection::QueryRejection>,
) -> ApiResult<Json<Value>> {
    need(&principal, GrantScope::View)?;
    let axum::extract::Query(q) = query.map_err(|e| bad(&e.body_text()))?;
    let printer = q.printer_id.as_deref().map(parse_printer).transpose()?;
    if let Some(p) = &printer
        && !principal.reaches(p)
    {
        return Err(ServiceError::NotFound("printer").into());
    }
    let proposals =
        setup::list_proposals(&app, &principal, printer.as_ref(), q.state.as_deref()).await?;
    Ok(Json(json!({ "proposals": proposals })))
}

async fn get_proposal(
    State(app): State<AppState>,
    principal: Principal,
    Path(proposal_id): Path<String>,
) -> ApiResult<Json<Value>> {
    need(&principal, GrantScope::View)?;
    let proposal = setup::get_proposal(&app, &principal, &proposal_id).await?;
    Ok(Json(json!({ "proposal": proposal })))
}

async fn dismiss_proposal(
    State(app): State<AppState>,
    person: Person,
    Path(proposal_id): Path<String>,
    body: JsonBody<serde_json::Map<String, Value>>,
) -> ApiResult<Json<Value>> {
    let Json(extra) = body?;
    if !extra.is_empty() {
        return Err(bad("the body is {}"));
    }
    let proposal = setup::dismiss(&app, &person, &proposal_id).await?;
    Ok(Json(json!({ "proposal": proposal })))
}
