//! Set-up changes by agents, Undo, confirming and proposals (ADR-0037;
//! configuration spec, "Classes: set-up and safety"; printers-api spec,
//! "Set-up changes, Undo, confirming and proposals").
//!
//! - [`update`] is `update_printer_setup`'s service: an agent writes a
//!   printer's **set-up** keys only. The class rule is the policy's
//!   ([`refab_policy::agent_class_refusal`], then
//!   [`refab_policy::decide_settings_change`]), checked here on the write
//!   path before anything is stored; one key that is not set-up refuses the
//!   whole call for every printer. Each printer gets one settings version
//!   with the agent as actor, the person's words as its reason and a
//!   logbook entry. Nothing is sent to a printer but its ordinary
//!   `config.sync`.
//! - [`undo`] is the person's Undo of one version; [`confirm`] marks agent
//!   values as checked by the person, which `auto_approve` needs for the
//!   values the policy relies on ([`unconfirmed_policy_keys`]).
//! - [`propose`] is `request_settings_change`'s service: it changes no
//!   setting. When every key is one the person may write in that layer and
//!   the values pass the person's checks, it stores a proposal the person
//!   can save. A secret is never proposed, stored, logged or echoed.

use refab_config::{
    Actor, BED_CLEAR_ACK_KEY, Class, LayerStack, Owner, Refusal, RefusalReason, Scope, Write,
};
use refab_policy::{InstallFacts, Reason, SettingsLink, SettingsRequest};
use refab_protocol::PrinterId;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::assistant::store::{self as assistant_store, SettingsChange, SettingsError};
use crate::config::{self, ChangeRequest, Changed, SettingsDoc, Target};
use crate::db::{Tx, ts};
use crate::error::ServiceError;
use crate::fleet::logbook::{self, Author, Kind, NewEntry, SetupWrite, Source};
use crate::ids;
use crate::principal::{Person, Principal};
use crate::state::AppState;

/// Most waiting proposals a layer holds.
pub const MAX_WAITING: i64 = 5;
/// A waiting proposal expires after this many seconds (7 days).
pub const PROPOSAL_TTL_S: i64 = 7 * 86_400;

/// SQL (`is_assistant!()`): is a proposal row one of the Assistant's settings? Its keys are all
/// `assistant.*` or none are, so the first key tells. The Assistant's
/// proposals are held apart from the install layer's other proposals for
/// superseding and the limit of waiting ones: they are saved through
/// another route (`PATCH /v1/assistant/settings`).
macro_rules! is_assistant {
    () => {
        "coalesce(json_extract(items, '$[0].key') LIKE 'assistant.%', 0)"
    };
}

// --- Layers and versions --------------------------------------------------------

fn parse_object(text: &str) -> Map<String, Value> {
    match serde_json::from_str(text) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

/// The layers that apply to `target`, as stored now, read through
/// `config::get`.
pub async fn stored_stack(tx: &mut Tx, target: &Target) -> Result<LayerStack, ServiceError> {
    let layer = |scope: Scope, printer: Option<PrinterId>, doc: SettingsDoc| {
        refab_config::Layer::from_map(scope, printer, doc.layer)
            .map_err(|r| ServiceError::Internal(format!("stored layer is invalid: {r}")))
    };
    let mut layers = vec![layer(
        Scope::Install,
        None,
        config::get(tx, &Target::Install).await?,
    )?];
    match target {
        Target::Install => {}
        Target::Bridge(d) => {
            layers.push(layer(
                Scope::Bridge,
                None,
                config::get(tx, &Target::Bridge(d.clone())).await?,
            )?);
        }
        Target::Printer(p) => {
            let device = config::printer_device(tx, p).await?;
            layers.push(layer(
                Scope::Bridge,
                None,
                config::get(tx, &Target::Bridge(device)).await?,
            )?);
            layers.push(layer(
                Scope::Printer,
                Some(p.clone()),
                config::get(tx, &Target::Printer(p.clone())).await?,
            )?);
        }
    }
    LayerStack::new(layers).map_err(ServiceError::internal)
}

/// The layer `scope_id` had at `version` (`{}` at 0 or before the first).
async fn layer_at(
    tx: &mut Tx,
    scope: &str,
    scope_id: &str,
    version: i64,
) -> Result<Map<String, Value>, ServiceError> {
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT settings FROM settings_versions WHERE scope = ? AND scope_id = ? AND version = ?",
    )
    .bind(scope)
    .bind(scope_id)
    .bind(version)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.map(|(s,)| parse_object(&s)).unwrap_or_default())
}

/// The keys a stored version wrote, from its `writes`.
fn written_keys(writes: &str) -> Vec<String> {
    serde_json::from_str::<Value>(writes)
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|w| w["key"].as_str().map(str::to_owned))
        .collect()
}

/// Was `version` of the layer undone (and by which version)?
async fn undone_by(
    tx: &mut Tx,
    scope: &str,
    scope_id: &str,
    version: i64,
) -> Result<Option<i64>, ServiceError> {
    let row: Option<(i64,)> = sqlx::query_as(
        "SELECT undone_by FROM settings_undos WHERE scope = ? AND scope_id = ? AND version = ?",
    )
    .bind(scope)
    .bind(scope_id)
    .bind(version)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.map(|(v,)| v))
}

/// Each key `version` wrote, with its value in the layer before and after.
async fn version_writes(
    tx: &mut Tx,
    scope: &str,
    scope_id: &str,
    version: i64,
) -> Result<Vec<SetupWrite>, ServiceError> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT settings, writes FROM settings_versions
         WHERE scope = ? AND scope_id = ? AND version = ?",
    )
    .bind(scope)
    .bind(scope_id)
    .bind(version)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((after, writes)) = row else {
        return Ok(Vec::new());
    };
    let after = parse_object(&after);
    let before = layer_at(tx, scope, scope_id, version - 1).await?;
    let undone = undone_by(tx, scope, scope_id, version).await?.is_some();
    Ok(written_keys(&writes)
        .into_iter()
        .map(|key| SetupWrite {
            version,
            before: before.get(&key).cloned().unwrap_or(Value::Null),
            after: after.get(&key).cloned().unwrap_or(Value::Null),
            key,
            undone,
        })
        .collect())
}

