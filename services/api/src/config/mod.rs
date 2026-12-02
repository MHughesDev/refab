//! Settings: layers, ownership, versions and sync (configuration spec,
//! ADR-0010). The rules live in `refab-config`; this module stores layers,
//! runs every change through [`refab_config::apply_change`], keeps each
//! accepted change as a version with its actor, reverts, and sends each
//! affected bridge its resolved settings as `config.sync`.
//!
//! v0 keeps three layers in the cloud: account, bridge and printer. The
//! location layer is not used yet (no location exists in M1) and the job
//! layer belongs to print jobs (M1-10).

use refab_config::sync::config_sync;
use refab_config::{Actor, Layer, LayerStack, Scope, View, Write, apply_change};
use refab_protocol::commands::ConfigSync;
use refab_protocol::{AccountId, CommandBody, DeviceId, PrinterId};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::auth::{HumanUser, Principal};
use crate::db::Tx;
use crate::error::ServiceError;
use crate::state::AppState;

/// The layer a change or read is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// The account layer.
    Account,
    /// A bridge's layer.
    Bridge(DeviceId),
    /// A printer's layer.
    Printer(PrinterId),
}

impl Target {
    /// Parse the `{scope}/{id}` of a settings URL.
    pub fn parse(scope: &str, id: &str, account: &AccountId) -> Result<Self, ServiceError> {
        let bad = || ServiceError::BadRequest(format!("unknown settings scope {scope}/{id}"));
        match scope {
            "account" if id == account.as_str() => Ok(Target::Account),
            "account" => Err(ServiceError::NotFound("account")),
            "bridge" => DeviceId::parse(id).map(Target::Bridge).map_err(|_| bad()),
            "printer" => PrinterId::parse(id).map(Target::Printer).map_err(|_| bad()),
            _ => Err(bad()),
        }
    }

    /// The `refab-config` scope.
    pub fn scope(&self) -> Scope {
        match self {
            Target::Account => Scope::Account,
            Target::Bridge(_) => Scope::Bridge,
            Target::Printer(_) => Scope::Printer,
        }
    }

    /// The scope's name as stored.
    pub fn scope_name(&self) -> &'static str {
        match self {
            Target::Account => "account",
            Target::Bridge(_) => "bridge",
            Target::Printer(_) => "printer",
        }
    }

    /// The ID of the object the layer belongs to.
    pub fn scope_id(&self, account: &AccountId) -> String {
        match self {
            Target::Account => account.to_string(),
            Target::Bridge(d) => d.to_string(),
            Target::Printer(p) => p.to_string(),
        }
    }

    fn view(&self) -> View {
        match self {
            Target::Account => View::Account,
            Target::Bridge(_) => View::Bridge,
            Target::Printer(_) => View::Printer,
        }
    }
}

/// The page where a person changes these settings (for refusals given to an
/// agent: `settings_change_refused` comes with a link the user can open).
pub fn settings_url(web_url: &str, account: &AccountId, target: &Target) -> String {
    format!(
        "{}/settings/{}/{}",
        web_url.trim_end_matches('/'),
        target.scope_name(),
        target.scope_id(account)
    )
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
    /// `account`, `bridge` or `printer`.
    pub scope: &'static str,
    /// The account, device or printer.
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
    /// (read-only; `allow_auto_approve`).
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
    /// `user`, `agent`, `detection` or `system`.
    pub actor_kind: String,
    /// The user or agent grant.
    pub actor_id: Option<String>,
    /// The version this change reverted to, if it was a revert.
    pub reverts_version: Option<i64>,
    /// When, Unix seconds.
    pub at: i64,
}

struct StoredLayer {
    settings: Map<String, Value>,
    version: i64,
}

async fn load_layer(
    tx: &mut Tx,
    scope: &str,
    scope_id: &str,
    lock: bool,
) -> Result<Option<StoredLayer>, ServiceError> {
    let sql = if lock {
        "SELECT settings, version FROM settings_layers WHERE scope = $1 AND scope_id = $2 FOR UPDATE"
    } else {
        "SELECT settings, version FROM settings_layers WHERE scope = $1 AND scope_id = $2"
    };
    let row: Option<(Value, i64)> = sqlx::query_as(sql)
        .bind(scope)
        .bind(scope_id)
        .fetch_optional(&mut **tx)
        .await?;
    Ok(row.map(|(settings, version)| StoredLayer {
        settings: match settings {
            Value::Object(m) => m,
            _ => Map::new(),
        },
        version,
    }))
}

