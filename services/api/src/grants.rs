//! Agent grants (ADR-0028) and the install's one agent access level
//! (ADR-0059). A grant is an agent's identity only: the Refab Assistant's,
//! created at install, and one per outside agent on the PC, created by a
//! person in the tray. What every agent may do is the access level,
//! `agents.access` (`limited` or `full`), which only a person changes
//! ([`set_access`]). Every grant field is user-owned, so only a person may
//! create or change a grant (`AgentGrant::change` checks each field). An
//! agent's token (issued by M1-16's `auth`) names its grant; a revoked
//! grant stops working at once because each request loads it, and a change
//! of the level counts on the next call for the same reason.

use refab_config::{AgentAccess, AgentGrant, GrantScope};
use refab_protocol::AgentId;
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::db::{Db, Tx};
use crate::error::ServiceError;
use crate::ids;
use crate::principal::{AgentKind, AgentPrincipal, Person};

fn kind_name(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Assistant => "assistant",
        AgentKind::Mcp => "mcp",
    }
}

/// Store a new grant.
pub async fn insert(tx: &mut Tx, grant: &AgentGrant, kind: AgentKind) -> Result<(), ServiceError> {
    sqlx::query(
        "INSERT INTO agent_grants (agent_id, kind, name, revoked, suspended, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, unixepoch(), unixepoch())",
    )
    .bind(grant.agent_id.as_str())
    .bind(kind_name(kind))
    .bind(&grant.name)
    .bind(grant.revoked)
    .bind(grant.suspended)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// --- The access level (ADR-0059) ---------------------------------------------

/// The install's agent access level.
pub async fn access(tx: &mut Tx) -> Result<AgentAccess, ServiceError> {
    let row: Option<(String,)> = sqlx::query_as("SELECT level FROM agent_access WHERE id = 1")
        .fetch_optional(&mut **tx)
        .await?;
    // No row cannot happen after migration 0017; the default is Full.
    Ok(row
        .and_then(|(l,)| AgentAccess::parse(&l))
        .unwrap_or_default())
}

/// [`access`] in a read transaction of its own.
pub async fn access_now(db: &Db) -> Result<AgentAccess, ServiceError> {
    let mut tx = db.read().await?;
    let level = access(&mut tx).await?;
    tx.rollback().await?;
    Ok(level)
}

/// Set the access level (human-only: the HTTP route takes a [`Person`], and
/// `AgentAccess::change` refuses any other actor). A change is logged as
/// `agents.access_changed` with `{from, to}`; the same level again changes
/// and logs nothing. Returns the level now.
pub async fn set_access(
    db: &Db,
    person: &Person,
    to: AgentAccess,
) -> Result<AgentAccess, ServiceError> {
    let to = AgentAccess::change(to, &person.actor()).map_err(ServiceError::Refused)?;
    let mut tx = db.write().await?;
    let from = access(&mut tx).await?;
    if from == to {
        tx.rollback().await?;
        return Ok(to);
    }
    sqlx::query("UPDATE agent_access SET level = ?, changed_at = unixepoch() WHERE id = 1")
        .bind(to.name())
        .execute(&mut *tx)
        .await?;
    activity::record(
        &mut tx,
        Entry::new(ActorRef::from(person), "agents.access_changed", Outcome::Ok)
            .subject(refab_config::ACCESS_KEY)
            .detail(json!({"from": from.name(), "to": to.name()})),
    )
    .await?;
    tx.commit().await?;
    Ok(to)
}

// --- Grants -------------------------------------------------------------------

/// A grant as stored, with the install's access level it was loaded under.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GrantRecord {
    /// The grant.
    #[serde(flatten)]
    pub grant: AgentGrant,
    /// `assistant` or `mcp`.
    pub kind: &'static str,
    /// The agent's latest tool call (unix seconds), filled by [`list`];
    /// `null` when it never called one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used_at: Option<Option<refab_protocol::Timestamp>>,
    /// The install's access level when this record was loaded (not a grant
    /// field, never shown with the grant).
    #[serde(skip)]
    pub access: AgentAccess,
}

impl GrantRecord {
    /// The kind as an enum.
    pub fn agent_kind(&self) -> AgentKind {
        if self.kind == "assistant" {
            AgentKind::Assistant
        } else {
            AgentKind::Mcp
        }
    }

    /// The scopes in effect: the access level's, none if revoked, `view`
    /// only if suspended.
    pub fn effective_scopes(&self) -> Vec<GrantScope> {
        self.grant.effective_scopes(self.access)
    }