/// The set-up changes a logbook entry caused, oldest first.
pub async fn entry_changes(
    tx: &mut Tx,
    printer_id: &str,
    entry_id: &str,
) -> Result<Vec<SetupWrite>, ServiceError> {
    let versions: Vec<(i64,)> = sqlx::query_as(
        "SELECT version FROM settings_version_notes
         WHERE scope = 'printer' AND scope_id = ? AND entry_id = ? ORDER BY version",
    )
    .bind(printer_id)
    .bind(entry_id)
    .fetch_all(&mut **tx)
    .await?;
    let mut out = Vec::new();
    for (v,) in versions {
        out.extend(version_writes(tx, "printer", printer_id, v).await?);
    }
    Ok(out)
}

/// What a version adds (printers-api spec): the agent's reason, its
/// logbook entry, the proposal saved with it and the version that undid it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct VersionNotes {
    /// The person's words, for an agent's change.
    pub reason: Option<String>,
    /// Its logbook entry.
    pub entry_id: Option<String>,
    /// The proposal a person saved with it.
    pub proposal_id: Option<String>,
    /// The version that undid it.
    pub undone_by: Option<i64>,
}

/// The notes of a version.
pub async fn version_notes(
    tx: &mut Tx,
    target: &Target,
    version: i64,
) -> Result<VersionNotes, ServiceError> {
    let (scope, scope_id) = (target.scope_name(), target.scope_id());
    let row: Option<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT reason, entry_id, proposal_id FROM settings_version_notes
         WHERE scope = ? AND scope_id = ? AND version = ?",
    )
    .bind(scope)
    .bind(&scope_id)
    .bind(version)
    .fetch_optional(&mut **tx)
    .await?;
    let (reason, entry_id, proposal_id) = row.unwrap_or_default();
    Ok(VersionNotes {
        reason,
        entry_id,
        proposal_id,
        undone_by: undone_by(tx, scope, &scope_id, version).await?,
    })
}

async fn write_notes(
    tx: &mut Tx,
    target: &Target,
    version: i64,
    notes: &VersionNotes,
    actor_name: Option<&str>,
) -> Result<(), ServiceError> {
    sqlx::query(
        "INSERT INTO settings_version_notes (scope, scope_id, version, reason, entry_id,
                                             proposal_id, actor_name)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (scope, scope_id, version) DO UPDATE SET
             reason = coalesce(excluded.reason, reason),
             entry_id = coalesce(excluded.entry_id, entry_id),
             proposal_id = coalesce(excluded.proposal_id, proposal_id),
             actor_name = coalesce(excluded.actor_name, actor_name)",
    )
    .bind(target.scope_name())
    .bind(target.scope_id())
    .bind(version)
    .bind(notes.reason.as_deref())
    .bind(notes.entry_id.as_deref())
    .bind(notes.proposal_id.as_deref())
    .bind(actor_name)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// --- update_printer_setup --------------------------------------------------------

/// `update_printer_setup`'s request.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupChange {
    /// The printers, each once.
    pub printer_ids: Vec<PrinterId>,
    /// Set-up keys and values; `null` unsets.
    pub changes: Map<String, Value>,
    /// The person's words.
    pub reason: String,
    /// The logbook entry to attach the change to (one printer only).
    #[serde(default)]
    pub entry_id: Option<String>,
}

/// One printer's result.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SetupResult {
    /// The printer.
    pub printer_id: String,
    /// The new version of its layer.
    pub version: i64,
    /// The logbook entry the change shows in.
    pub entry_id: String,
    /// What it wrote.
    pub writes: Vec<SetupWrite>,
}

/// Where a person changes `key` of `printer`.
pub fn link(printer: Option<&PrinterId>, key: &str) -> SettingsLink {
    SettingsLink {
        scope: if printer.is_some() {
            Scope::Printer
        } else {
            Scope::Install
        },
        printer: printer.cloned(),
        agent: None,
        key: key.to_owned(),
    }
}

/// A policy refusal as a service error the tool layer and the routes map.
fn reason_error(reason: Reason) -> ServiceError {
    match reason {
        Reason::SettingsChangeRefused { key, .. } => ServiceError::Refused(Refusal::new(
            key,
            RefusalReason::OwnerOnly {
                owner: "user",
                actor: "agent",
            },
        )),
        Reason::InvalidSetting { key, code, detail } => match code {
            // An agent's calibration value outside the person's range.
            "outside_agent_bounds" | "over_cap" => ServiceError::Forbidden {
                code: "over_cap",
                message: format!("{key}: {detail}"),
            },
            "not_settable" => ServiceError::Refused(Refusal::new(key, RefusalReason::UnknownField)),
            "bed_clear_ack_required" => {
                ServiceError::Refused(Refusal::new(key, RefusalReason::AckRequired))
            }
            _ => ServiceError::Refused(Refusal::new(key, RefusalReason::InvalidValue(detail))),
        },
        other => ServiceError::Forbidden {
            code: other.code(),
            message: other.to_string(),
        },
    }
}

/// Is `name` already another printer's name (ignoring case and spaces)?
async fn name_taken(tx: &mut Tx, printer: &PrinterId, name: &str) -> Result<bool, ServiceError> {
    let norm = |s: &str| {
        s.chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT p.printer_id, coalesce(json_extract(l.settings, '$.\"identity.name\"'), p.name)
         FROM printers p LEFT JOIN settings_layers l
           ON l.scope = 'printer' AND l.scope_id = p.printer_id
         WHERE p.removed_at IS NULL AND p.printer_id != ?",
    )
    .bind(printer.as_str())
    .fetch_all(&mut **tx)
    .await?;
    let want = norm(name);
    Ok(rows.iter().any(|(_, n)| norm(n) == want))
}

/// Store one accepted change of a printer's layer: the layer, the version,
/// its notes and the activity entry. Answers the version.
async fn store_version(
    tx: &mut Tx,
    target: &Target,
    who: &Principal,
    applied: &refab_config::Applied,
    now: i64,
) -> Result<i64, ServiceError> {
    sqlx::query(
        "INSERT INTO settings_layers (scope, scope_id, settings, version, updated_at)
         VALUES (?, ?, '{}', 0, ?) ON CONFLICT (scope, scope_id) DO NOTHING",
    )
    .bind(target.scope_name())
    .bind(target.scope_id())
    .bind(now)
    .execute(&mut **tx)
    .await?;
    let (current,): (i64,) =
        sqlx::query_as("SELECT version FROM settings_layers WHERE scope = ? AND scope_id = ?")
            .bind(target.scope_name())
            .bind(target.scope_id())
            .fetch_one(&mut **tx)
            .await?;
    let version = current + 1;
    let layer = Value::Object(applied.layer.to_map()).to_string();
    let writes: Value = applied
        .writes
        .iter()
        .map(|w| match &w.value {
            Some(v) => json!({"key": w.key, "value": v}),
            None => json!({"key": w.key, "unset": true}),
        })
        .collect();
    sqlx::query(
        "UPDATE settings_layers SET settings = ?, version = ?, updated_at = ?
         WHERE scope = ? AND scope_id = ?",
    )
    .bind(&layer)
    .bind(version)
    .bind(now)
    .bind(target.scope_name())
    .bind(target.scope_id())
    .execute(&mut **tx)
    .await?;
    let (kind, id) = match who {
        Principal::Person(p) => ("person", p.via().actor_id()),
        Principal::Agent(a) => ("agent", a.agent_id().to_string()),
    };
    sqlx::query(
        "INSERT INTO settings_versions (scope, scope_id, version, settings, writes,
                                        actor_kind, actor_id, reverts_version, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, NULL, ?)",
    )
    .bind(target.scope_name())
    .bind(target.scope_id())
    .bind(version)
    .bind(&layer)
    .bind(writes.to_string())
    .bind(kind)
    .bind(id)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    Ok(version)
}

