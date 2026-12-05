//! Settings: layers, ownership, versions and sync (configuration spec,
//! ADR-0010, ADR-0028). The rules live in `refab-config`; this module stores
//! layers, runs every change through [`refab_config::apply_change`], keeps
//! each accepted change as a version with its actor, reverts, and sends each
//! affected bridge its resolved settings as `config.sync`.
//!
//! v0 keeps three layers: install, bridge and printer. The install layer is
//! refab-config's account layer (ADR-0028: the account layer becomes the
//! install layer). The location layer is not used yet and the job layer
//! belongs to print jobs (M1-10).

use refab_config::sync::config_sync;
use refab_config::{
    Actor, BED_CLEAR_ACK_KEY, Layer, LayerStack, Refusal, RefusalReason, Scope, View, Write,
    apply_change,
};
use refab_protocol::commands::ConfigSync;
use refab_protocol::{CommandBody, DeviceId, PrinterId, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::db::{Tx, ts};
use crate::error::ServiceError;
use crate::principal::{Person, Principal};
use crate::state::AppState;

/// The install layer's scope ID.
const INSTALL: &str = "install";

/// The layer a change or read is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// The install layer (refab-config's account layer).
    Install,
    /// A bridge's layer.
    Bridge(DeviceId),
    /// A printer's layer.
    Printer(PrinterId),
}

impl Target {
    /// Parse the `{scope}` or `{scope}/{id}` of a settings URL:
    /// `install`, `bridge/{device_id}` or `printer/{printer_id}`.
    pub fn parse(scope: &str, id: Option<&str>) -> Result<Self, ServiceError> {
        let bad = || ServiceError::BadRequest(format!("unknown settings scope {scope}"));
        match (scope, id) {
            ("install", None) => Ok(Target::Install),
            ("bridge", Some(id)) => DeviceId::parse(id).map(Target::Bridge).map_err(|_| bad()),
            ("printer", Some(id)) => PrinterId::parse(id).map(Target::Printer).map_err(|_| bad()),
            _ => Err(bad()),
        }
    }

    /// The `refab-config` scope.
    pub fn scope(&self) -> Scope {
        match self {
            Target::Install => Scope::Install,
            Target::Bridge(_) => Scope::Bridge,
            Target::Printer(_) => Scope::Printer,
        }
    }

    /// The scope's name as stored.
    pub fn scope_name(&self) -> &'static str {
        match self {
            Target::Install => "install",
            Target::Bridge(_) => "bridge",
            Target::Printer(_) => "printer",
        }
    }

    /// The ID of the object the layer belongs to (`install` for the install).
    pub fn scope_id(&self) -> String {
        match self {
            Target::Install => INSTALL.into(),
            Target::Bridge(d) => d.to_string(),
            Target::Printer(p) => p.to_string(),
        }
    }

    fn view(&self) -> View {
        match self {
            Target::Install => View::Install,
            Target::Bridge(_) => View::Bridge,
            Target::Printer(_) => View::Printer,
        }
    }

    fn subject(&self) -> String {
        format!("{}:{}", self.scope_name(), self.scope_id())
    }
}

/// A change: keys to set, keys to unset (inherit again), and optionally the
/// version it was made against.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeRequest {
    /// Keys to set.
    #[serde(default)]
    pub set: Map<String, Value>,
    /// Keys to remove from the layer.
    #[serde(default)]
    pub unset: Vec<String>,
    /// Refuse with `version_conflict` unless the layer is at this version.
    #[serde(default)]
    pub base_version: Option<i64>,
}

impl ChangeRequest {
    fn writes(&self) -> Vec<Write> {
        self.set
            .iter()
            .map(|(k, v)| Write {
                key: k.clone(),
                value: Some(v.clone()),
            })
            .chain(self.unset.iter().map(Write::unset))
            .collect()
    }
}

/// A layer and what it resolves to.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SettingsDoc {
    /// `install`, `bridge` or `printer`.
    pub scope: &'static str,
    /// `install`, the device or the printer.
    pub id: String,
    /// The layer's version (0 before the first change).
    pub version: i64,
    /// The keys this layer sets.
    pub layer: Map<String, Value>,
    /// The resolved view: every field, with inherited values.
    pub resolved: Value,
    /// Rules the resolved view breaks (normally none).
    pub violations: Vec<String>,
    /// For a printer: its bridge-local settings as last reported
    /// (read-only; `allow_auto_approve` is set only in the tray).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local: Option<Value>,
}

