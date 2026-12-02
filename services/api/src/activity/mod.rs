//! The activity log (safety policy, "Agent-specific protections"): every
//! agent action and every decision, with actor, action, printer and result.
//! The user reads it in the app; agents read it through `get_activity_log`.
//!
//! An entry is written in the same transaction as the action it records, so
//! an action that rolls back leaves no entry; a refusal is written in its own
//! transaction after the refused one rolled back. Entries never hold a
//! secret: callers pass IDs and codes, never access codes, tokens or URLs.

use refab_protocol::{AccountId, PrinterId};
use serde::Serialize;
use serde_json::Value;

use crate::auth::Principal;
use crate::db::{Db, Tx};
use crate::ids;

/// Who did it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ActorRef {
    /// `user`, `agent`, `bridge` or `system`.
    pub kind: &'static str,
    /// The user, agent grant or device ID; none for `system`.
    pub id: Option<String>,
}

impl ActorRef {
    /// The platform itself.
    pub fn system() -> Self {
        ActorRef {
            kind: "system",
            id: None,
        }
    }
}

impl From<&Principal> for ActorRef {
    fn from(p: &Principal) -> Self {
        match p {
            Principal::Human(h) => ActorRef {
                kind: "user",
                id: Some(h.user_id().to_string()),
            },
            Principal::Agent(a) => ActorRef {
                kind: "agent",
                id: Some(a.agent_id().to_string()),
            },
        }
    }
}

/// How it ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// Done.
    Ok,
    /// Refused by a rule.
    Refused,
    /// Failed.
    Error,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Outcome::Ok => "ok",
            Outcome::Refused => "refused",
            Outcome::Error => "error",
        }
    }
}

/// One entry to write.
#[derive(Clone, Debug)]
pub struct Entry {
    /// Who.
    pub actor: ActorRef,
    /// What, e.g. `settings.changed`.
    pub action: &'static str,
    /// The printer, if the action is about one.
    pub printer: Option<PrinterId>,
    /// The object acted on (an ID or a settings scope), if any.
    pub subject: Option<String>,
    /// How it ended.
    pub outcome: Outcome,
    /// Extra, non-secret facts (keys changed, refusal code).
    pub detail: Value,
}

impl Entry {
    /// An entry with no printer, subject or detail.
    pub fn new(actor: ActorRef, action: &'static str, outcome: Outcome) -> Self {
        Entry {
            actor,
            action,
            printer: None,
            subject: None,
            outcome,
            detail: Value::Object(Default::default()),
        }
    }

    /// Set the printer.
    pub fn printer(mut self, printer: &PrinterId) -> Self {
        self.printer = Some(printer.clone());
        self
    }

    /// Set the subject.
    pub fn subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = Some(subject.into());
        self
    }

    /// Set the detail.
    pub fn detail(mut self, detail: Value) -> Self {
        self.detail = detail;
        self
    }
}

/// Write an entry in the caller's tenant transaction.
pub async fn record(tx: &mut Tx, account: &AccountId, entry: Entry) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO activity (account_id, activity_id, actor_kind, actor_id, action, printer_id, subject, result, detail)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(account.as_str())
    .bind(ids::new_id("act"))
    .bind(entry.actor.kind)
    .bind(entry.actor.id.as_deref())
    .bind(entry.action)
    .bind(entry.printer.as_ref().map(PrinterId::as_str))
    .bind(entry.subject.as_deref())
    .bind(entry.outcome.as_str())
    .bind(&entry.detail)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Write an entry in its own transaction (for refusals, after the refused
/// transaction rolled back).
pub async fn record_alone(db: &Db, account: &AccountId, entry: Entry) -> Result<(), sqlx::Error> {
    let mut tx = db.tenant(account).await?;
    record(&mut tx, account, entry).await?;
    tx.commit().await
}

/// One entry as read back.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Record {
    /// `act_…`.
    pub activity_id: String,
    /// When, Unix seconds.
    pub at: i64,
    /// Actor kind.
    pub actor_kind: String,
    /// Actor ID.
    pub actor_id: Option<String>,
    /// Action.
    pub action: String,
    /// Printer.
    pub printer_id: Option<String>,
    /// Subject.
    pub subject: Option<String>,
    /// `ok`, `refused` or `error`.
    pub result: String,
    /// Detail.
    pub detail: Value,
}

type Row = (
    String,
    i64,
    String,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    String,
    Value,
);

/// The newest entries of the account, newest first.
pub async fn recent(tx: &mut Tx, limit: i64) -> Result<Vec<Record>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT activity_id, extract(epoch FROM at)::bigint, actor_kind, actor_id, action,
                printer_id, subject, result, detail
         FROM activity ORDER BY at DESC, activity_id DESC LIMIT $1",
    )
    .bind(limit.clamp(1, 500))
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(
                activity_id,
                at,
                actor_kind,
                actor_id,
                action,
                printer_id,
                subject,
                result,
                detail,
            )| {
                Record {
                    activity_id,
                    at,
                    actor_kind,
                    actor_id,
                    action,
                    printer_id,
                    subject,
                    result,
                    detail,
                }
            },
        )
        .collect())
}