fn bad(why: impl Into<String>) -> ServiceError {
    ServiceError::BadRequest(why.into())
}

/// `update_printer_setup`: change set-up keys of one printer or several,
/// all or nothing. See the module docs.
pub async fn update(
    app: &AppState,
    who: &Principal,
    req: SetupChange,
) -> Result<Vec<SetupResult>, ServiceError> {
    let mut seen = Vec::new();
    for p in &req.printer_ids {
        if seen.contains(&p) {
            return Err(bad(format!("printer {p} is named twice")));
        }
        seen.push(p);
    }
    if req.printer_ids.is_empty() || req.changes.is_empty() {
        return Err(bad("name at least one printer and one change"));
    }
    if req.entry_id.is_some() && req.printer_ids.len() != 1 {
        return Err(bad("entry_id goes with one printer only"));
    }
    let reason = req.reason.trim().to_owned();
    if reason.is_empty() || reason.chars().count() > 500 {
        return Err(bad("reason is 1 to 500 characters"));
    }
    let actor = crate::jobs::facts::actor(app, who).await?;
    let now_t = app.clock.now();
    let now = ts(now_t);

    // The class rule first, for every key, before anything else is looked
    // at: one key that is not a printer's set-up key refuses the whole call.
    if let Principal::Agent(_) = who
        && let Some(key) = refab_policy::agent_class_refusal(
            Scope::Printer,
            req.changes.keys().map(String::as_str),
        )
    {
        let err = reason_error(Reason::SettingsChangeRefused {
            key: key.to_owned(),
            link: link(req.printer_ids.first(), key),
        });
        refused(app, who, &req.printer_ids, &err).await;
        return Err(err);
    }
    for p in &req.printer_ids {
        if !who.reaches(p) {
            return Err(ServiceError::Forbidden {
                code: "printer_not_allowed",
                message: format!("printer {p} is not in this agent's printer allow-list"),
            });
        }
    }

    let writes: Vec<Write> = req
        .changes
        .iter()
        .map(|(k, v)| Write {
            key: k.clone(),
            value: (!v.is_null()).then(|| v.clone()),
        })
        .collect();
    let mut tx = app.db.write().await?;
    let install = InstallFacts {
        kill_switch: crate::kill_switch::engaged(&mut tx).await?,
        utc_offset_s: None,
    };
    let author = Author::of(&mut tx, who).await?;
    let actor_name = (author.kind == "agent").then(|| author.name.clone());
    let mut results = Vec::new();
    let mut syncs = Vec::new();
    for p in &req.printer_ids {
        let target = Target::Printer(p.clone());
        let stack = stored_stack(&mut tx, &target).await?;
        let d = refab_policy::decide_settings_change(&SettingsRequest {
            actor: &actor,
            install: &install,
            stack: &stack,
            target: Scope::Printer,
            writes: &writes,
            now: now_t,
        });
        let applied = match d.outcome {
            Ok(a) => a,
            Err(r) => {
                tx.rollback().await?;
                let err = reason_error(r);
                refused(app, who, &req.printer_ids, &err).await;
                return Err(err);
            }
        };
        if let Some(name) = req.changes.get("identity.name").and_then(Value::as_str)
            && name_taken(&mut tx, p, name).await?
        {
            tx.rollback().await?;
            return Err(ServiceError::Refused(Refusal::new(
                "identity.name",
                RefusalReason::InvalidValue("another printer has this name".into()),
            )));
        }
        // Its logbook entry: the one given (this agent's, of this
        // printer), else a new `setup_changed` entry with the reason.
        let entry_id = match &req.entry_id {
            Some(e) => {
                let entry = logbook::load(&mut tx, e)
                    .await?
                    .filter(|x| x.printer_id == p.as_str())
                    .ok_or(ServiceError::NotFound("logbook entry"))?;
                if entry.author.kind != author.kind || entry.author.id != author.id {
                    tx.rollback().await?;
                    return Err(ServiceError::Forbidden {
                        code: "not_your_entry",
                        message: "a change can be attached only to an entry this agent wrote"
                            .into(),
                    });
                }
                entry.entry_id
            }
            None => {
                logbook::insert(
                    &mut tx,
                    &NewEntry {
                        printer: p.clone(),
                        at: now,
                        kind: Kind::SetupChanged,
                        text: reason.clone(),
                        source: if author.kind == "agent" {
                            Source::Told
                        } else {
                            Source::Person
                        },
                        author: author.clone(),
                        detected: None,
                        question: None,
                    },
                    now,
                )
                .await?
            }
        };
        let version = store_version(&mut tx, &target, who, &applied, now).await?;
        write_notes(
            &mut tx,
            &target,
            version,
            &VersionNotes {
                reason: Some(reason.clone()),
                entry_id: Some(entry_id.clone()),
                ..VersionNotes::default()
            },
            actor_name.as_deref(),
        )
        .await?;
        let keys: Vec<&str> = applied.writes.iter().map(|w| w.key.as_str()).collect();
        activity::record(
            &mut tx,
            Entry::new(ActorRef::from(who), "settings.changed", Outcome::Ok)
                .printer(p)
                .subject(format!("printer:{p}"))
                .detail(json!({"version": version, "keys": keys, "entry_id": entry_id})),
        )
        .await?;
        syncs.extend(config::bump_and_build_syncs(&mut tx, &target).await?);
        results.push(SetupResult {
            printer_id: p.to_string(),
            version,
            writes: version_writes(&mut tx, "printer", p.as_str(), version).await?,
            entry_id,
        });
    }
    tx.commit().await?;
    config::send_syncs(app, syncs).await;
    Ok(results)
}

