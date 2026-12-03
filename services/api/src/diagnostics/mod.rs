//! Support diagnostics (M4-01; `desktop-app.md`, "Save diagnostics"): the
//! one file a person saves from Settings › About to send with a bug report.
//!
//! `POST /v1/diagnostics` is the tray's alone: an agent gets `403
//! human_only` from the [`Person`] extractor and a paired phone `403
//! tray_only`, both logged, before the body is read. The tray sends what
//! only it knows (the app's and Windows' versions, the firewall, the
//! bridge, and the last lines of its log, split into the server's, the
//! bridge's and its own); this module adds what the server knows (the
//! compute tier and engine pack, each printer's driver, connection kind,
//! state and firmware, the recent activity's kinds and outcomes, and the
//! configuration), removes every value that names a person or holds a
//! secret, runs every string through [`redact::Redactor`], and answers the
//! document. The tray writes it to the file the person chose. Nothing is
//! stored here and nothing is sent anywhere else.

pub mod redact;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use axum::extract::{Extension, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::config::{self, Target};
use crate::error::ServiceError;
use crate::fleet;
use crate::http::error::ApiError;
use crate::pairing::Pairing;
use crate::principal::{Person, PersonVia};
use crate::state::AppState;
use redact::{Kind, Redactor};

type ApiResult<T> = Result<T, ApiError>;
type JsonBody<T> = Result<Json<T>, axum::extract::rejection::JsonRejection>;

/// The file's format version.
pub const FORMAT: u32 = 1;
/// The most log lines of each source kept.
pub const MAX_LOG_LINES: usize = 500;
/// The longest log line kept, in characters (the rest is cut).
pub const MAX_LINE_CHARS: usize = 2000;
/// The most activity entries listed.
pub const ACTIVITY_ENTRIES: i64 = 200;

/// The route.
pub fn routes() -> Router<AppState> {
    Router::new().route("/v1/diagnostics", post(diagnostics))
}

/// The last lines of the tray's log, split by where they came from.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Logs {
    #[serde(default)]
    pub server: Vec<String>,
    #[serde(default)]
    pub bridge: Vec<String>,
    #[serde(default)]
    pub tray: Vec<String>,
}

/// What the tray adds (`desktop-app.md`, "Save diagnostics").
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrayFacts {
    /// The app's version.
    #[serde(default)]
    pub app_version: String,
    /// Windows' name, version and build.
    #[serde(default)]
    pub windows: String,
    /// Refab's Windows Firewall rules, as the tray last read them.
    #[serde(default)]
    pub firewall: Value,
    /// The server's state, as the supervisor sees it.
    #[serde(default)]
    pub server: Value,
    /// The bridge's state.
    #[serde(default)]
    pub bridge: Value,
    /// The log lines.
    #[serde(default)]
    pub logs: Logs,
}

/// Only the person at the PC: a phone is refused and the refusal logged.
async fn tray_only(app: &AppState, person: &Person) -> ApiResult<()> {
    if *person.via() == PersonVia::Tray {
        return Ok(());
    }
    let entry = Entry::new(
        ActorRef::from(person),
        "tray_only.refused",
        Outcome::Refused,
    )
    .subject("POST /v1/diagnostics".to_owned())
    .detail(json!({"code": "tray_only"}));
    if let Err(e) = activity::record_alone(&app.db, entry).await {
        tracing::error!(error = %e, "could not log a refused tray-only request");
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        "tray_only",
        "Diagnostics are saved in Refab on the PC, in Settings › About.",
    ))
}

