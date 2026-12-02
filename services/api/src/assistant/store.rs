//! The Assistant's data in SQLite (migration `0004_assistant.sql`): its
//! settings, the install's one conversation, summaries and the usage meter.

use refab_protocol::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::db::{Db, from_epoch, ts};
use crate::error::ServiceError;
use crate::principal::Person;

/// The Assistant's settings (configuration.md, "Assistant"; owner: user).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Settings {
    /// The model ID.
    pub model: String,
    /// Tokens a month.
    pub monthly_cap_tokens: i64,
    /// Days a conversation message is kept.
    pub retention_days: i64,
}

/// The largest monthly cap a person may set.
pub const MAX_CAP_TOKENS: i64 = 1_000_000_000_000;

/// The settings.
pub async fn settings(db: &Db) -> Result<Settings, ServiceError> {
    let (model, monthly_cap_tokens, retention_days): (String, i64, i64) = sqlx::query_as(
        "SELECT model, monthly_cap_tokens, retention_days FROM assistant_settings WHERE singleton = 1",
    )
    .fetch_one(db.pool())
    .await?;
    Ok(Settings {
        model,
        monthly_cap_tokens,
        retention_days,
    })
}

/// A change a person asks for; absent fields stay as they are.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsChange {
    /// A model API model ID.
    #[serde(default)]
    pub model: Option<String>,
    /// 1 – 10^12 tokens a month.
    #[serde(default)]
    pub monthly_cap_tokens: Option<i64>,
    /// 1–3650 days.
    #[serde(default)]
    pub retention_days: Option<i64>,
}

fn valid_model(model: &str) -> bool {
    (1..=64).contains(&model.len())
        && model
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'.')
}

/// Change the settings (a person only: the caller holds a [`Person`]).
/// Each change is written to the activity log with the old and new values.
pub async fn change_settings(
    db: &Db,
    person: &Person,
    change: &SettingsChange,
) -> Result<Settings, ServiceError> {
    if let Some(m) = &change.model
        && !valid_model(m)
    {
        return Err(ServiceError::BadRequest(
            "model must be 1 to 64 of a-z, 0-9, '-' and '.'".into(),
        ));
    }
    if let Some(c) = change.monthly_cap_tokens
        && !(1..=MAX_CAP_TOKENS).contains(&c)
    {
        return Err(ServiceError::BadRequest(format!(
            "monthly_cap_tokens must be 1 to {MAX_CAP_TOKENS}"
        )));
    }
    if let Some(d) = change.retention_days
        && !(1..=3650).contains(&d)
    {
        return Err(ServiceError::BadRequest(
            "retention_days must be 1 to 3650".into(),
        ));
    }
    let before = settings(db).await?;
    let after = Settings {
        model: change.model.clone().unwrap_or_else(|| before.model.clone()),
        monthly_cap_tokens: change
            .monthly_cap_tokens
            .unwrap_or(before.monthly_cap_tokens),
        retention_days: change.retention_days.unwrap_or(before.retention_days),
    };
    let mut tx = db.write().await?;
    sqlx::query(
        "UPDATE assistant_settings SET model = ?, monthly_cap_tokens = ?, retention_days = ?,
                updated_at = unixepoch() WHERE singleton = 1",
    )
    .bind(&after.model)
    .bind(after.monthly_cap_tokens)
    .bind(after.retention_days)
    .execute(&mut *tx)
    .await?;
    activity::record(
        &mut tx,
        Entry::new(
            ActorRef::from(person),
            "assistant.settings_changed",
            Outcome::Ok,
        )
        .subject("assistant")
        .detail(json!({"before": before, "after": after})),
    )
    .await?;
    tx.commit().await?;
    Ok(after)
}

// --- Usage -------------------------------------------------------------------

/// The calendar month in UTC of `at`, `YYYY-MM`.
pub fn month(at: Timestamp) -> String {
    // Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
    let days = at.unix_seconds().div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}")
}

/// Tokens used in `month`.
pub async fn usage(db: &Db, month: &str) -> Result<i64, ServiceError> {
    let row: Option<(i64,)> = sqlx::query_as("SELECT tokens FROM assistant_usage WHERE month = ?")
        .bind(month)
        .fetch_optional(db.pool())
        .await?;
    Ok(row.map_or(0, |r| r.0))
}