/// Log a refused change (`settings.change_refused`), never its values.
async fn refused(app: &AppState, who: &Principal, printers: &[PrinterId], err: &ServiceError) {
    let mut entry = Entry::new(
        ActorRef::from(who),
        "settings.change_refused",
        Outcome::Refused,
    )
    .detail(err.detail());
    if let Some(p) = printers.first() {
        entry = entry.printer(p).subject(format!("printer:{p}"));
    }
    if let Err(e) = activity::record_alone(&app.db, entry).await {
        tracing::warn!(error = %e, "a refused settings change was not logged");
    }
}

// --- Undo ------------------------------------------------------------------------

/// The person's Undo of one version of a printer's layer: writes back, for
/// each key it wrote, the value before it. Refused `changed_since` when a
/// later version wrote any of those keys, `already_undone` when undone.
pub async fn undo(
    app: &AppState,
    person: &Person,
    printer: &PrinterId,
    version: i64,
    base_version: Option<i64>,
) -> Result<Changed, ServiceError> {
    let target = Target::Printer(printer.clone());
    let (scope, scope_id) = (target.scope_name(), target.scope_id());
    let mut tx = app.db.read().await?;
    config::printer_device(&mut tx, printer).await?;
    let writes = version_writes(&mut tx, scope, &scope_id, version).await?;
    if writes.is_empty() {
        return Err(ServiceError::NotFound("settings version"));
    }
    if undone_by(&mut tx, scope, &scope_id, version)
        .await?
        .is_some()
    {
        return Err(ServiceError::Conflict {
            code: "already_undone",
            message: format!("version {version} was undone already"),
        });
    }
    let later: Vec<(String,)> = sqlx::query_as(
        "SELECT writes FROM settings_versions WHERE scope = ? AND scope_id = ? AND version > ?",
    )
    .bind(scope)
    .bind(&scope_id)
    .bind(version)
    .fetch_all(&mut *tx)
    .await?;
    tx.rollback().await?;
    let mut since: Vec<String> = later
        .iter()
        .flat_map(|(w,)| written_keys(w))
        .filter(|k| writes.iter().any(|w| &w.key == k))
        .collect();
    since.sort();
    since.dedup();
    if !since.is_empty() {
        return Err(ServiceError::Conflict {
            code: "changed_since",
            message: format!(
                "changed since version {version}: {}; nothing was undone",
                since.join(", ")
            ),
        });
    }
    let mut request = ChangeRequest {
        base_version,
        ..ChangeRequest::default()
    };
    for w in &writes {
        if w.before.is_null() {
            request.unset.push(w.key.clone());
        } else {
            request.set.insert(w.key.clone(), w.before.clone());
        }
    }
    let changed = config::change_as_person(app, person, &target, &request).await?;
    let mut tx = app.db.write().await?;
    sqlx::query(
        "INSERT INTO settings_undos (scope, scope_id, version, undone_by) VALUES (?, ?, ?, ?)",
    )
    .bind(scope)
    .bind(&scope_id)
    .bind(version)
    .bind(changed.version)
    .execute(&mut *tx)
    .await?;
    activity::record(
        &mut tx,
        Entry::new(ActorRef::from(person), "settings.undone", Outcome::Ok)
            .printer(printer)
            .subject(format!("printer:{printer}"))
            .detail(json!({"version": version, "undone_by": changed.version})),
    )
    .await?;
    tx.commit().await?;
    Ok(changed)
}

// --- Marks and confirming ----------------------------------------------------------

/// Who set a key in a printer's layer, and whether a person confirmed an
/// agent's value (printers-api spec, `marks`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Mark {
    /// `person`, `agent`, `detection` or `system`.
    pub by_kind: String,
    /// The actor ID, or `null` for detection and the system.
    pub by_id: Option<String>,
    /// The agent's grant name, `Tray`, `Phone`, `Detected` or `Refab`.
    pub by_name: String,
    /// The version that wrote it (0 if none did).
    pub version: i64,
    /// When.
    pub at: i64,
    /// `{by, at}`, or `null` while an agent's value is unconfirmed.
    pub confirmed: Option<Value>,
}

/// The marks of every key a printer's layer sets.
pub async fn marks(tx: &mut Tx, printer: &PrinterId) -> Result<Map<String, Value>, ServiceError> {
    let doc = config::get(tx, &Target::Printer(printer.clone())).await?;
    type Row = (i64, String, String, Option<String>, i64, Option<String>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT v.version, v.writes, v.actor_kind, v.actor_id, v.created_at, n.actor_name
         FROM settings_versions v LEFT JOIN settings_version_notes n
           ON n.scope = v.scope AND n.scope_id = v.scope_id AND n.version = v.version
         WHERE v.scope = 'printer' AND v.scope_id = ? ORDER BY v.version DESC",
    )
    .bind(printer.as_str())
    .fetch_all(&mut **tx)
    .await?;
    let mut out = Map::new();
    for key in doc.layer.keys() {
        let found = rows
            .iter()
            .find(|(_, w, ..)| written_keys(w).iter().any(|k| k == key));
        let mark = match found {
            Some((version, _, kind, id, at, name)) => {
                let by_name = match kind.as_str() {
                    "agent" => name.clone().unwrap_or_else(|| "Agent".into()),
                    "person" if id.as_deref() == Some("tray") => "Tray".into(),
                    "person" => "Phone".into(),
                    "detection" => "Detected".into(),
                    _ => "Refab".into(),
                };
                let confirmed = if kind == "agent" {
                    let c: Option<(String, i64)> = sqlx::query_as(
                        "SELECT by_id, at FROM settings_confirmations
                         WHERE printer_id = ? AND key = ? AND version = ?",
                    )
                    .bind(printer.as_str())
                    .bind(key)
                    .bind(version)
                    .fetch_optional(&mut **tx)
                    .await?;
                    c.map(|(by, at)| json!({"by": by, "at": at}))
                } else {
                    // Only an agent's value is ever unconfirmed.
                    Some(json!({"by": id.clone().unwrap_or_else(|| kind.clone()), "at": at}))
                };
                Mark {
                    by_kind: kind.clone(),
                    by_id: id.clone(),
                    by_name,
                    version: *version,
                    at: *at,
                    confirmed,
                }
            }
            None => Mark {
                by_kind: "system".into(),
                by_id: None,
                by_name: "Refab".into(),
                version: 0,
                at: 0,
                confirmed: Some(json!({"by": "system", "at": 0})),
            },
        };
        out.insert(
            key.clone(),
            serde_json::to_value(mark).map_err(ServiceError::internal)?,
        );
    }
    Ok(out)
}