    /// The principal of an agent acting under this grant, with its
    /// effective scopes.
    pub fn principal(&self) -> AgentPrincipal {
        AgentPrincipal::new(
            self.grant.agent_id.clone(),
            self.agent_kind(),
            self.effective_scopes(),
        )
    }

    /// Does the grant hold `view` at least? A revoked grant holds nothing.
    pub fn usable(&self) -> bool {
        self.effective_scopes().contains(&GrantScope::View)
    }
}

type GrantRow = (String, String, String, bool, bool, String);

macro_rules! grant_select {
    ($rest:literal) => {
        concat!(
            "SELECT g.agent_id, g.kind, g.name, g.revoked, g.suspended, a.level
             FROM agent_grants g CROSS JOIN agent_access a ON a.id = 1 ",
            $rest
        )
    };
}

fn from_row(row: GrantRow) -> Result<GrantRecord, ServiceError> {
    let (agent_id, kind, name, revoked, suspended, level) = row;
    let grant = AgentGrant {
        agent_id: AgentId::parse(&agent_id).map_err(ServiceError::internal)?,
        name,
        revoked,
        suspended,
    };
    Ok(GrantRecord {
        grant,
        kind: if kind == "assistant" {
            "assistant"
        } else {
            "mcp"
        },
        last_used_at: None,
        access: AgentAccess::parse(&level).unwrap_or_default(),
    })
}

/// Every grant, oldest first, each with `last_used_at`.
pub async fn list(tx: &mut Tx) -> Result<Vec<GrantRecord>, ServiceError> {
    let rows: Vec<GrantRow> = sqlx::query_as(grant_select!("ORDER BY g.created_at, g.agent_id"))
        .fetch_all(&mut **tx)
        .await?;
    let mut records = Vec::with_capacity(rows.len());
    for row in rows {
        let mut r = from_row(row)?;
        let (last,): (Option<i64>,) = sqlx::query_as(
            "SELECT MAX(at) FROM activity
             WHERE actor_kind = 'agent' AND actor_id = ? AND action = 'tool.called'",
        )
        .bind(r.grant.agent_id.as_str())
        .fetch_one(&mut **tx)
        .await?;
        r.last_used_at = Some(last.map(crate::db::from_epoch));
        records.push(r);
    }
    Ok(records)
}

/// One grant.
pub async fn get(tx: &mut Tx, agent: &AgentId) -> Result<Option<GrantRecord>, ServiceError> {
    let row: Option<GrantRow> = sqlx::query_as(grant_select!("WHERE g.agent_id = ?"))
        .bind(agent.as_str())
        .fetch_optional(&mut **tx)
        .await?;
    row.map(from_row).transpose()
}

/// A new grant for an outside agent, as a person asks in the tray: a name.
/// `scopes` and `printers` from an older app are accepted and ignored
/// (ADR-0059).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewGrant {
    /// Display name, e.g. "Another app".
    pub name: String,
    /// Ignored (older apps).
    #[serde(default, rename = "scopes")]
    pub _scopes: Option<IgnoredAny>,
    /// Ignored (older apps).
    #[serde(default, rename = "printers")]
    pub _printers: Option<IgnoredAny>,
}

impl NewGrant {
    /// A request with only a name.
    pub fn named(name: impl Into<String>) -> Self {
        NewGrant {
            name: name.into(),
            _scopes: None,
            _printers: None,
        }
    }
}

/// A grant built from a person's request through [`AgentGrant::change`]; a
/// refusal is logged and returned.
async fn build(db: &Db, person: &Person, req: NewGrant) -> Result<AgentGrant, ServiceError> {
    let actor = person.actor();
    let grant = AgentGrant::new(ids::agent(), "agent");
    match grant.change("name", json!(req.name), &actor) {
        Ok(g) => Ok(g),
        Err(refusal) => {
            let err = ServiceError::Refused(refusal);
            activity::record_alone(
                db,
                Entry::new(
                    ActorRef::from(person),
                    "grant.create_refused",
                    Outcome::Refused,
                )
                .detail(err.detail()),
            )
            .await?;
            Err(err)
        }
    }
}

/// Create an outside agent's grant (human-only). Its token is issued by
/// the credential side (M1-16), not here.
pub async fn create(db: &Db, person: &Person, req: NewGrant) -> Result<GrantRecord, ServiceError> {
    let grant = build(db, person, req).await?;
    let mut tx = db.write().await?;
    insert(&mut tx, &grant, AgentKind::Mcp).await?;
    activity::record(
        &mut tx,
        Entry::new(ActorRef::from(person), "grant.created", Outcome::Ok)
            .subject(grant.agent_id.as_str())
            .detail(json!({"kind": "mcp"})),
    )
    .await?;
    let record = get(&mut tx, &grant.agent_id)
        .await?
        .ok_or(ServiceError::NotFound("agent grant"))?;
    tx.commit().await?;
    Ok(record)
}