/// Count `tokens` against `month`.
pub async fn add_usage(
    db: &Db,
    month: &str,
    tokens: u64,
    now: Timestamp,
) -> Result<(), ServiceError> {
    let tokens = i64::try_from(tokens).unwrap_or(i64::MAX);
    sqlx::query(
        "INSERT INTO assistant_usage (month, tokens, requests, updated_at) VALUES (?, ?, 1, ?)
         ON CONFLICT (month) DO UPDATE SET tokens = min(tokens + excluded.tokens, 9223372036854775807),
                requests = requests + 1, updated_at = excluded.updated_at",
    )
    .bind(month)
    .bind(tokens)
    .bind(ts(now))
    .execute(db.pool())
    .await?;
    Ok(())
}

// --- The conversation ----------------------------------------------------------

/// What a stored message is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A person's message, a card action or a file.
    User,
    /// One model turn.
    Assistant,
    /// The results of a turn's tool calls.
    ToolResults,
    /// A note from a job or settings event.
    Note,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::User => "user",
            Kind::Assistant => "assistant",
            Kind::ToolResults => "tool_results",
            Kind::Note => "note",
        }
    }

    fn parse(s: &str) -> Kind {
        match s {
            "user" => Kind::User,
            "assistant" => Kind::Assistant,
            "tool_results" => Kind::ToolResults,
            _ => Kind::Note,
        }
    }
}

/// One stored message.
#[derive(Clone, Debug, PartialEq)]
pub struct Stored {
    /// Its place in the conversation.
    pub seq: i64,
    /// The app's or the server's message ID.
    pub message_id: String,
    /// What it is.
    pub kind: Kind,
    /// `tray`, `phone:<id>` or `assistant`.
    pub author: Option<String>,
    /// The model API's content blocks.
    pub content: Vec<Value>,
    /// What people see, for person and Assistant messages.
    pub text: Option<String>,
}

/// A message to store.
pub struct NewMessage<'a> {
    /// The message ID.
    pub message_id: &'a str,
    /// What it is.
    pub kind: Kind,
    /// Who wrote it.
    pub author: Option<&'a str>,
    /// Content blocks.
    pub content: &'a [Value],
    /// What people see.
    pub text: Option<&'a str>,
}

/// Append a message; returns its `seq`.
pub async fn append(db: &Db, m: NewMessage<'_>, now: Timestamp) -> Result<i64, ServiceError> {
    let content = serde_json::to_string(m.content).map_err(ServiceError::internal)?;
    let (seq,): (i64,) = sqlx::query_as(
        "INSERT INTO assistant_messages (message_id, role, author, content, text, created_at)
         VALUES (?, ?, ?, ?, ?, ?) RETURNING seq",
    )
    .bind(m.message_id)
    .bind(m.kind.as_str())
    .bind(m.author)
    .bind(content)
    .bind(m.text)
    .bind(ts(now))
    .fetch_one(db.pool())
    .await?;
    Ok(seq)
}

type Row = (i64, String, String, Option<String>, String, Option<String>);

fn from_row(row: Row) -> Result<Stored, ServiceError> {
    let (seq, message_id, role, author, content, text) = row;
    Ok(Stored {
        seq,
        message_id,
        kind: Kind::parse(&role),
        author,
        content: serde_json::from_str(&content).map_err(ServiceError::internal)?,
        text,
    })
}

/// Every message after `seq`, in order.
pub async fn after(db: &Db, seq: i64) -> Result<Vec<Stored>, ServiceError> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT seq, message_id, role, author, content, text FROM assistant_messages
         WHERE seq > ? ORDER BY seq",
    )
    .bind(seq)
    .fetch_all(db.pool())
    .await?;
    rows.into_iter().map(from_row).collect()
}

/// The last message, if any.
pub async fn last(db: &Db) -> Result<Option<Stored>, ServiceError> {
    let row: Option<Row> = sqlx::query_as(
        "SELECT seq, message_id, role, author, content, text FROM assistant_messages
         ORDER BY seq DESC LIMIT 1",
    )
    .fetch_optional(db.pool())
    .await?;
    row.map(from_row).transpose()
}