/// The keys the policy relies on under `auto_approve` (the nozzle, the
/// loaded material) whose value in the printer's layer is an agent's, not
/// yet confirmed by a person. Pass to `refab_policy::decide_with_setup_marks`.
pub async fn unconfirmed_policy_keys(
    tx: &mut Tx,
    printer: &PrinterId,
) -> Result<Vec<String>, ServiceError> {
    let marks = marks(tx, printer).await?;
    Ok(refab_config::POLICY_RELIED_SETUP_KEYS
        .iter()
        .filter(|k| {
            marks
                .get(**k)
                .is_some_and(|m| m["by_kind"] == "agent" && m["confirmed"].is_null())
        })
        .map(|k| (*k).to_owned())
        .collect())
}

/// `POST /v1/settings/printer/{id}/confirm`'s body.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmRequest {
    /// 1–32 keys with an agent's mark.
    pub keys: Vec<String>,
    /// The layer's current version.
    pub version: i64,
}

/// The person confirms agent-set values without changing them.
pub async fn confirm(
    app: &AppState,
    person: &Person,
    printer: &PrinterId,
    req: &ConfirmRequest,
) -> Result<Map<String, Value>, ServiceError> {
    if req.keys.is_empty() || req.keys.len() > 32 {
        return Err(bad("confirm 1 to 32 keys"));
    }
    let now = ts(app.clock.now());
    let mut tx = app.db.write().await?;
    let doc = config::get(&mut tx, &Target::Printer(printer.clone())).await?;
    if doc.version != req.version {
        return Err(ServiceError::Conflict {
            code: "version_conflict",
            message: format!(
                "the layer is at version {}, not {}",
                doc.version, req.version
            ),
        });
    }
    let current = marks(&mut tx, printer).await?;
    for key in &req.keys {
        let Some(m) = current.get(key).filter(|m| m["by_kind"] == "agent") else {
            return Err(ServiceError::Refused(Refusal::new(
                key.clone(),
                RefusalReason::InvalidValue("this key has no agent's value to confirm".into()),
            )));
        };
        sqlx::query(
            "INSERT INTO settings_confirmations (printer_id, key, version, by_id, at)
             VALUES (?, ?, ?, ?, ?) ON CONFLICT DO NOTHING",
        )
        .bind(printer.as_str())
        .bind(key)
        .bind(m["version"].as_i64().unwrap_or(0))
        .bind(person.via().actor_id())
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    activity::record(
        &mut tx,
        Entry::new(ActorRef::from(person), "settings.confirmed", Outcome::Ok)
            .printer(printer)
            .subject(format!("printer:{printer}"))
            .detail(json!({"keys": req.keys, "version": req.version})),
    )
    .await?;
    let out = marks(&mut tx, printer).await?;
    tx.commit().await?;
    Ok(out)
}

// --- Proposals -----------------------------------------------------------------

/// Does `key` name a secret (an access code, an API key, a token, a
/// password, a signing key)? Settings fields never do, nor the Assistant's
/// settings (`assistant.monthly_cap_tokens` counts tokens, it is not one).
pub fn is_secret_key(key: &str) -> bool {
    if refab_config::field(key).is_some() || ASSISTANT_KEYS.contains(&key) {
        return false;
    }
    let k = key.to_ascii_lowercase().replace('-', "_");
    [
        "access_code",
        "api_key",
        "apikey",
        "token",
        "password",
        "passwd",
        "secret",
        "credential",
        "signing_key",
        "private_key",
        "tls_key",
    ]
    .iter()
    .any(|s| k.contains(s))
}

/// Is `key` one a person may write in the `scope` layer, so it can be
/// proposed? `user`, `assistant` and `agent_bounded` fields; never a
/// `local`, `detected` or `system` field, nor the standing bed-clear
/// acknowledgment (the person gives it in the card).
fn proposable(key: &str, scope: Scope) -> bool {
    key != BED_CLEAR_ACK_KEY
        && refab_config::field(key).is_some_and(|f| {
            f.settable_at(scope)
                && matches!(
                    f.owner,
                    Owner::User | Owner::Assistant | Owner::AgentBounded { .. }
                )
        })
}

/// `request_settings_change`'s answer for the install or a printer. It never
/// changes a setting.
#[derive(Clone, Debug, PartialEq)]
pub enum Proposed {
    /// A proposal was stored; the agent's answer is still
    /// `settings_change_refused`.
    Stored {
        /// The first key.
        key: String,
        /// `spr_…`.
        proposal_id: String,
    },
    /// A key names a secret: nothing stored, the value dropped.
    Secret {
        /// The key (never the value).
        key: String,
    },
    /// A key cannot be proposed (a `local`, `detected` or `system` field,
    /// the acknowledgment, or an unknown key).
    NotProposable {
        /// The key.
        key: String,
        /// `settings_change_refused` with a link.
        reason: Reason,
        /// For a value the person's checks refuse on a key the agent may
        /// not write: the check's code (`detail.invalid`).
        invalid: Option<&'static str>,
    },
    /// A value of a set-up key fails the person's checks: nothing proposed.
    Invalid(Refusal),
}

/// A stored proposal (printers-api spec, "Proposal").
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Proposal {
    /// `spr_…`.
    pub proposal_id: String,
    /// `install` or `printer`.
    pub scope: String,
    /// The layer's object.
    pub id: String,
    /// The layer's version when proposed.
    pub base_version: i64,
    /// `[{key, now, proposed, class}]`.
    pub items: Value,
    /// The agent's words.
    pub reason: String,
    /// `{kind: "agent", id, name}`.
    pub by: Value,
    /// `waiting`, `saved`, `dismissed`, `superseded` or `expired`.
    pub state: String,
    /// When.
    pub created_at: i64,
    /// When it closed.
    pub closed_at: Option<i64>,
}

/// Propose a change for the person (`request_settings_change`). See the
/// module docs. `target` is the install or a printer.
pub async fn propose(
    app: &AppState,
    who: &Principal,
    target: &Target,
    changes: Map<String, Value>,
    reason: Option<String>,
) -> Result<Proposed, ServiceError> {
    // A secret first: its value is dropped here, never stored or echoed.
    if let Some(key) = changes.keys().find(|k| is_secret_key(k)) {
        return Ok(Proposed::Secret { key: key.clone() });
    }
    // The Assistant's own settings (ADR-0038): the install's, held by the
    // Assistant service rather than a layer of refab-config.
    if matches!(target, Target::Install) && changes.keys().any(|k| is_assistant_key(k)) {
        return propose_assistant(app, who, changes, reason).await;
    }
    let scope = target.scope();
    let printer = match target {
        Target::Printer(p) => Some(p.clone()),
        _ => None,
    };
    if let Some(key) = changes.keys().find(|k| !proposable(k, scope)) {
        return Ok(Proposed::NotProposable {
            key: key.clone(),
            reason: Reason::SettingsChangeRefused {
                key: key.clone(),
                link: link(printer.as_ref(), key),
            },
            invalid: None,
        });
    }
    let now_t = app.clock.now();
    let now = ts(now_t);
    let mut tx = app.db.write().await?;
    let stack = stored_stack(&mut tx, target).await?;
    // The person's checks: the same rules a person's change goes through.
    // Turning on auto-approve is checked with the acknowledgment the person
    // would give in the card; it is never part of the proposal.
    let mut writes: Vec<Write> = changes
        .iter()
        .map(|(k, v)| Write {
            key: k.clone(),
            value: (!v.is_null()).then(|| v.clone()),
        })
        .collect();
    if let Some(p) = &printer
        && changes.get("approval_mode") == Some(&json!("auto_approve"))
    {
        writes.push(Write::set(
            BED_CLEAR_ACK_KEY,
            json!({"user": app.install.person_id, "printer": p, "at": now_t}),
        ));
    }
    let person = Actor::User(app.install.person_id.clone());
    if let Err(r) = refab_config::apply_change(&stack, scope, &person, now_t, &writes) {
        tx.rollback().await?;
        // The policy's code for the agent: the check's own for a key it may
        // write itself; `settings_change_refused` for any other (the class
        // rule comes before the value), naming the check.
        if refab_policy::agent_class_refusal(scope, [r.key.as_str()]).is_none() {
            return Ok(Proposed::Invalid(r));
        }
        return Ok(Proposed::NotProposable {
            reason: Reason::SettingsChangeRefused {
                key: r.key.clone(),
                link: link(printer.as_ref(), &r.key),
            },
            invalid: Some(r.code()),
            key: r.key,
        });
    }
    let resolved = stack.resolve();
    let items: Vec<Value> = changes
        .iter()
        .map(|(k, v)| {
            json!({
                "key": k,
                "now": resolved.get(k).cloned().unwrap_or(Value::Null),
                "proposed": v,
                "class": refab_config::class_of(k).name(),
            })
        })
        .collect();
    let (base_version,): (i64,) = sqlx::query_as(
        "SELECT coalesce((SELECT version FROM settings_layers WHERE scope = ? AND scope_id = ?), 0)",
    )
    .bind(target.scope_name())
    .bind(target.scope_id())
    .fetch_one(&mut *tx)
    .await?;
    let keys: Vec<String> = changes.keys().cloned().collect();
    let proposal_id = store_proposal(
        &mut tx,
        who,
        now,
        NewProposal {
            target,
            base_version,
            items,
            reason,
            keys: &keys,
            assistant: false,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Proposed::Stored {
        key: keys.first().cloned().unwrap_or_default(),
        proposal_id,
    })
}

/// The Assistant's settings (configuration.md, "Assistant"): owner `user`,
/// class `safety`. An agent may only propose them (ADR-0038).
pub const ASSISTANT_KEYS: &[&str] = &[
    "assistant.provider",
    "assistant.base_url",
    "assistant.model",
    "assistant.monthly_cap_tokens",
    "assistant.retention_days",
];

/// Does `key` name one of the Assistant's settings, or claim to?
pub fn is_assistant_key(key: &str) -> bool {
    key.starts_with("assistant.")
}

/// `request_settings_change` for the Assistant's settings (app-socket.md,
/// "Settings", "Proposals"): when every key is one of [`ASSISTANT_KEYS`]
/// and the values pass the person's checks (the change checked as a whole,
/// the address rules included), an install-scope proposal whose
/// `base_version` is the Assistant settings' `version`. Nothing is ever
/// saved here: only the person's `PATCH /v1/assistant/settings` with its
/// `proposal_id` does. One key that is not an Assistant setting refuses the
/// whole call; a value that fails the checks is refused naming the check
/// (`detail.invalid`), and nothing is proposed.
async fn propose_assistant(
    app: &AppState,
    who: &Principal,
    changes: Map<String, Value>,
    reason: Option<String>,
) -> Result<Proposed, ServiceError> {
    let refused = |key: &str, invalid: Option<&'static str>| Proposed::NotProposable {
        key: key.to_owned(),
        reason: Reason::SettingsChangeRefused {
            key: key.to_owned(),
            link: link(None, key),
        },
        invalid,
    };
    if let Some(key) = changes
        .keys()
        .find(|k| !ASSISTANT_KEYS.contains(&k.as_str()))
    {
        return Ok(refused(key, None));
    }
    // Only the address may be proposed as `null` (unused under the others).
    if let Some(key) = changes
        .iter()
        .find(|(k, v)| v.is_null() && k.as_str() != "assistant.base_url")
        .map(|(k, _)| k)
    {
        return Ok(refused(key, Some("invalid_value")));
    }
    let short = |k: &str| k.trim_start_matches("assistant.").to_owned();
    let parse = |m: Map<String, Value>| serde_json::from_value::<SettingsChange>(Value::Object(m));
    let change = match parse(changes.iter().map(|(k, v)| (short(k), v.clone())).collect()) {
        Ok(c) => c,
        Err(_) => {
            let key = changes
                .iter()
                .find(|(k, v)| parse(Map::from_iter([(short(k), (*v).clone())])).is_err())
                .map_or_else(
                    || changes.keys().next().cloned().unwrap_or_default(),
                    |(k, _)| k.clone(),
                );
            return Ok(refused(&key, Some("invalid_value")));
        }
    };
    let before = assistant_store::settings(&app.db).await?;
    let own = crate::assistant::for_app(app).own_listeners();
    match assistant_store::apply(&before, &change, &own) {
        Ok(_) => {}
        Err(SettingsError::Invalid { key, .. }) => return Ok(refused(key, Some("invalid_value"))),
        Err(SettingsError::Service(e)) => return Err(e),
        Err(SettingsError::VersionConflict) => {
            return Err(ServiceError::Internal("no version was given".into()));
        }
    }
    let now_values =
        serde_json::to_value(&before).map_err(|e| ServiceError::Internal(e.to_string()))?;
    let items: Vec<Value> = changes
        .iter()
        .map(|(k, v)| {
            json!({
                "key": k,
                "now": now_values.get(short(k)).cloned().unwrap_or(Value::Null),
                "proposed": v,
                "class": "safety",
            })
        })
        .collect();
    let keys: Vec<String> = changes.keys().cloned().collect();
    let now = ts(app.clock.now());
    let mut tx = app.db.write().await?;
    let proposal_id = store_proposal(
        &mut tx,
        who,
        now,
        NewProposal {
            target: &Target::Install,
            base_version: before.version,
            items,
            reason,
            keys: &keys,
            assistant: true,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Proposed::Stored {
        key: keys.first().cloned().unwrap_or_default(),
        proposal_id,
    })
}

/// The person saves an Assistant proposal (`PATCH /v1/assistant/settings`
/// with `proposal_id`), inside the transaction that writes the change: the
/// proposal becomes `saved`. Not an Assistant proposal, or none: `404
/// not_found`; not `waiting`: `409 proposal_closed`, and nothing changes.
pub async fn close_assistant_proposal(
    tx: &mut Tx,
    proposal_id: &str,
    now: i64,
) -> Result<(), ServiceError> {
    expire_old(tx, now).await?;
    let row: Option<(String, bool)> = sqlx::query_as(concat!(
        "SELECT scope, ",
        is_assistant!(),
        " FROM settings_proposals WHERE proposal_id = ?"
    ))
    .bind(proposal_id)
    .fetch_optional(&mut **tx)
    .await?;
    match row {
        Some((scope, true)) if scope == "install" => {}
        _ => return Err(ServiceError::NotFound("proposal")),
    }
    close(tx, proposal_id, "saved", now).await?;
    Ok(())
}

/// A proposal to store.
struct NewProposal<'a> {
    target: &'a Target,
    base_version: i64,
    items: Vec<Value>,
    reason: Option<String>,
    keys: &'a [String],
    /// Of the Assistant's settings (`assistant.*` keys, ADR-0038).
    assistant: bool,
}

/// Store a waiting proposal: expire old ones, supersede this agent's
/// earlier waiting one for the same layer, keep at most [`MAX_WAITING`]
/// waiting, and log it (keys only, never a value). Returns its ID.
async fn store_proposal(
    tx: &mut Tx,
    who: &Principal,
    now: i64,
    p: NewProposal<'_>,
) -> Result<String, ServiceError> {
    let author = Author::of(tx, who).await?;
    let (scope_name, scope_id) = (p.target.scope_name(), p.target.scope_id());
    expire_old(tx, now).await?;
    sqlx::query(concat!(
        "UPDATE settings_proposals SET state = 'superseded', closed_at = ?
         WHERE state = 'waiting' AND scope = ? AND scope_id = ? AND by_id = ? AND ",
        is_assistant!(),
        " = ?"
    ))
    .bind(now)
    .bind(scope_name)
    .bind(&scope_id)
    .bind(&author.id)
    .bind(p.assistant)
    .execute(&mut **tx)
    .await?;
    let proposal_id = ids::new_id("spr");
    let reason: String = p.reason.unwrap_or_default().chars().take(500).collect();
    sqlx::query(
        "INSERT INTO settings_proposals (proposal_id, scope, scope_id, base_version, items,
                                         reason, by_id, by_name, state, created_at, closed_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'waiting', ?, NULL)",
    )
    .bind(&proposal_id)
    .bind(scope_name)
    .bind(&scope_id)
    .bind(p.base_version)
    .bind(Value::Array(p.items).to_string())
    .bind(&reason)
    .bind(&author.id)
    .bind(&author.name)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    // At most 5 waiting per layer: the oldest past that expire.
    sqlx::query(concat!(
        "UPDATE settings_proposals SET state = 'expired', closed_at = ?
         WHERE proposal_id IN (
             SELECT proposal_id FROM settings_proposals
             WHERE state = 'waiting' AND scope = ? AND scope_id = ? AND ",
        is_assistant!(),
        " = ?
             ORDER BY created_at DESC, proposal_id DESC LIMIT -1 OFFSET ?)"
    ))
    .bind(now)
    .bind(scope_name)
    .bind(&scope_id)
    .bind(p.assistant)
    .bind(MAX_WAITING)
    .execute(&mut **tx)
    .await?;
    let mut entry = Entry::new(ActorRef::from(who), "settings.proposed", Outcome::Ok)
        .subject(format!("{scope_name}:{scope_id}"))
        .detail(json!({"proposal_id": proposal_id, "keys": p.keys}));
    if let Target::Printer(printer) = p.target {
        entry = entry.printer(printer);
    }
    activity::record(tx, entry).await?;
    Ok(proposal_id)
}

