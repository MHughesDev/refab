//! The activity log (safety policy, "Agent-specific protections"): every
//! agent action and every decision, with actor, action, printer and result.
//! The user reads it in the app; agents read it through `get_activity_log`.
//!
//! An entry is written in the same transaction as the action it records, so
//! an action that rolls back leaves no entry; a refusal is written in its own
//! transaction after the refused one rolled back. Entries never hold a
//! secret: callers pass IDs and codes, never access codes, tokens or URLs.
//! The table is append-only (triggers refuse UPDATE and DELETE).
//!
//! [`page`] is the reader behind `GET /v1/activity` (jobs-api spec,
//! "Activity"): a person's filters, and [`scrub`] over every entry's detail
//! as a second guard against a secret no writer should have put there.

use refab_protocol::PrinterId;
use serde::Serialize;
use serde_json::Value;

use crate::db::{Db, Tx};
use crate::ids;
use crate::principal::{Person, Principal};

/// Who did it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ActorRef {
    /// `person`, `agent`, `bridge` or `system`.
    pub kind: &'static str,
    /// `tray` or `phone:<id>` for a person, the agent grant, or the device;
    /// none for `system`.
    pub id: Option<String>,
}

impl ActorRef {
    /// The server itself.
    pub fn system() -> Self {
        ActorRef {
            kind: "system",
            id: None,
        }
    }
}

impl From<&Person> for ActorRef {
    fn from(p: &Person) -> Self {
        ActorRef {
            kind: "person",
            id: Some(p.via().actor_id()),
        }
    }
}

impl From<&Principal> for ActorRef {
    fn from(p: &Principal) -> Self {
        match p {
            Principal::Person(person) => ActorRef::from(person),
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

/// Write an entry in the caller's write transaction.
pub async fn record(tx: &mut Tx, entry: Entry) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO activity (activity_id, at, actor_kind, actor_id, action, printer_id, subject, result, detail)
         VALUES (?, unixepoch(), ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(ids::new_id("act"))
    .bind(entry.actor.kind)
    .bind(entry.actor.id.as_deref())
    .bind(entry.action)
    .bind(entry.printer.as_ref().map(PrinterId::as_str))
    .bind(entry.subject.as_deref())
    .bind(entry.outcome.as_str())
    .bind(entry.detail.to_string())
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Write an entry in its own transaction (for refusals, after the refused
/// transaction rolled back).
pub async fn record_alone(db: &Db, entry: Entry) -> Result<(), sqlx::Error> {
    let mut tx = db.write().await?;
    record(&mut tx, entry).await?;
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
    String,
);

/// The newest entries, newest first.
pub async fn recent(tx: &mut Tx, limit: i64) -> Result<Vec<Record>, sqlx::Error> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT activity_id, at, actor_kind, actor_id, action, printer_id, subject, result, detail
         FROM activity ORDER BY seq DESC LIMIT ?",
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
            )| Record {
                activity_id,
                at,
                actor_kind,
                actor_id,
                action,
                printer_id,
                subject,
                result,
                detail: serde_json::from_str(&detail).unwrap_or(Value::Null),
            },
        )
        .collect())
}

/// Who a reader asks for (`actor=`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActorFilter {
    /// Every actor of a kind: `person`, `agent`, `bridge` or `system`.
    Kind(&'static str),
    /// One actor: `tray`, `phone:<id>`, `agt_…` or `dev_…`.
    Id(String),
}

impl ActorFilter {
    /// Parse `actor=`; `None` when it fits neither form.
    pub fn parse(text: &str) -> Option<Self> {
        for kind in ["person", "agent", "bridge", "system"] {
            if text == kind {
                return Some(ActorFilter::Kind(kind));
            }
        }
        let plain = |s: &str| {
            (1..=80).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        };
        let ok = text == "tray"
            || text.strip_prefix("phone:").is_some_and(plain)
            || ((text.starts_with("agt_") || text.starts_with("dev_")) && plain(text));
        ok.then(|| ActorFilter::Id(text.to_owned()))
    }
}

/// What a person reads (`GET /v1/activity`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    /// 1–500; default 100.
    pub limit: Option<i64>,
    /// Only entries written before this one.
    pub before: Option<String>,
    /// One actor, or one kind of actor.
    pub actor: Option<ActorFilter>,
    /// Entries about this printer.
    pub printer_id: Option<String>,
    /// From this time (Unix seconds), inclusive.
    pub since: Option<i64>,
    /// Up to this time (Unix seconds), inclusive.
    pub until: Option<i64>,
}

