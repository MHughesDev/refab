//! Agent grants (ADR-0028): the Refab Assistant's, created at install, and
//! one per outside agent on the PC, created by a person in the tray. Every
//! grant field is user-owned, so only a person may create or change a grant
//! (`AgentGrant::change` checks each field). An agent's token (issued by
//! M1-16's `auth`) names its grant; a revoked grant stops working at once
//! because each request loads it.

use refab_config::{AgentGrant, GrantScope};
use refab_protocol::{AgentId, PrinterId};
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

fn json_text<T: Serialize>(v: &T) -> Result<String, ServiceError> {
    serde_json::to_string(v).map_err(ServiceError::internal)
}

/// Store a new grant.
pub async fn insert(tx: &mut Tx, grant: &AgentGrant, kind: AgentKind) -> Result<(), ServiceError> {
    sqlx::query(
        "INSERT INTO agent_grants (agent_id, kind, name, scopes, printers, monthly_credit_cap,
                                   revoked, suspended, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, unixepoch(), unixepoch())",
    )
    .bind(grant.agent_id.as_str())
    .bind(kind_name(kind))
    .bind(&grant.name)
    .bind(json_text(&grant.scopes)?)
    .bind(grant.printers.as_ref().map(json_text).transpose()?)
    .bind(grant.monthly_credit_cap.map(i64::from))
    .bind(grant.revoked)
    .bind(grant.suspended)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// A grant as stored.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GrantRecord {
    /// The grant.
    #[serde(flatten)]
    pub grant: AgentGrant,
    /// `assistant` or `mcp`.
    pub kind: &'static str,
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

    /// The principal of an agent acting under this grant: its effective
    /// scopes (none if revoked, `view` only if suspended).
    pub fn principal(&self) -> AgentPrincipal {
        AgentPrincipal::new(
            self.grant.agent_id.clone(),
            self.agent_kind(),
            self.grant.effective_scopes(),
            self.grant.printers.clone(),
        )
    }

    /// Does the grant hold `view` at least? A revoked grant holds nothing.
    pub fn usable(&self) -> bool {
        self.grant.effective_scopes().contains(&GrantScope::View)
    }
}

type GrantRow = (
    String,
    String,
    String,
    String,
    Option<String>,
    Option<i64>,
    bool,
    bool,
);

macro_rules! grant_select {
    ($rest:literal) => {
        concat!(
            "SELECT agent_id, kind, name, scopes, printers, monthly_credit_cap, revoked, suspended FROM agent_grants ",
            $rest
        )
    };
}

fn from_row(row: GrantRow) -> Result<GrantRecord, ServiceError> {
    let (agent_id, kind, name, scopes, printers, cap, revoked, suspended) = row;
    let grant = AgentGrant {
        agent_id: AgentId::parse(&agent_id).map_err(ServiceError::internal)?,
        name,
        scopes: serde_json::from_str(&scopes).map_err(ServiceError::internal)?,
        printers: printers
            .map(|p| serde_json::from_str::<Vec<PrinterId>>(&p))
            .transpose()
            .map_err(ServiceError::internal)?,
        monthly_credit_cap: cap.map(|c| c.clamp(0, i64::from(u32::MAX)) as u32),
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
    })
}

/// Every grant, oldest first.
pub async fn list(tx: &mut Tx) -> Result<Vec<GrantRecord>, ServiceError> {
    let rows: Vec<GrantRow> = sqlx::query_as(grant_select!("ORDER BY created_at, agent_id"))
        .fetch_all(&mut **tx)
        .await?;
    rows.into_iter().map(from_row).collect()
}

/// One grant.
pub async fn get(tx: &mut Tx, agent: &AgentId) -> Result<Option<GrantRecord>, ServiceError> {
    let row: Option<GrantRow> = sqlx::query_as(grant_select!("WHERE agent_id = ?"))
        .bind(agent.as_str())
        .fetch_optional(&mut **tx)
        .await?;
    row.map(from_row).transpose()
}

/// A new grant for an outside agent, as a person asks in the tray.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewGrant {
    /// Display name, e.g. "Claude Desktop".
    pub name: String,
    /// Scopes.
    pub scopes: Vec<GrantScope>,
    /// Printer allow-list; none means every printer.
    #[serde(default)]
    pub printers: Option<Vec<PrinterId>>,
}

/// Create an outside agent's grant (human-only). Its token is issued by
/// the credential side (M1-16), not here.
pub async fn create(db: &Db, person: &Person, req: NewGrant) -> Result<GrantRecord, ServiceError> {
    let actor = person.actor();
    let mut grant = AgentGrant {
        agent_id: ids::agent(),
        name: "agent".into(),
        scopes: Vec::new(),
        printers: None,
        monthly_credit_cap: None,
        revoked: false,
        suspended: false,
    };
    let fields = [
        ("name", json!(req.name)),
        ("scopes", json!(req.scopes)),
        ("printers", json!(req.printers)),
    ];
    for (key, value) in fields {
        grant = match grant.change(key, value, &actor) {
            Ok(g) => g,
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
                return Err(err);
            }
        };
    }
    let mut tx = db.write().await?;
    insert(&mut tx, &grant, AgentKind::Mcp).await?;
    activity::record(
        &mut tx,
        Entry::new(ActorRef::from(person), "grant.created", Outcome::Ok)
            .subject(grant.agent_id.as_str())
            .detail(json!({"kind": "mcp", "scopes": grant.scopes})),
    )
    .await?;
    tx.commit().await?;
    Ok(GrantRecord { grant, kind: "mcp" })
}

/// Change grant fields (human-only); each goes through
/// [`AgentGrant::change`].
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
        "UPDATE agent_grants SET name = ?, scopes = ?, printers = ?, monthly_credit_cap = ?,
                revoked = ?, suspended = ?, updated_at = unixepoch()
         WHERE agent_id = ?",
    )
    .bind(&grant.name)
    .bind(json_text(&grant.scopes)?)
    .bind(grant.printers.as_ref().map(json_text).transpose()?)
    .bind(grant.monthly_credit_cap.map(i64::from))
    .bind(grant.revoked)
    .bind(grant.suspended)
    .bind(agent.as_str())
    .execute(&mut *tx)
    .await?;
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