type ProposalRow = (
    String,
    String,
    String,
    i64,
    String,
    String,
    String,
    String,
    String,
    i64,
    Option<i64>,
);

macro_rules! proposal_select {
    ($rest:literal) => {
        concat!(
            "SELECT proposal_id, scope, scope_id, base_version, items, reason,
                    by_id, by_name, state, created_at, closed_at
             FROM settings_proposals ",
            $rest
        )
    };
}

fn proposal(r: ProposalRow) -> Proposal {
    let (
        proposal_id,
        scope,
        id,
        base_version,
        items,
        reason,
        by_id,
        by_name,
        state,
        created_at,
        closed_at,
    ) = r;
    Proposal {
        proposal_id,
        scope,
        id,
        base_version,
        items: serde_json::from_str(&items).unwrap_or(Value::Null),
        reason,
        by: json!({"kind": "agent", "id": by_id, "name": by_name}),
        state,
        created_at,
        closed_at,
    }
}

async fn expire_old(tx: &mut Tx, now: i64) -> Result<(), ServiceError> {
    sqlx::query(
        "UPDATE settings_proposals SET state = 'expired', closed_at = ?
         WHERE state = 'waiting' AND created_at < ?",
    )
    .bind(now)
    .bind(now - PROPOSAL_TTL_S)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// One proposal.
pub async fn get_proposal(
    app: &AppState,
    who: &Principal,
    proposal_id: &str,
) -> Result<Proposal, ServiceError> {
    let now = ts(app.clock.now());
    let mut tx = app.db.write().await?;
    expire_old(&mut tx, now).await?;
    let row: Option<ProposalRow> = sqlx::query_as(proposal_select!("WHERE proposal_id = ?"))
        .bind(proposal_id)
        .fetch_optional(&mut *tx)
        .await?;
    tx.commit().await?;
    let p = row
        .map(proposal)
        .ok_or(ServiceError::NotFound("proposal"))?;
    if p.scope == "printer" && !PrinterId::parse(&p.id).is_ok_and(|id| who.reaches(&id)) {
        return Err(ServiceError::NotFound("proposal"));
    }
    Ok(p)
}

/// Proposals, newest first: of one printer, or all; `waiting` by default.
pub async fn list_proposals(
    app: &AppState,
    who: &Principal,
    printer: Option<&PrinterId>,
    state: Option<&str>,
) -> Result<Vec<Proposal>, ServiceError> {
    let state = state.unwrap_or("waiting");
    if !["waiting", "saved", "dismissed", "superseded", "expired"].contains(&state) {
        return Err(bad(format!("unknown proposal state {state}")));
    }
    let now = ts(app.clock.now());
    let mut tx = app.db.write().await?;
    expire_old(&mut tx, now).await?;
    let rows: Vec<ProposalRow> = sqlx::query_as(proposal_select!(
        "WHERE state = ?1 AND (?2 IS NULL OR (scope = 'printer' AND scope_id = ?2))
         ORDER BY created_at DESC, proposal_id DESC"
    ))
    .bind(state)
    .bind(printer.map(PrinterId::as_str))
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows
        .into_iter()
        .map(proposal)
        .filter(|p| {
            p.scope != "printer" || PrinterId::parse(&p.id).is_ok_and(|id| who.reaches(&id))
        })
        .collect())
}