/// One stored version.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct VersionRecord {
    /// The version number.
    pub version: i64,
    /// The whole layer after the change.
    pub layer: Value,
    /// The writes made.
    pub writes: Value,
    /// `person`, `agent`, `detection` or `system`.
    pub actor_kind: String,
    /// `tray`, `phone:<id>` or the agent grant.
    pub actor_id: Option<String>,
    /// The version this change reverted to, if it was a revert.
    pub reverts_version: Option<i64>,
    /// When, Unix seconds.
    pub at: i64,
}

fn parse_object(text: &str) -> Map<String, Value> {
    match serde_json::from_str(text) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    }
}

struct StoredLayer {
    settings: Map<String, Value>,
    version: i64,
}

async fn load_layer(tx: &mut Tx, target: &Target) -> Result<Option<StoredLayer>, ServiceError> {
    load_scope(tx, target.scope_name(), &target.scope_id()).await
}

async fn load_scope(
    tx: &mut Tx,
    scope: &str,
    scope_id: &str,
) -> Result<Option<StoredLayer>, ServiceError> {
    let row: Option<(String, i64)> = sqlx::query_as(
        "SELECT settings, version FROM settings_layers WHERE scope = ? AND scope_id = ?",
    )
    .bind(scope)
    .bind(scope_id)
    .fetch_optional(&mut **tx)
    .await?;
    Ok(row.map(|(settings, version)| StoredLayer {
        settings: parse_object(&settings),
        version,
    }))
}

/// Make sure the layer row exists (a bridge or printer layer is created on
/// first use) and that its object exists.
async fn ensure_layer(tx: &mut Tx, target: &Target) -> Result<(), ServiceError> {
    ensure_target_exists(tx, target).await?;
    sqlx::query(
        "INSERT INTO settings_layers (scope, scope_id, settings, version, updated_at)
         VALUES (?, ?, '{}', 0, unixepoch())
         ON CONFLICT (scope, scope_id) DO NOTHING",
    )
    .bind(target.scope_name())
    .bind(target.scope_id())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn ensure_target_exists(tx: &mut Tx, target: &Target) -> Result<(), ServiceError> {
    match target {
        Target::Install => Ok(()),
        Target::Bridge(d) => {
            let row: Option<(String,)> = sqlx::query_as(
                "SELECT device_id FROM devices WHERE device_id = ? AND revoked_at IS NULL",
            )
            .bind(d.as_str())
            .fetch_optional(&mut **tx)
            .await?;
            row.map(|_| ()).ok_or(ServiceError::NotFound("bridge"))
        }
        Target::Printer(p) => printer_device(tx, p).await.map(|_| ()),
    }
}

/// The bridge a printer is on.
pub async fn printer_device(tx: &mut Tx, printer: &PrinterId) -> Result<DeviceId, ServiceError> {
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT device_id FROM printers WHERE printer_id = ? AND removed_at IS NULL",
    )
    .bind(printer.as_str())
    .fetch_optional(&mut **tx)
    .await?;
    let (d,) = row.ok_or(ServiceError::NotFound("printer"))?;
    DeviceId::parse(&d).map_err(ServiceError::internal)
}

fn to_layer(
    scope: Scope,
    printer: Option<PrinterId>,
    stored: Option<StoredLayer>,
) -> Result<Layer, ServiceError> {
    let map = stored.map(|s| s.settings).unwrap_or_default();
    Layer::from_map(scope, printer, map)
        .map_err(|r| ServiceError::Internal(format!("stored layer is invalid: {r}")))
}

