//! Accounts, users and agent grants (configuration spec, "Agent grants";
//! ADR-0008, ADR-0021).
//!
//! The first sign-in of a person creates their account, their user, the
//! account's settings layer and the Refab Assistant's grant with the default
//! scopes. Grants are changed only by a person ([`change_grant`] takes a
//! [`HumanUser`]); no agent creates, widens or restores one.

use refab_config::{AgentGrant, GrantScope};
use refab_protocol::{AccountId, AgentId, PrinterId, UserId};
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::auth::{ASSISTANT_CLIENT_ID, AgentKind, AgentPrincipal, HumanUser};
use crate::db::{Db, Tx};
use crate::error::ServiceError;
use crate::ids;

/// The result of a sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignIn {
    /// The account.
    pub account: AccountId,
    /// The user.
    pub user: UserId,
    /// True when this sign-in created the account.
    pub created: bool,
}

/// The account and user of an identity, if it has signed in before.
pub async fn identify(
    db: &Db,
    issuer: &str,
    subject: &str,
) -> Result<Option<(AccountId, UserId)>, ServiceError> {
    let mut tx = db.untenanted().await?;
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT account_id, user_id FROM refab_identify($1, $2)")
            .bind(issuer)
            .bind(subject)
            .fetch_optional(&mut *tx)
            .await?;
    tx.rollback().await?;
    row.map(|(a, u)| {
        Ok((
            AccountId::parse(&a).map_err(ServiceError::internal)?,
            UserId::parse(&u).map_err(ServiceError::internal)?,
        ))
    })
    .transpose()
}

/// Sign a person in: find their account, or create it on first sign-in.
pub async fn sign_in(
    db: &Db,
    issuer: &str,
    subject: &str,
    email: Option<&str>,
) -> Result<SignIn, ServiceError> {
    if let Some((account, user)) = identify(db, issuer, subject).await? {
        return Ok(SignIn {
            account,
            user,
            created: false,
        });
    }
    match sign_up(db, issuer, subject, email).await {
        Ok(s) => Ok(s),
        // Two first requests at once: the other one created the account.
        Err(ServiceError::Sql(sqlx::Error::Database(e))) if e.is_unique_violation() => {
            let (account, user) = identify(db, issuer, subject)
                .await?
                .ok_or_else(|| ServiceError::internal("sign-up raced and lost"))?;
            Ok(SignIn {
                account,
                user,
                created: false,
            })
        }
        Err(e) => Err(e),
    }
}

async fn sign_up(
    db: &Db,
    issuer: &str,
    subject: &str,
    email: Option<&str>,
) -> Result<SignIn, ServiceError> {
    let account = ids::account();
    let user = ids::user();
    let mut tx = db.tenant(&account).await?;
    sqlx::query("INSERT INTO accounts (account_id) VALUES ($1)")
        .bind(account.as_str())
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO users (account_id, user_id, issuer, subject, email) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(account.as_str())
    .bind(user.as_str())
    .bind(issuer)
    .bind(subject)
    .bind(email)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO settings_layers (account_id, scope, scope_id) VALUES ($1, 'account', $1)",
    )
    .bind(account.as_str())
    .execute(&mut *tx)
    .await?;
    let assistant = AgentGrant::refab_assistant(ids::agent());
    insert_grant(
        &mut tx,
        &account,
        &assistant,
        AgentKind::Assistant,
        ASSISTANT_CLIENT_ID,
    )
    .await?;
    let me = ActorRef {
        kind: "user",
        id: Some(user.to_string()),
    };
    activity::record(
        &mut tx,
        &account,
        Entry::new(me.clone(), "account.created", Outcome::Ok).subject(account.as_str()),
    )
    .await?;
    activity::record(
        &mut tx,
        &account,
        Entry::new(me, "grant.created", Outcome::Ok)
            .subject(assistant.agent_id.as_str())
            .detail(json!({"kind": "assistant", "scopes": assistant.scopes})),
    )
    .await?;
    tx.commit().await?;
    tracing::info!(account = %account, "account created");
    Ok(SignIn {
        account,
        user,
        created: true,
    })
}

/// Store a new grant.
pub async fn insert_grant(
    tx: &mut Tx,
    account: &AccountId,
    grant: &AgentGrant,
    kind: AgentKind,
    oauth_client_id: &str,
) -> Result<(), ServiceError> {
    sqlx::query(
        "INSERT INTO agent_grants (account_id, agent_id, kind, oauth_client_id, name, scopes, printers,
                                   monthly_credit_cap, revoked, suspended)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(account.as_str())
    .bind(grant.agent_id.as_str())
    .bind(kind_name(kind))
    .bind(oauth_client_id)
    .bind(&grant.name)
    .bind(serde_json::to_value(&grant.scopes).map_err(ServiceError::internal)?)
    .bind(
        grant
            .printers
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(ServiceError::internal)?,
    )
    .bind(grant.monthly_credit_cap.map(|c| c as i32))
    .bind(grant.revoked)
    .bind(grant.suspended)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn kind_name(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Assistant => "assistant",
        AgentKind::Mcp => "mcp",
    }
}