async fn close(
    tx: &mut Tx,
    proposal_id: &str,
    state: &str,
    now: i64,
) -> Result<Proposal, ServiceError> {
    expire_old(tx, now).await?;
    let row: Option<ProposalRow> = sqlx::query_as(proposal_select!("WHERE proposal_id = ?"))
        .bind(proposal_id)
        .fetch_optional(&mut **tx)
        .await?;
    let p = row
        .map(proposal)
        .ok_or(ServiceError::NotFound("proposal"))?;
    if p.state != "waiting" {
        return Err(ServiceError::Conflict {
            code: "proposal_closed",
            message: format!("the proposal is {}", p.state),
        });
    }
    sqlx::query("UPDATE settings_proposals SET state = ?, closed_at = ? WHERE proposal_id = ?")
        .bind(state)
        .bind(now)
        .bind(proposal_id)
        .execute(&mut **tx)
        .await?;
    Ok(Proposal {
        state: state.into(),
        closed_at: Some(now),
        ..p
    })
}

/// `Not now`: the person dismisses a proposal.
pub async fn dismiss(
    app: &AppState,
    person: &Person,
    proposal_id: &str,
) -> Result<Proposal, ServiceError> {
    let now = ts(app.clock.now());
    let mut tx = app.db.write().await?;
    let p = close(&mut tx, proposal_id, "dismissed", now).await?;
    activity::record(
        &mut tx,
        Entry::new(
            ActorRef::from(person),
            "settings.proposal_dismissed",
            Outcome::Ok,
        )
        .subject(proposal_id.to_owned()),
    )
    .await?;
    tx.commit().await?;
    Ok(p)
}