/// The layer stack that applies to `target`: install; install and bridge;
/// or install, bridge and printer.
async fn stack_for(tx: &mut Tx, target: &Target) -> Result<LayerStack, ServiceError> {
    let install = to_layer(
        Scope::Install,
        None,
        load_scope(tx, "install", INSTALL).await?,
    )?;
    let mut layers = vec![install];
    let device = match target {
        Target::Install => None,
        Target::Bridge(d) => Some(d.clone()),
        Target::Printer(p) => Some(printer_device(tx, p).await?),
    };
    if let Some(d) = device {
        layers.push(to_layer(
            Scope::Bridge,
            None,
            load_scope(tx, "bridge", d.as_str()).await?,
        )?);
    }
    if let Target::Printer(p) = target {
        layers.push(to_layer(
            Scope::Printer,
            Some(p.clone()),
            load_scope(tx, "printer", p.as_str()).await?,
        )?);
    }
    LayerStack::new(layers).map_err(ServiceError::internal)
}

/// Read a layer and its resolved view.
pub async fn get(tx: &mut Tx, target: &Target) -> Result<SettingsDoc, ServiceError> {
    ensure_target_exists(tx, target).await?;
    let stored = load_layer(tx, target).await?;
    let version = stored.as_ref().map_or(0, |s| s.version);
    let layer = stored.map(|s| s.settings).unwrap_or_default();
    let resolved = stack_for(tx, target).await?.resolve();
    let violations = match target {
        Target::Install => resolved.install().err(),
        Target::Bridge(_) => resolved.bridge().err(),
        Target::Printer(_) => resolved.printer().err(),
    }
    .unwrap_or_default()
    .iter()
    .map(ToString::to_string)
    .collect();
    let local = match target {
        Target::Printer(p) => {
            let row: Option<(String,)> =
                sqlx::query_as("SELECT local_settings FROM printer_shadow WHERE printer_id = ?")
                    .bind(p.as_str())
                    .fetch_optional(&mut **tx)
                    .await?;
            Some(row.map_or(json!({"allow_auto_approve": false}), |(v,)| {
                serde_json::from_str(&v).unwrap_or(Value::Null)
            }))
        }
        _ => None,
    };
    Ok(SettingsDoc {
        scope: target.scope_name(),
        id: target.scope_id(),
        version,
        layer,
        resolved: resolved.view_json(target.view()),
        violations,
        local,
    })
}

/// The versions of a layer, newest first.
pub async fn versions(tx: &mut Tx, target: &Target) -> Result<Vec<VersionRecord>, ServiceError> {
    ensure_target_exists(tx, target).await?;
    type Row = (
        i64,
        String,
        String,
        String,
        Option<String>,
        Option<i64>,
        i64,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT version, settings, writes, actor_kind, actor_id, reverts_version, created_at
         FROM settings_versions WHERE scope = ? AND scope_id = ? ORDER BY version DESC",
    )
    .bind(target.scope_name())
    .bind(target.scope_id())
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(version, layer, writes, actor_kind, actor_id, reverts_version, at)| VersionRecord {
                version,
                layer: serde_json::from_str(&layer).unwrap_or(Value::Null),
                writes: serde_json::from_str(&writes).unwrap_or(Value::Null),
                actor_kind,
                actor_id,
                reverts_version,
                at,
            },
        )
        .collect())
}

/// The result of an accepted change.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Changed {
    /// The new version.
    pub version: i64,
    /// Every write applied, including the ones the rules added.
    pub writes: Value,
    /// The layer and its resolved view after the change.
    pub settings: SettingsDoc,
}

fn writes_json(writes: &[Write]) -> Value {
    Value::Array(
        writes
            .iter()
            .map(|w| match &w.value {
                Some(v) => json!({"key": w.key, "value": v}),
                None => json!({"key": w.key, "unset": true}),
            })
            .collect(),
    )
}

/// Change settings as a person (human-only settings UI in the app or tray).
pub async fn change_as_person(
    app: &AppState,
    person: &Person,
    target: &Target,
    request: &ChangeRequest,
) -> Result<Changed, ServiceError> {
    apply(
        app,
        &person.actor(),
        ActorRef::from(person),
        target,
        request,
        None,
    )
    .await
}