/// The largest page.
pub const MAX_PAGE: i64 = 500;
/// The page when none is asked for.
pub const DEFAULT_PAGE: i64 = 100;

/// One page of the log, newest first, every detail scrubbed. The second
/// value is the last entry's ID when the page was full (more may follow).
pub async fn page(tx: &mut Tx, f: &Filter) -> Result<(Vec<Record>, Option<String>), sqlx::Error> {
    let limit = f.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE);
    let before_seq: Option<i64> = match &f.before {
        Some(id) => sqlx::query_as::<_, (i64,)>("SELECT seq FROM activity WHERE activity_id = ?")
            .bind(id)
            .fetch_optional(&mut **tx)
            .await?
            .map(|(s,)| s),
        None => None,
    };
    let (actor_kind, actor_id) = match &f.actor {
        Some(ActorFilter::Kind(k)) => (Some(*k), None),
        Some(ActorFilter::Id(id)) => (None, Some(id.as_str())),
        None => (None, None),
    };
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT activity_id, at, actor_kind, actor_id, action, printer_id, subject, result, detail
         FROM activity
         WHERE (?1 IS NULL OR seq < ?1)
           AND (?2 IS NULL OR actor_kind = ?2)
           AND (?3 IS NULL OR actor_id = ?3)
           AND (?4 IS NULL OR printer_id = ?4)
           AND (?5 IS NULL OR at >= ?5)
           AND (?6 IS NULL OR at <= ?6)
         ORDER BY seq DESC LIMIT ?7",
    )
    .bind(before_seq)
    .bind(actor_kind)
    .bind(actor_id)
    .bind(f.printer_id.as_deref())
    .bind(f.since)
    .bind(f.until)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await?;
    let mut records = Vec::with_capacity(rows.len());
    for (activity_id, at, actor_kind, actor_id, action, printer_id, subject, result, detail) in rows
    {
        let mut detail = serde_json::from_str(&detail).unwrap_or(Value::Null);
        scrub(&mut detail);
        records.push(Record {
            activity_id,
            at,
            actor_kind,
            actor_id,
            action,
            printer_id,
            subject,
            result,
            detail,
        });
    }
    let next = if records.len() as i64 == limit {
        records.last().map(|r| r.activity_id.clone())
    } else {
        None
    };
    Ok((records, next))
}

/// Field names that hold a secret, as a whole name or its ending.
const SECRET_NAMES: &[&str] = &[
    "token",
    "secret",
    "password",
    "access_code",
    "api_key",
    "credential",
    "authorization",
    "sig",
    "signature",
    "payload",
];

/// Whether a detail field named `name` would hold a secret.
pub fn secret_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase().replace('-', "_");
    SECRET_NAMES
        .iter()
        .any(|s| name == *s || name.ends_with(&format!("_{s}")))
}

/// Replace, at any depth, every field whose name says it holds a secret
/// with `"[removed]"`. Writers never put one there; this is the reader's
/// own check (jobs-api spec, "Activity").
pub fn scrub(detail: &mut Value) {
    match detail {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if secret_name(k) {
                    *v = Value::String("[removed]".into());
                } else {
                    scrub(v);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(scrub),
        _ => {}
    }
}

#[cfg(test)]
mod tests;