/// One message as people see it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Shown {
    /// The message ID.
    pub message_id: String,
    /// `user` or `assistant`.
    pub role: &'static str,
    /// The text.
    pub text: String,
    /// When.
    pub at: Timestamp,
}

/// The latest `limit` person and Assistant messages, oldest first.
pub async fn recent(db: &Db, limit: i64) -> Result<Vec<Shown>, ServiceError> {
    let rows: Vec<(String, String, String, i64)> = sqlx::query_as(
        "SELECT message_id, role, text, created_at FROM assistant_messages
         WHERE role IN ('user', 'assistant') AND text IS NOT NULL AND text != ''
         ORDER BY seq DESC LIMIT ?",
    )
    .bind(limit.clamp(1, 200))
    .fetch_all(db.pool())
    .await?;
    let mut out: Vec<Shown> = rows
        .into_iter()
        .map(|(message_id, role, text, at)| Shown {
            message_id,
            role: if role == "user" { "user" } else { "assistant" },
            text,
            at: from_epoch(at),
        })
        .collect();
    out.reverse();
    Ok(out)
}

/// The latest summary: the last `seq` it replaces and its text.
pub async fn latest_summary(db: &Db) -> Result<Option<(i64, String)>, ServiceError> {
    Ok(sqlx::query_as(
        "SELECT covers_through, text FROM assistant_summaries ORDER BY summary_id DESC LIMIT 1",
    )
    .fetch_optional(db.pool())
    .await?)
}

/// Thinking blocks of messages up to this `seq` are not sent again.
pub async fn strip_thinking_through(db: &Db) -> Result<i64, ServiceError> {
    let (seq,): (i64,) =
        sqlx::query_as("SELECT strip_thinking_through FROM assistant_context WHERE singleton = 1")
            .fetch_one(db.pool())
            .await?;
    Ok(seq)
}

async fn cut_history(tx: &mut crate::db::Tx) -> Result<(), ServiceError> {
    sqlx::query(
        "UPDATE assistant_context SET strip_thinking_through =
             (SELECT coalesce(max(seq), 0) FROM assistant_messages) WHERE singleton = 1",
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Store a summary replacing every message up to `covers_through`.
pub async fn add_summary(
    db: &Db,
    covers_through: i64,
    text: &str,
    now: Timestamp,
) -> Result<(), ServiceError> {
    let mut tx = db.write().await?;
    sqlx::query(
        "INSERT INTO assistant_summaries (covers_through, text, created_at) VALUES (?, ?, ?)",
    )
    .bind(covers_through)
    .bind(text)
    .bind(ts(now))
    .execute(&mut *tx)
    .await?;
    cut_history(&mut tx).await?;
    tx.commit().await?;
    Ok(())
}

/// Delete messages and summaries older than `retention_days`; true if any
/// were.
pub async fn prune(db: &Db, now: Timestamp, retention_days: i64) -> Result<bool, ServiceError> {
    let cutoff = ts(now) - retention_days.saturating_mul(86_400);
    let mut tx = db.write().await?;
    let messages = sqlx::query("DELETE FROM assistant_messages WHERE created_at < ?")
        .bind(cutoff)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    let summaries = sqlx::query("DELETE FROM assistant_summaries WHERE created_at < ?")
        .bind(cutoff)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    let pruned = messages + summaries > 0;
    if pruned {
        cut_history(&mut tx).await?;
    }
    tx.commit().await?;
    Ok(pruned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn months_are_utc_calendar_months() {
        let at = |s| Timestamp::from_unix_seconds(s).unwrap();
        assert_eq!(month(at(0)), "1970-01");
        assert_eq!(month(at(1_790_000_000)), "2026-09");
        // 2026-12-31T23:59:59Z and the next second.
        assert_eq!(month(at(1_798_761_599)), "2026-12");
        assert_eq!(month(at(1_798_761_600)), "2027-01");
        // 2028-02-29 (leap day).
        assert_eq!(month(at(1_835_395_200)), "2028-02");
    }

    #[test]
    fn model_ids_are_checked() {
        assert!(valid_model("claude-sonnet-5-5"));
        assert!(!valid_model(""));
        assert!(!valid_model("Claude"));
        assert!(!valid_model("a/b"));
    }
}