/// Change settings as any principal (the tool layer's path). An agent needs
/// the `prepare` scope and the printer in its allow-list, and may write only
/// `agent_bounded` fields within their bounds (`save_calibration`); anything
/// else is refused with `settings_change_refused` and nothing changes.
pub async fn change(
    app: &AppState,
    principal: &Principal,
    target: &Target,
    request: &ChangeRequest,
) -> Result<Changed, ServiceError> {
    if let Principal::Agent(agent) = principal {
        let allowed = agent.has_scope(refab_config::GrantScope::Prepare)
            && match target {
                Target::Printer(p) => agent.allows_printer(p),
                _ => true,
            };
        if !allowed {
            let err = ServiceError::Forbidden {
                code: "scope_missing",
                message: "the agent grant does not allow this".into(),
            };
            activity::record_alone(
                &app.db,
                Entry::new(
                    ActorRef::from(principal),
                    "settings.change_refused",
                    Outcome::Refused,
                )
                .subject(target.subject())
                .detail(err.detail()),
            )
            .await?;
            return Err(err);
        }
    }
    apply(
        app,
        &principal.actor(),
        ActorRef::from(principal),
        target,
        request,
        None,
    )
    .await
}

/// Revert a layer to an earlier version, as a person. The revert is a new
/// change through the same rules; it never restores a standing bed-clear
/// acknowledgment (configuration spec, "Versions and revert").
pub async fn revert(
    app: &AppState,
    person: &Person,
    target: &Target,
    to_version: i64,
    base_version: Option<i64>,
) -> Result<Changed, ServiceError> {
    let mut tx = app.db.read().await?;
    ensure_target_exists(&mut tx, target).await?;
    let old: Option<(String,)> = sqlx::query_as(
        "SELECT settings FROM settings_versions WHERE scope = ? AND scope_id = ? AND version = ?",
    )
    .bind(target.scope_name())
    .bind(target.scope_id())
    .bind(to_version)
    .fetch_optional(&mut *tx)
    .await?;
    let old = match old {
        Some((text,)) => parse_object(&text),
        None if to_version == 0 => Map::new(),
        None => return Err(ServiceError::NotFound("settings version")),
    };
    let current = load_layer(&mut tx, target)
        .await?
        .map(|s| s.settings)
        .unwrap_or_default();
    tx.rollback().await?;
    let mut request = ChangeRequest {
        base_version,
        ..ChangeRequest::default()
    };
    for (k, v) in &old {
        if current.get(k) != Some(v) {
            request.set.insert(k.clone(), v.clone());
        }
    }
    for k in current.keys() {
        if !old.contains_key(k) {
            request.unset.push(k.clone());
        }
    }
    apply(
        app,
        &person.actor(),
        ActorRef::from(person),
        target,
        &request,
        Some(to_version),
    )
    .await
}

/// How far the time a client sends with an acknowledgment may be from the
/// server's clock, s. The stored time is always the server's.
pub const ACK_CLOCK_SKEW_S: i64 = 60;

/// Fill in a person's standing bed-clear acknowledgment (jobs-api spec,
/// "Auto-approve (M2)"): the client sends `true` or `{user?, printer?, at?}`;
/// the server stores the person from the credential, this printer and its
/// own clock. A value that names another person or printer, a time more
/// than [`ACK_CLOCK_SKEW_S`] from now, or any other key is refused. Only a
/// person's change to a printer is filled; anything else is left for
/// refab-config's rules, which refuse it.
fn fill_ack(
    actor: &Actor,
    target: &Target,
    now: Timestamp,
    writes: &mut [Write],
) -> Result<(), Refusal> {
    let (Actor::User(user), Target::Printer(printer)) = (actor, target) else {
        return Ok(());
    };
    let mismatch = |why| {
        Err(Refusal::new(
            BED_CLEAR_ACK_KEY,
            RefusalReason::AckMismatch(why),
        ))
    };
    for w in writes.iter_mut().filter(|w| w.key == BED_CLEAR_ACK_KEY) {
        let given = match &w.value {
            Some(Value::Bool(true)) => Map::new(),
            Some(Value::Object(m)) => m.clone(),
            _ => continue,
        };
        for (k, v) in &given {
            match k.as_str() {
                "user" if v.as_str() == Some(user.as_str()) => {}
                "user" => {
                    return mismatch("the acknowledgment must name the user making the change");
                }
                "printer" if v.as_str() == Some(printer.as_str()) => {}
                "printer" => return mismatch("the acknowledgment must name this printer"),
                "at" => {
                    let at: Option<Timestamp> = serde_json::from_value(v.clone()).ok();
                    if !at.is_some_and(|at| {
                        (at.unix_seconds() - now.unix_seconds()).abs() <= ACK_CLOCK_SKEW_S
                    }) {
                        return mismatch("the acknowledgment must carry the time of the change");
                    }
                }
                _ => return mismatch("the acknowledgment holds only user, printer and at"),
            }
        }
        w.value = Some(json!({"user": user, "printer": printer, "at": now}));
    }
    Ok(())
}