/// Make sure the layer row exists (a bridge or printer layer is created on
/// first use) and that its object belongs to this account.
async fn ensure_layer(
    tx: &mut Tx,
    account: &AccountId,
    target: &Target,
) -> Result<(), ServiceError> {
    match target {
        Target::Account => {}
        Target::Bridge(d) => {
            let exists: Option<(String,)> = sqlx::query_as(
                "SELECT device_id FROM devices WHERE device_id = $1 AND revoked_at IS NULL",
            )
            .bind(d.as_str())
            .fetch_optional(&mut **tx)
            .await?;
            exists.ok_or(ServiceError::NotFound("bridge"))?;
        }
        Target::Printer(p) => {
            printer_device(tx, p).await?;
        }
    }
    sqlx::query(
        "INSERT INTO settings_layers (account_id, scope, scope_id) VALUES ($1, $2, $3)
         ON CONFLICT (scope, scope_id) DO NOTHING",
    )
    .bind(account.as_str())
    .bind(target.scope_name())
    .bind(target.scope_id(account))
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The bridge a printer is on.
pub async fn printer_device(tx: &mut Tx, printer: &PrinterId) -> Result<DeviceId, ServiceError> {
    let row: Option<(String,)> = sqlx::query_as(
        "SELECT device_id FROM printers WHERE printer_id = $1 AND removed_at IS NULL",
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

/// The layer stack that applies to `target`: account; account and bridge; or
/// account, bridge and printer.
async fn stack_for(
    tx: &mut Tx,
    account: &AccountId,
    target: &Target,
) -> Result<LayerStack, ServiceError> {
    let account_layer = to_layer(
        Scope::Account,
        None,
        load_layer(tx, "account", account.as_str(), false).await?,
    )?;
    let mut layers = vec![account_layer];
    let device = match target {
        Target::Account => None,
        Target::Bridge(d) => Some(d.clone()),
        Target::Printer(p) => Some(printer_device(tx, p).await?),
    };
    if let Some(d) = device {
        layers.push(to_layer(
            Scope::Bridge,
            None,
            load_layer(tx, "bridge", d.as_str(), false).await?,
        )?);
    }
    if let Target::Printer(p) = target {
        layers.push(to_layer(
            Scope::Printer,
            Some(p.clone()),
            load_layer(tx, "printer", p.as_str(), false).await?,
        )?);
    }
    LayerStack::new(layers).map_err(ServiceError::internal)
}

/// Read a layer and its resolved view.
pub async fn get(
    tx: &mut Tx,
    account: &AccountId,
    target: &Target,
) -> Result<SettingsDoc, ServiceError> {
    ensure_target_exists(tx, target).await?;
    let stored = load_layer(tx, target.scope_name(), &target.scope_id(account), false).await?;
    let version = stored.as_ref().map_or(0, |s| s.version);
    let layer = stored.map(|s| s.settings).unwrap_or_default();
    let stack = stack_for(tx, account, target).await?;
    let resolved = stack.resolve();
    let violations = match target {
        Target::Account => resolved.account().err(),
        Target::Bridge(_) => resolved.bridge().err(),
        Target::Printer(_) => resolved.printer().err(),
    }
    .unwrap_or_default()
    .iter()
    .map(ToString::to_string)
    .collect();
    let local = match target {
        Target::Printer(p) => {
            let row: Option<(Value,)> =
                sqlx::query_as("SELECT local_settings FROM printer_shadow WHERE printer_id = $1")
                    .bind(p.as_str())
                    .fetch_optional(&mut **tx)
                    .await?;
            Some(row.map_or(json!({"allow_auto_approve": false}), |(v,)| v))
        }
        _ => None,
    };
    Ok(SettingsDoc {
        scope: target.scope_name(),
        id: target.scope_id(account),
        version,
        layer,
        resolved: resolved.view_json(target.view()),
        violations,
        local,
    })
}

async fn ensure_target_exists(tx: &mut Tx, target: &Target) -> Result<(), ServiceError> {
    match target {
        Target::Account => Ok(()),
        Target::Bridge(d) => {
            let row: Option<(String,)> =
                sqlx::query_as("SELECT device_id FROM devices WHERE device_id = $1")
                    .bind(d.as_str())
                    .fetch_optional(&mut **tx)
                    .await?;
            row.map(|_| ()).ok_or(ServiceError::NotFound("bridge"))
        }
        Target::Printer(p) => printer_device(tx, p).await.map(|_| ()),
    }
}

/// The versions of a layer, newest first.
pub async fn versions(
    tx: &mut Tx,
    account: &AccountId,
    target: &Target,
) -> Result<Vec<VersionRecord>, ServiceError> {
    type Row = (i64, Value, Value, String, Option<String>, Option<i64>, i64);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT version, settings, writes, actor_kind, actor_id, reverts_version,
                extract(epoch FROM created_at)::bigint
         FROM settings_versions WHERE scope = $1 AND scope_id = $2 ORDER BY version DESC",
    )
    .bind(target.scope_name())
    .bind(target.scope_id(account))
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(version, layer, writes, actor_kind, actor_id, reverts_version, at)| VersionRecord {
                version,
                layer,
                writes,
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

fn actor_columns(actor: &Actor) -> Result<(&'static str, Option<String>), ServiceError> {
    match actor {
        Actor::User(u) => Ok(("user", Some(u.to_string()))),
        Actor::Agent(a) => Ok(("agent", Some(a.to_string()))),
        Actor::Detection => Ok(("detection", None)),
        Actor::System => Ok(("system", None)),
        Actor::LocalTray => Err(ServiceError::Forbidden {
            code: "settings_change_refused",
            message: "bridge-local settings are set only in the bridge tray".into(),
        }),
    }
}

fn activity_actor(actor: &Actor) -> ActorRef {
    match actor {
        Actor::User(u) => ActorRef {
            kind: "user",
            id: Some(u.to_string()),
        },
        Actor::Agent(a) => ActorRef {
            kind: "agent",
            id: Some(a.to_string()),
        },
        Actor::Detection | Actor::LocalTray => ActorRef {
            kind: "bridge",
            id: None,
        },
        Actor::System => ActorRef::system(),
    }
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

/// Change settings as a person (human-only settings UI).
pub async fn change_as_user(
    app: &AppState,
    human: &HumanUser,
    target: &Target,
    request: &ChangeRequest,
) -> Result<Changed, ServiceError> {
    apply(
        app,
        human.account_id(),
        &human.actor(),
        target,
        request,
        None,
    )
    .await
}

/// Change settings as any principal. An agent needs the `prepare` scope and
/// the printer in its allow-list, and may write only `agent_bounded` fields
/// within their bounds (`save_calibration`); anything else is refused with
/// `settings_change_refused` and nothing changes.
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
                agent.account_id(),
                Entry::new(
                    ActorRef::from(principal),
                    "settings.change_refused",
                    Outcome::Refused,
                )
                .subject(format!(
                    "{}:{}",
                    target.scope_name(),
                    target.scope_id(agent.account_id())
                ))
                .detail(err.detail()),
            )
            .await?;
            return Err(err);
        }
    }
    apply(
        app,
        principal.account_id(),
        &principal.actor(),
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
    human: &HumanUser,
    target: &Target,
    to_version: i64,
    base_version: Option<i64>,
) -> Result<Changed, ServiceError> {
    let account = human.account_id();
    let mut tx = app.db.tenant(account).await?;
    ensure_target_exists(&mut tx, target).await?;
    let old: Option<(Value,)> = sqlx::query_as(
        "SELECT settings FROM settings_versions WHERE scope = $1 AND scope_id = $2 AND version = $3",
    )
    .bind(target.scope_name())
    .bind(target.scope_id(account))
    .bind(to_version)
    .fetch_optional(&mut *tx)
    .await?;
    let old = match old {
        Some((Value::Object(m),)) => m,
        Some(_) => return Err(ServiceError::internal("stored version is not an object")),
        None if to_version == 0 => Map::new(),
        None => return Err(ServiceError::NotFound("settings version")),
    };
    let current = load_layer(
        &mut tx,
        target.scope_name(),
        &target.scope_id(account),
        false,
    )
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
        account,
        &human.actor(),
        target,
        &request,
        Some(to_version),
    )
    .await
}

async fn apply(
    app: &AppState,
    account: &AccountId,
    actor: &Actor,
    target: &Target,
    request: &ChangeRequest,
    reverts: Option<i64>,
) -> Result<Changed, ServiceError> {
    let (actor_kind, actor_id) = actor_columns(actor)?;
    let who = activity_actor(actor);
    let subject = format!("{}:{}", target.scope_name(), target.scope_id(account));
    let action = if reverts.is_some() {
        "settings.reverted"
    } else {
        "settings.changed"
    };

    let mut tx = app.db.tenant(account).await?;
    ensure_layer(&mut tx, account, target).await?;
    let current = load_layer(
        &mut tx,
        target.scope_name(),
        &target.scope_id(account),
        true,
    )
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
        return Err(refused(app, account, &who, &subject, err).await);
    }
    let writes = request.writes();
    if writes.is_empty() {
        tx.rollback().await?;
        return Err(ServiceError::BadRequest("the change is empty".into()));
    }

    let stack = stack_for(&mut tx, account, target).await?;
    let applied = match apply_change(&stack, target.scope(), actor, app.clock.now(), &writes) {
        Ok(a) => a,
        Err(refusal) => {
            tx.rollback().await?;
            return Err(
                refused(app, account, &who, &subject, ServiceError::Refused(refusal)).await,
            );
        }
    };

    let version = current.version + 1;
    let layer = Value::Object(applied.layer.to_map());
    let writes = writes_json(&applied.writes);
    sqlx::query(
        "UPDATE settings_layers SET settings = $3, version = $4, updated_at = now()
         WHERE scope = $1 AND scope_id = $2",
    )
    .bind(target.scope_name())
    .bind(target.scope_id(account))
    .bind(&layer)
    .bind(version)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO settings_versions (account_id, scope, scope_id, version, settings, writes,
                                        actor_kind, actor_id, reverts_version)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(account.as_str())
    .bind(target.scope_name())
    .bind(target.scope_id(account))
    .bind(version)
    .bind(&layer)
    .bind(&writes)
    .bind(actor_kind)
    .bind(actor_id.as_deref())
    .bind(reverts)
    .execute(&mut *tx)
    .await?;
    let keys: Vec<&str> = applied.writes.iter().map(|w| w.key.as_str()).collect();
    let mut entry = Entry::new(who, action, Outcome::Ok)
        .subject(subject)
        .detail(json!({"version": version, "keys": keys, "reverts_version": reverts}));
    if let Target::Printer(p) = target {
        entry = entry.printer(p);
    }
    activity::record(&mut tx, account, entry).await?;

    let syncs = bump_and_build_syncs(&mut tx, account, target).await?;
    let settings = get(&mut tx, account, target).await?;
    tx.commit().await?;
    send_syncs(app, account, syncs).await;
    Ok(Changed {
        version,
        writes,
        settings,
    })
}