// --- The install's local grant, "Claude on this PC" (ADR-0057, W-08) ---------

/// The local grant's name. Like every grant, it has the access level's
/// scopes and every printer (ADR-0059).
pub const LOCAL_NAME: &str = "Claude on this PC";

/// The local grant's ID, if there is one.
pub async fn local_id(tx: &mut Tx) -> Result<Option<AgentId>, ServiceError> {
    let row: Option<(String,)> = sqlx::query_as("SELECT agent_id FROM local_grant WHERE id = 1")
        .fetch_optional(&mut **tx)
        .await?;
    row.map(|(id,)| AgentId::parse(&id).map_err(ServiceError::internal))
        .transpose()
}

/// The local grant, unless there is none or it is revoked.
pub async fn local(tx: &mut Tx) -> Result<Option<GrantRecord>, ServiceError> {
    let Some(id) = local_id(tx).await? else {
        return Ok(None);
    };
    Ok(get(tx, &id).await?.filter(|r| !r.grant.revoked))
}

/// Create the local grant (human-only, tray only), or return the one there
/// is: `(grant, created)`. One at most: the check and the insert are in one
/// write transaction. Its token is issued by the caller.
pub async fn create_local(db: &Db, person: &Person) -> Result<(GrantRecord, bool), ServiceError> {
    let grant = build(db, person, NewGrant::named(LOCAL_NAME)).await?;
    let mut tx = db.write().await?;
    if let Some(existing) = local(&mut tx).await? {
        tx.rollback().await?;
        return Ok((existing, false));
    }
    // A revoked local grant leaves no row; be sure there is none.
    sqlx::query("DELETE FROM local_grant WHERE id = 1")
        .execute(&mut *tx)
        .await?;
    insert(&mut tx, &grant, AgentKind::Mcp).await?;
    sqlx::query("INSERT INTO local_grant (id, agent_id, created_at) VALUES (1, ?, unixepoch())")
        .bind(grant.agent_id.as_str())
        .execute(&mut *tx)
        .await?;
    activity::record(
        &mut tx,
        Entry::new(ActorRef::from(person), "grant.created", Outcome::Ok)
            .subject(grant.agent_id.as_str())
            .detail(json!({"kind": "mcp", "local": true})),
    )
    .await?;
    let record = get(&mut tx, &grant.agent_id)
        .await?
        .ok_or(ServiceError::NotFound("agent grant"))?;
    tx.commit().await?;
    Ok((record, true))
}

/// Change grant fields (human-only); each goes through
/// [`AgentGrant::change`], which ignores `scopes` and `printers` from an
/// older app.
pub async fn change(
    db: &Db,
    person: &Person,
    agent: &AgentId,
    changes: &Map<String, Value>,
) -> Result<GrantRecord, ServiceError> {
    let mut tx = db.write().await?;
    let mut record = get(&mut tx, agent)
        .await?
        .ok_or(ServiceError::NotFound("agent grant"))?;
    let actor = person.actor();
    let mut grant = record.grant.clone();
    for (key, value) in changes {
        match grant.change(key, value.clone(), &actor) {
            Ok(g) => grant = g,
            Err(refusal) => {
                tx.rollback().await?;
                let err = ServiceError::Refused(refusal);
                activity::record_alone(
                    db,
                    Entry::new(
                        ActorRef::from(person),
                        "grant.change_refused",
                        Outcome::Refused,
                    )
                    .subject(agent.as_str())
                    .detail(err.detail()),
                )
                .await?;
                return Err(err);
            }
        }
    }
    sqlx::query(
        "UPDATE agent_grants SET name = ?, revoked = ?, suspended = ?, updated_at = unixepoch()
         WHERE agent_id = ?",
    )
    .bind(&grant.name)
    .bind(grant.revoked)
    .bind(grant.suspended)
    .bind(agent.as_str())
    .execute(&mut *tx)
    .await?;
    if grant.revoked {
        // A revoked local grant is no longer the local grant.
        sqlx::query("DELETE FROM local_grant WHERE agent_id = ?")
            .bind(agent.as_str())
            .execute(&mut *tx)
            .await?;
    }
    activity::record(
        &mut tx,
        Entry::new(ActorRef::from(person), "grant.changed", Outcome::Ok)
            .subject(agent.as_str())
            .detail(json!({"fields": changes.keys().collect::<Vec<_>>()})),
    )
    .await?;
    tx.commit().await?;
    record.grant = grant;
    Ok(record)
}