/// A grant as stored.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GrantRecord {
    /// The grant.
    #[serde(flatten)]
    pub grant: AgentGrant,
    /// `assistant` or `mcp`.
    pub kind: &'static str,
    /// The OAuth client its tokens name.
    pub oauth_client_id: String,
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
}

type GrantRow = (
    String,
    String,
    String,
    String,
    Value,
    Option<Value>,
    Option<i32>,
    bool,
    bool,
);

macro_rules! grant_select {
    ($rest:literal) => {
        concat!(
            "SELECT agent_id, kind, oauth_client_id, name, scopes, printers, monthly_credit_cap, revoked, suspended FROM agent_grants ",
            $rest
        )
    };
}

fn grant_from_row(row: GrantRow) -> Result<GrantRecord, ServiceError> {
    let (agent_id, kind, oauth_client_id, name, scopes, printers, cap, revoked, suspended) = row;
    let grant = AgentGrant {
        agent_id: AgentId::parse(&agent_id).map_err(ServiceError::internal)?,
        name,
        scopes: serde_json::from_value(scopes).map_err(ServiceError::internal)?,
        printers: printers
            .map(serde_json::from_value::<Vec<PrinterId>>)
            .transpose()
            .map_err(ServiceError::internal)?,
        monthly_credit_cap: cap.map(|c| c as u32),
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
        oauth_client_id,
    })
}

/// Every grant of the account.
pub async fn list_grants(tx: &mut Tx) -> Result<Vec<GrantRecord>, ServiceError> {
    let rows: Vec<GrantRow> = sqlx::query_as(grant_select!("ORDER BY created_at, agent_id"))
        .fetch_all(&mut **tx)
        .await?;
    rows.into_iter().map(grant_from_row).collect()
}

/// One grant.
pub async fn get_grant(tx: &mut Tx, agent: &AgentId) -> Result<Option<GrantRecord>, ServiceError> {
    let row: Option<GrantRow> = sqlx::query_as(grant_select!("WHERE agent_id = $1"))
        .bind(agent.as_str())
        .fetch_optional(&mut **tx)
        .await?;
    row.map(grant_from_row).transpose()
}

/// The grant an agent token's OAuth client acts under.
pub async fn grant_for_client(
    tx: &mut Tx,
    client_id: &str,
) -> Result<Option<GrantRecord>, ServiceError> {
    let row: Option<GrantRow> = sqlx::query_as(grant_select!("WHERE oauth_client_id = $1"))
        .bind(client_id)
        .fetch_optional(&mut **tx)
        .await?;
    row.map(grant_from_row).transpose()
}

/// The principal of an agent acting under a grant: its effective scopes
/// (none if revoked, `view` only if suspended).
pub fn agent_principal(account: &AccountId, record: &GrantRecord) -> AgentPrincipal {
    AgentPrincipal::new(
        account.clone(),
        record.grant.agent_id.clone(),
        record.agent_kind(),
        record.grant.effective_scopes(),
        record.grant.printers.clone(),
    )
}

/// Does the grant hold `view` at least? A revoked grant holds nothing.
pub fn grant_usable(record: &GrantRecord) -> bool {
    record.grant.effective_scopes().contains(&GrantScope::View)
}

/// Change grant fields. Only a person may (every grant field is user-owned);
/// each field goes through [`AgentGrant::change`].
pub async fn change_grant(
    db: &Db,
    human: &HumanUser,
    agent: &AgentId,
    changes: &Map<String, Value>,
) -> Result<GrantRecord, ServiceError> {
    let account = human.account_id();
    let mut tx = db.tenant(account).await?;
    let mut record = get_grant(&mut tx, agent)
        .await?
        .ok_or(ServiceError::NotFound("agent grant"))?;
    let actor = human.actor();
    let mut grant = record.grant.clone();
    for (key, value) in changes {
        match grant.change(key, value.clone(), &actor) {
            Ok(g) => grant = g,
            Err(refusal) => {
                tx.rollback().await?;
                let err = ServiceError::Refused(refusal);
                activity::record_alone(
                    db,
                    account,
                    Entry::new(
                        ActorRef::from(human),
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
        "UPDATE agent_grants SET name = $2, scopes = $3, printers = $4, monthly_credit_cap = $5,
                revoked = $6, suspended = $7, updated_at = now()
         WHERE agent_id = $1",
    )
    .bind(agent.as_str())
    .bind(&grant.name)
    .bind(serde_json::to_value(&grant.scopes).map_err(ServiceError::internal)?)
    .bind(
        grant
            .printers
            .as_ref()
            .map(serde_json::to_value)
            .transpose()
            .map_err(ServiceError::internal)?,
    )
    .bind(grant.monthly_credit_cap.map(|c| c as i32))
    .bind(grant.revoked)
    .bind(grant.suspended)
    .execute(&mut *tx)
    .await?;
    activity::record(
        &mut tx,
        account,
        Entry::new(ActorRef::from(human), "grant.changed", Outcome::Ok)
            .subject(agent.as_str())
            .detail(json!({"fields": changes.keys().collect::<Vec<_>>()})),
    )
    .await?;
    tx.commit().await?;
    record.grant = grant;
    Ok(record)
}

impl From<&HumanUser> for ActorRef {
    fn from(h: &HumanUser) -> Self {
        ActorRef {
            kind: "user",
            id: Some(h.user_id().to_string()),
        }
    }
}