/// The person saves a proposal: their change (with the values they had on
/// screen) goes through the ordinary rules; on success the proposal is
/// `saved` and the version names it.
pub async fn save_proposal(
    app: &AppState,
    person: &Person,
    target: &Target,
    proposal_id: &str,
    request: &ChangeRequest,
) -> Result<Changed, ServiceError> {
    {
        let now = ts(app.clock.now());
        let mut tx = app.db.write().await?;
        expire_old(&mut tx, now).await?;
        let row: Option<(String, String, String, bool)> = sqlx::query_as(concat!(
            "SELECT scope, scope_id, state, ",
            is_assistant!(),
            " FROM settings_proposals WHERE proposal_id = ?"
        ))
        .bind(proposal_id)
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        let (scope, scope_id, state, assistant) = row.ok_or(ServiceError::NotFound("proposal"))?;
        // An Assistant proposal is saved only with `PATCH /v1/assistant/settings`.
        if assistant || scope != target.scope_name() || scope_id != target.scope_id() {
            return Err(ServiceError::NotFound("proposal"));
        }
        if state != "waiting" {
            return Err(ServiceError::Conflict {
                code: "proposal_closed",
                message: format!("the proposal is {state}"),
            });
        }
    }
    let changed = config::change_as_person(app, person, target, request).await?;
    let now = ts(app.clock.now());
    let mut tx = app.db.write().await?;
    close(&mut tx, proposal_id, "saved", now).await?;
    write_notes(
        &mut tx,
        target,
        changed.version,
        &VersionNotes {
            proposal_id: Some(proposal_id.to_owned()),
            ..VersionNotes::default()
        },
        None,
    )
    .await?;
    tx.commit().await?;
    Ok(changed)
}

/// The line of a person's own set-up change (`printer-logbook.md`, "A
/// set-up change with no entry").
pub const CHANGED_IN_SETTINGS: &str = "Changed in settings";

/// A person's own settings change on a printer (`PATCH
/// /v1/settings/printer/{id}`, a proposal saved included) that wrote a
/// set-up key gets a `setup_changed` entry of its own, `person`, `Changed
/// in settings`, which lists the change with its Undo. A change of safety
/// keys only is no logbook entry: it is in the settings history and the
/// activity log. Returns the entry's ID, if one was written.
pub async fn log_person_change(
    app: &AppState,
    person: &Person,
    printer: &PrinterId,
    changed: &Changed,
) -> Result<Option<String>, ServiceError> {
    let setup = written_keys(&changed.writes.to_string())
        .iter()
        .any(|k| refab_config::class_of(k) == Class::Setup);
    if !setup {
        return Ok(None);
    }
    let now = ts(app.clock.now());
    let target = Target::Printer(printer.clone());
    let mut tx = app.db.write().await?;
    let entry_id = logbook::insert(
        &mut tx,
        &NewEntry {
            printer: printer.clone(),
            at: now,
            kind: Kind::SetupChanged,
            text: CHANGED_IN_SETTINGS.into(),
            source: Source::Person,
            author: Author::person(person),
            detected: None,
            question: None,
        },
        now,
    )
    .await?;
    write_notes(
        &mut tx,
        &target,
        changed.version,
        &VersionNotes {
            entry_id: Some(entry_id.clone()),
            ..VersionNotes::default()
        },
        None,
    )
    .await?;
    activity::record(
        &mut tx,
        Entry::new(ActorRef::from(person), "printer.log_added", Outcome::Ok)
            .printer(printer)
            .subject(entry_id.clone()),
    )
    .await?;
    tx.commit().await?;
    Ok(Some(entry_id))
}

/// The class of a key, for the routes and tools.
pub fn class_name(key: &str) -> &'static str {
    match refab_config::class_of(key) {
        Class::Setup => "setup",
        Class::Safety => "safety",
    }
}