/// `POST /v1/diagnostics`: the document, redacted.
async fn diagnostics(
    State(app): State<AppState>,
    person: Person,
    pairing: Option<Extension<Arc<Pairing>>>,
    body: JsonBody<TrayFacts>,
) -> ApiResult<Json<Value>> {
    tray_only(&app, &person).await?;
    let Json(facts) = body?;
    let phones = match pairing {
        Some(Extension(p)) => p
            .phones()
            .list()
            .await
            .map(|list| list.into_iter().map(|p| p.name).collect())
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let document = build(&app, facts, &phones).await?;
    tracing::info!("diagnostics were made for the tray");
    Ok(Json(json!({ "diagnostics": document })))
}

/// Build the redacted document. `phones` are the paired phones' names
/// (known values to remove).
pub async fn build(
    app: &AppState,
    facts: TrayFacts,
    phones: &[String],
) -> Result<Value, ServiceError> {
    let mut redactor = Redactor::new();
    redactor.know_this_pc();
    for name in phones {
        redactor.know(name, Kind::Phone);
    }

    let mut tx = app.db.read().await?;
    let printers = fleet::list_printers(&mut tx).await?;
    for p in &printers {
        redactor.know(&p.name, Kind::Printer);
    }
    let raw_names: Vec<(String,)> = sqlx::query_as("SELECT name FROM printers")
        .fetch_all(&mut *tx)
        .await?;
    for (n,) in &raw_names {
        redactor.know(n, Kind::Printer);
    }
    let grants: Vec<(String,)> = sqlx::query_as("SELECT name FROM agent_grants")
        .fetch_all(&mut *tx)
        .await?;
    for (n,) in &grants {
        redactor.know(n, Kind::Agent);
    }
    let projects: Vec<(String,)> = sqlx::query_as("SELECT name FROM projects")
        .fetch_all(&mut *tx)
        .await?;
    for (n,) in &projects {
        redactor.know(n, Kind::Project);
    }
    let files: Vec<(String,)> =
        sqlx::query_as("SELECT name FROM files ORDER BY created_at DESC LIMIT 5000")
            .fetch_all(&mut *tx)
            .await?;
    for (n,) in &files {
        redactor.know(n, Kind::File);
    }

    // Each printer: its driver, how it is connected (USB or network, never
    // where), its state and its firmware. Named by number, not by name.
    let mut printer_rows = Vec::new();
    for (i, p) in printers.iter().enumerate() {
        let firmware: Option<(Option<String>, Option<String>)> = sqlx::query_as(
            "SELECT json_extract(settings, '$.\"capabilities.firmware\"'),
                    json_extract(settings, '$.\"capabilities.firmware_version\"')
             FROM settings_layers WHERE scope = 'printer' AND scope_id = ?",
        )
        .bind(&p.printer_id)
        .fetch_optional(&mut *tx)
        .await?;
        let (firmware, firmware_version) = firmware.unwrap_or_default();
        printer_rows.push(json!({
            "printer": format!("printer {}", i + 1),
            "driver": p.driver,
            "connection": p.connection.get("kind").cloned().unwrap_or(Value::Null),
            "state": p.state.as_ref().and_then(|s| s.get("kind")).cloned().unwrap_or(Value::Null),
            "firmware": firmware,
            "firmware_version": firmware_version,
            "pc_allows_auto_approve": p.local_settings.as_ref()
                .and_then(|l| l.get("allow_auto_approve")).cloned().unwrap_or(Value::Null),
        }));
    }

    // The activity log: when, what kind, and how it ended. No who, no
    // subject, no detail.
    let recent = activity::recent(&mut tx, ACTIVITY_ENTRIES).await?;
    let activity_rows: Vec<Value> = recent
        .iter()
        .map(|e| {
            json!({
                "at": crate::db::from_epoch(e.at).to_string(),
                "kind": e.action,
                "actor": e.actor_kind,
                "outcome": e.result,
            })
        })
        .collect();

    // The configuration: the install's settings and each printer's, with
    // every secret and every value that names a person or a place removed.
    let mut configuration = Map::new();
    let install = config::get(&mut tx, &Target::Install).await?;
    configuration.insert("install".into(), install.resolved);
    let mut per_printer = Vec::new();
    for (i, p) in printers.iter().enumerate() {
        let Ok(id) = refab_protocol::PrinterId::parse(&p.printer_id) else {
            continue;
        };
        let doc = config::get(&mut tx, &Target::Printer(id)).await?;
        per_printer.push(json!({
            "printer": format!("printer {}", i + 1),
            "settings": doc.resolved,
            "violations": doc.violations,
        }));
    }
    configuration.insert("printers".into(), Value::Array(per_printer));
    let assistant: Option<(String, i64, String, i64, i64)> = sqlx::query_as(
        "SELECT provider, base_url IS NOT NULL, model, monthly_cap_tokens, retention_days
         FROM assistant_settings WHERE singleton = 1",
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((provider, has_address, model, cap, days)) = assistant {
        configuration.insert(
            "assistant".into(),
            json!({
                "provider": provider,
                "address_set": has_address != 0,
                "model": model,
                "monthly_cap_tokens": cap,
                "retention_days": days,
            }),
        );
    }
    tx.rollback().await?;
    let mut configuration = Value::Object(configuration);
    remove_personal_fields(&mut configuration);

    let compute = match app.workers.get() {
        Some(host) => {
            let c = host.compute_status();
            json!({
                "detected_tier": c.detected_tier,
                "pinned_tier": c.pinned_tier,
                "effective_tier": c.effective_tier,
                "scan_quality": c.scan_quality,
                "gpu": c.gpu.as_ref().map(|g| json!({"vendor": g.vendor, "name": g.name, "vram_mb": g.vram_mb})),
                "engine_pack": c.engine_pack,
                "workers": c.workers,
                "detection_error": c.detection_error,
            })
        }
        None => json!({"state": "the worker host is not running"}),
    };

    // The firewall's rule names are Refab's own; the redaction pass below
    // still runs over them.
    let tray_firewall = facts.firewall;
    let mut tray_server = facts.server;
    let mut tray_bridge = facts.bridge;
    for v in [&mut tray_server, &mut tray_bridge] {
        remove_personal_fields(v);
    }

    let mut document = json!({
        "refab_diagnostics": FORMAT,
        "made_at": app.clock.now().to_string(),
        "about": "Made by Refab's Settings › About › Save diagnostics. Keys, tokens, names, file names, addresses and the PC's user name are removed.",
        "refab": {
            "app_version": facts.app_version,
            "server_version": env!("CARGO_PKG_VERSION"),
        },
        "windows": facts.windows,
        "compute": compute,
        "firewall": tray_firewall,
        "server": tray_server,
        "bridge": tray_bridge,
        "printers": printer_rows,
        "activity": activity_rows,
        "configuration": configuration,
        "logs": {
            "server": last_lines(facts.logs.server),
            "bridge": last_lines(facts.logs.bridge),
            "tray": last_lines(facts.logs.tray),
        },
    });
    redactor.value(&mut document);
    Ok(document)
}

/// The last [`MAX_LOG_LINES`], each cut to [`MAX_LINE_CHARS`].
fn last_lines(lines: Vec<String>) -> Vec<String> {
    let skip = lines.len().saturating_sub(MAX_LOG_LINES);
    lines
        .into_iter()
        .skip(skip)
        .map(|l| {
            if l.chars().count() > MAX_LINE_CHARS {
                let mut cut: String = l.chars().take(MAX_LINE_CHARS).collect();
                cut.push_str(" …");
                cut
            } else {
                l
            }
        })
        .collect()
}

/// Field names (whole, or their last part after `.` or `_`) whose values
/// name a person, a place, a file or an address, or hold a secret.
const PERSONAL_FIELDS: &[&str] = &[
    "name",
    "names",
    "display_name",
    "label",
    "title",
    "text",
    "note",
    "notes",
    "description",
    "photo",
    "tags",
    "location",
    "lessons",
    "address",
    "addresses",
    "host",
    "hostname",
    "url",
    "base_url",
    "source",
    "path",
    "file",
    "filename",
    "email",
    "phone",
    "user",
    "username",
    "by",
    "discovery_key",
    "bed_clear_ack",
];

/// Whether a field named `key` is removed.
pub fn personal_field(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    if activity::secret_name(&lower) || lower.contains("key") || lower.contains("code") {
        return true;
    }
    let last = lower.rsplit(['.', '-']).next().unwrap_or(&lower);
    PERSONAL_FIELDS.contains(&lower.as_str())
        || PERSONAL_FIELDS.contains(&last)
        || PERSONAL_FIELDS
            .iter()
            .any(|f| last.ends_with(&format!("_{f}")))
}

/// Replace, at any depth, the value of every [`personal_field`] with
/// `"<removed>"` (the field stays, so the file shows it was set).
pub fn remove_personal_fields(v: &mut Value) {
    match v {
        Value::Object(map) => {
            for (k, val) in map.iter_mut() {
                if personal_field(k) {
                    if !val.is_null() {
                        *val = Value::String("<removed>".into());
                    }
                } else {
                    remove_personal_fields(val);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(remove_personal_fields),
        _ => {}
    }
}