/// The `actor_kind` stored with a version.
fn version_actor_kind(actor: &Actor) -> Result<&'static str, ServiceError> {
    match actor {
        Actor::User(_) => Ok("person"),
        Actor::Agent(_) => Ok("agent"),
        Actor::Detection => Ok("detection"),
        Actor::System => Ok("system"),
        Actor::LocalTray => Err(ServiceError::Forbidden {
            code: "settings_change_refused",
            message: "bridge-local settings are set only in the tray".into(),
        }),
    }
}

async fn apply(
    app: &AppState,
    actor: &Actor,
    who: ActorRef,
    target: &Target,
    request: &ChangeRequest,
    reverts: Option<i64>,
) -> Result<Changed, ServiceError> {
    let actor_kind = version_actor_kind(actor)?;
    let subject = target.subject();
    let action = if reverts.is_some() {
        "settings.reverted"
    } else {
        "settings.changed"
    };

    let mut tx = app.db.write().await?;
    ensure_layer(&mut tx, target).await?;
    let current = load_layer(&mut tx, target)
        .await?
        .ok_or_else(|| ServiceError::internal("layer row vanished"))?;

    if let Some(base) = request.base_version
        && base != current.version
    {
        tx.rollback().await?;
        let err = ServiceError::Conflict {
            code: "version_conflict",
            message: format!("the layer is at version {}, not {base}", current.version),
        };
        return Err(refused(app, &who, &subject, err).await);
    }
    let mut writes = request.writes();
    if writes.is_empty() {
        tx.rollback().await?;
        return Err(ServiceError::BadRequest("the change is empty".into()));
    }

    let now = app.clock.now();
    // A revert never restores an acknowledgment: it is not filled in, so
    // refab-config refuses an old one.
    if reverts.is_none()
        && let Err(refusal) = fill_ack(actor, target, now, &mut writes)
    {
        tx.rollback().await?;
        return Err(refused(app, &who, &subject, ServiceError::Refused(refusal)).await);
    }
    let stack = stack_for(&mut tx, target).await?;
    let applied = match apply_change(&stack, target.scope(), actor, now, &writes) {
        Ok(a) => a,
        Err(refusal) => {
            tx.rollback().await?;
            return Err(refused(app, &who, &subject, ServiceError::Refused(refusal)).await);
        }
    };

    let version = current.version + 1;
    let layer = Value::Object(applied.layer.to_map());
    let writes = writes_json(&applied.writes);
    sqlx::query(
        "UPDATE settings_layers SET settings = ?, version = ?, updated_at = ?
         WHERE scope = ? AND scope_id = ?",
    )
    .bind(layer.to_string())
    .bind(version)
    .bind(ts(now))
    .bind(target.scope_name())
    .bind(target.scope_id())
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO settings_versions (scope, scope_id, version, settings, writes,
                                        actor_kind, actor_id, reverts_version, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(target.scope_name())
    .bind(target.scope_id())
    .bind(version)
    .bind(layer.to_string())
    .bind(writes.to_string())
    .bind(actor_kind)
    .bind(who.id.as_deref())
    .bind(reverts)
    .bind(ts(now))
    .execute(&mut *tx)
    .await?;
    let keys: Vec<&str> = applied.writes.iter().map(|w| w.key.as_str()).collect();
    let connection_changed = keys.iter().any(|k| k.starts_with("connection."));
    let mut entry = Entry::new(who, action, Outcome::Ok)
        .subject(subject)
        .detail(json!({"version": version, "keys": keys, "reverts_version": reverts}));
    if let Target::Printer(p) = target {
        entry = entry.printer(p);
    }
    activity::record(&mut tx, entry).await?;

    let syncs = bump_and_build_syncs(&mut tx, target).await?;
    let settings = get(&mut tx, target).await?;
    tx.commit().await?;
    send_syncs(app, syncs).await;
    // A change of the printer's connection ends auto-approve on it
    // (safety-policy.md, "What ends it").
    if connection_changed && let Target::Printer(p) = target {
        crate::jobs::auto_approve::end(app, p, crate::jobs::EndReason::ConnectionChanged).await?;
    }
    Ok(Changed {
        version,
        writes,
        settings,
    })
}

/// Log a refused change in its own transaction and hand the error back.
async fn refused(app: &AppState, who: &ActorRef, subject: &str, err: ServiceError) -> ServiceError {
    let entry = Entry::new(who.clone(), "settings.change_refused", Outcome::Refused)
        .subject(subject)
        .detail(err.detail());
    match activity::record_alone(&app.db, entry).await {
        Ok(()) => err,
        Err(e) => ServiceError::Sql(e),
    }
}

/// The bridges a change to `target` reaches.
async fn affected_devices(tx: &mut Tx, target: &Target) -> Result<Vec<DeviceId>, ServiceError> {
    match target {
        Target::Install => {
            let rows: Vec<(String,)> = sqlx::query_as(
                "SELECT device_id FROM devices WHERE revoked_at IS NULL ORDER BY device_id",
            )
            .fetch_all(&mut **tx)
            .await?;
            rows.into_iter()
                .map(|(d,)| DeviceId::parse(&d).map_err(ServiceError::internal))
                .collect()
        }
        Target::Bridge(d) => Ok(vec![d.clone()]),
        Target::Printer(p) => Ok(vec![printer_device(tx, p).await?]),
    }
}

/// Bump the config version of every bridge `target` reaches and build its
/// `config.sync`.
pub async fn bump_and_build_syncs(
    tx: &mut Tx,
    target: &Target,
) -> Result<Vec<(DeviceId, ConfigSync)>, ServiceError> {
    let mut out = Vec::new();
    for device in affected_devices(tx, target).await? {
        sqlx::query("UPDATE devices SET config_version = config_version + 1 WHERE device_id = ?")
            .bind(device.as_str())
            .execute(&mut **tx)
            .await?;
        let sync = build_sync(tx, &device).await?;
        out.push((device, sync));
    }
    Ok(out)
}

/// The resolved settings of a bridge and its printers, as `config.sync`
/// (the Device Hub also sends this on connect). Never holds a `local` field
/// or a secret.
pub async fn build_sync(tx: &mut Tx, device: &DeviceId) -> Result<ConfigSync, ServiceError> {
    let row: Option<(i64,)> =
        sqlx::query_as("SELECT config_version FROM devices WHERE device_id = ?")
            .bind(device.as_str())
            .fetch_optional(&mut **tx)
            .await?;
    let (version,) = row.ok_or(ServiceError::NotFound("bridge"))?;
    let bridge = stack_for(tx, &Target::Bridge(device.clone()))
        .await?
        .resolve()
        .bridge()
        .map_err(|v| {
            ServiceError::Internal(format!("bridge settings break {} rule(s)", v.len()))
        })?;
    let printers: Vec<(String,)> = sqlx::query_as(
        "SELECT printer_id FROM printers WHERE device_id = ? AND removed_at IS NULL ORDER BY printer_id",
    )
    .bind(device.as_str())
    .fetch_all(&mut **tx)
    .await?;
    let mut resolved = Vec::new();
    for (p,) in printers {
        let p = PrinterId::parse(&p).map_err(ServiceError::internal)?;
        let view = stack_for(tx, &Target::Printer(p.clone()))
            .await?
            .resolve()
            .printer()
            .map_err(|v| {
                ServiceError::Internal(format!("printer settings break {} rule(s)", v.len()))
            })?;
        resolved.push((p, view));
    }
    Ok(config_sync(version.max(0) as u64, &bridge, &resolved))
}

/// Hand each `config.sync` to the Device Hub. A bridge that is offline gets
/// the full sync when it connects, so a failure here is only logged.
pub async fn send_syncs(app: &AppState, syncs: Vec<(DeviceId, ConfigSync)>) {
    for (device, sync) in syncs {
        let version = sync.config_version;
        if let Err(e) = app
            .relay
            .send(&device, None, CommandBody::ConfigSync(sync))
            .await
        {
            tracing::info!(device = %device, config_version = version, error = %e, "config.sync not sent now; the bridge gets it on connect");
        }
    }
}