/// Log a refused change in its own transaction and hand the error back.
async fn refused(
    app: &AppState,
    account: &AccountId,
    who: &ActorRef,
    subject: &str,
    err: ServiceError,
) -> ServiceError {
    let entry = Entry::new(who.clone(), "settings.change_refused", Outcome::Refused)
        .subject(subject)
        .detail(err.detail());
    match activity::record_alone(&app.db, account, entry).await {
        Ok(()) => err,
        Err(e) => ServiceError::Sql(e),
    }
}

/// The bridges a change to `target` reaches.
async fn affected_devices(tx: &mut Tx, target: &Target) -> Result<Vec<DeviceId>, ServiceError> {
    match target {
        Target::Account => {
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
    account: &AccountId,
    target: &Target,
) -> Result<Vec<(DeviceId, ConfigSync)>, ServiceError> {
    let mut out = Vec::new();
    for device in affected_devices(tx, target).await? {
        sqlx::query("UPDATE devices SET config_version = config_version + 1 WHERE device_id = $1")
            .bind(device.as_str())
            .execute(&mut **tx)
            .await?;
        let sync = build_sync(tx, account, &device).await?;
        out.push((device, sync));
    }
    Ok(out)
}

/// The resolved settings of a bridge and its printers, as `config.sync`
/// (the Device Hub also sends this on connect). Never holds a `local` field
/// or a secret.
pub async fn build_sync(
    tx: &mut Tx,
    account: &AccountId,
    device: &DeviceId,
) -> Result<ConfigSync, ServiceError> {
    let row: Option<(i64,)> =
        sqlx::query_as("SELECT config_version FROM devices WHERE device_id = $1")
            .bind(device.as_str())
            .fetch_optional(&mut **tx)
            .await?;
    let (version,) = row.ok_or(ServiceError::NotFound("bridge"))?;
    let bridge = stack_for(tx, account, &Target::Bridge(device.clone()))
        .await?
        .resolve()
        .bridge()
        .map_err(|v| {
            ServiceError::Internal(format!("bridge settings break {} rule(s)", v.len()))
        })?;
    let printers: Vec<(String,)> = sqlx::query_as(
        "SELECT printer_id FROM printers WHERE device_id = $1 AND removed_at IS NULL ORDER BY printer_id",
    )
    .bind(device.as_str())
    .fetch_all(&mut **tx)
    .await?;
    let mut resolved = Vec::new();
    for (p,) in printers {
        let p = PrinterId::parse(&p).map_err(ServiceError::internal)?;
        let view = stack_for(tx, account, &Target::Printer(p.clone()))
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
pub async fn send_syncs(app: &AppState, account: &AccountId, syncs: Vec<(DeviceId, ConfigSync)>) {
    for (device, sync) in syncs {
        let version = sync.config_version;
        if let Err(e) = app
            .relay
            .send(account, &device, None, CommandBody::ConfigSync(sync))
            .await
        {
            tracing::info!(device = %device, config_version = version, error = %e, "config.sync not sent now; the bridge gets it on connect");
        }
    }
}
