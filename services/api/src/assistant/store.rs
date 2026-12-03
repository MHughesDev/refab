//! The Assistant's data in SQLite (migrations `0004_assistant.sql` and
//! `0009_assistant_providers.sql`): its settings, the install's one
//! conversation, summaries, the usage meter and the last Check connection.

use refab_protocol::Timestamp;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

use super::address::{self, OwnListeners};
use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::db::{Db, from_epoch, ts};
use crate::error::ServiceError;
use crate::principal::Person;

/// Which model the Assistant uses (ADR-0038).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    /// The Claude Messages API (the default).
    Anthropic,
    /// Chat Completions at `assistant.base_url`.
    OpenaiCompatible,
    /// No built-in model: no model request at all (`turned_off`).
    None,
}

impl Provider {
    /// The stored and wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Anthropic => "anthropic",
            Provider::OpenaiCompatible => "openai_compatible",
            Provider::None => "none",
        }
    }

    fn parse(s: &str) -> Provider {
        match s {
            "anthropic" => Provider::Anthropic,
            "openai_compatible" => Provider::OpenaiCompatible,
            _ => Provider::None,
        }
    }
}

/// The Assistant's settings (configuration.md, "Assistant"; owner: user;
/// class: safety).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Settings {
    /// `anthropic`, `openai_compatible` or `none`.
    pub provider: Provider,
    /// The OpenAI-compatible address (kept, unused, under the others).
    pub base_url: Option<String>,
    /// The model ID.
    pub model: String,
    /// Tokens a month.
    pub monthly_cap_tokens: i64,
    /// Days a conversation message is kept.
    pub retention_days: i64,
    /// Raised by each change.
    pub version: i64,
}

impl Settings {
    /// What a request goes to: the provider, the address it uses (only
    /// under `openai_compatible`) and the model. A running turn stops when
    /// this changes, and a check is kept only for it.
    pub fn target(&self) -> (Provider, Option<&str>, &str) {
        let base = match self.provider {
            Provider::OpenaiCompatible => self.base_url.as_deref(),
            _ => None,
        };
        (self.provider, base, &self.model)
    }

    /// The origin requests go to under `openai_compatible`.
    pub fn origin(&self) -> Option<String> {
        self.base_url.as_deref().and_then(address::origin)
    }
}

/// The largest monthly cap a person may set.
pub const MAX_CAP_TOKENS: i64 = 1_000_000_000_000;

type SettingsRow = (String, Option<String>, String, i64, i64, i64);

/// The settings.
pub async fn settings(db: &Db) -> Result<Settings, ServiceError> {
    let (provider, base_url, model, monthly_cap_tokens, retention_days, version): SettingsRow =
        sqlx::query_as(
            "SELECT provider, base_url, model, monthly_cap_tokens, retention_days, version
             FROM assistant_settings WHERE singleton = 1",
        )
        .fetch_one(db.pool())
        .await?;
    Ok(Settings {
        provider: Provider::parse(&provider),
        base_url,
        model,
        monthly_cap_tokens,
        retention_days,
        version,
    })
}

/// `Some(None)` for an explicit `null`, `None` when absent.
fn nullable<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

/// A change a person asks for; absent fields stay as they are.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsChange {
    /// `anthropic`, `openai_compatible` or `none`.
    #[serde(default)]
    pub provider: Option<Provider>,
    /// The OpenAI-compatible address, or `null`.
    #[serde(default, deserialize_with = "nullable")]
    pub base_url: Option<Option<String>>,
    /// The model ID.
    #[serde(default)]
    pub model: Option<String>,
    /// 1 – 10^12 tokens a month.
    #[serde(default)]
    pub monthly_cap_tokens: Option<i64>,
    /// 1–3650 days.
    #[serde(default)]
    pub retention_days: Option<i64>,
    /// The settings' `version` the person saw.
    #[serde(default)]
    pub base_version: Option<i64>,
    /// The person is saving this proposal (`spr_…`, app-socket.md,
    /// "Settings"): on success it becomes `saved`, in the same transaction.
    /// Only a person's change carries one.
    #[serde(default)]
    pub proposal_id: Option<String>,
}

/// Why a change was not made; nothing changed.
#[derive(Debug)]
pub enum SettingsError {
    /// `422 invalid_value` naming the key (and the address rule's reason).
    Invalid {
        /// `assistant.…`.
        key: &'static str,
        /// The address rule's `detail.reason`, for `base_url`.
        reason: Option<&'static str>,
        /// For people.
        message: String,
    },
    /// `409 version_conflict`.
    VersionConflict,
    /// Anything else.
    Service(ServiceError),
}

impl From<ServiceError> for SettingsError {
    fn from(e: ServiceError) -> Self {
        SettingsError::Service(e)
    }
}

impl From<sqlx::Error> for SettingsError {
    fn from(e: sqlx::Error) -> Self {
        SettingsError::Service(e.into())
    }
}

fn invalid(key: &'static str, message: impl Into<String>) -> SettingsError {
    SettingsError::Invalid {
        key,
        reason: None,
        message: message.into(),
    }
}

/// Is `model` an Anthropic model ID (1–64 of `a-z 0-9 - .`)?
pub fn valid_anthropic_model(model: &str) -> bool {
    (1..=64).contains(&model.len())
        && model
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'.')
}

/// Is `model` valid for `provider`? Under `none` it is kept, unused, and
/// checked against the provider it is next used with.
pub fn valid_model(provider: Provider, model: &str) -> bool {
    match provider {
        Provider::Anthropic => valid_anthropic_model(model),
        Provider::OpenaiCompatible | Provider::None => super::openai::valid_model(model),
    }
}

/// The settings `change` leaves, checked as a whole against the provider it
/// leaves in place.
pub fn apply(
    before: &Settings,
    change: &SettingsChange,
    own: &OwnListeners,
) -> Result<Settings, SettingsError> {
    let provider = change.provider.unwrap_or(before.provider);
    let base_url =
        match &change.base_url {
            None => before.base_url.clone(),
            Some(None) => None,
            Some(Some(raw)) => Some(address::check_base_url(raw, own).map_err(|reason| {
                SettingsError::Invalid {
                    key: "assistant.base_url",
                    reason: Some(reason),
                    message: format!("the address is refused ({reason})"),
                }
            })?),
        };
    if provider == Provider::OpenaiCompatible && base_url.is_none() {
        return Err(SettingsError::Invalid {
            key: "assistant.base_url",
            reason: None,
            message: "an OpenAI-compatible endpoint needs an address".into(),
        });
    }
    let model = change.model.clone().unwrap_or_else(|| before.model.clone());
    if !valid_model(provider, &model) {
        return Err(invalid(
            "assistant.model",
            match provider {
                Provider::Anthropic => "the model must be 1 to 64 of a-z, 0-9, '-' and '.'",
                _ => "the model must be 1 to 128 of A-Z, a-z, 0-9 and . _ - : / @ +",
            },
        ));
    }
    let monthly_cap_tokens = change
        .monthly_cap_tokens
        .unwrap_or(before.monthly_cap_tokens);
    if !(1..=MAX_CAP_TOKENS).contains(&monthly_cap_tokens) {
        return Err(invalid(
            "assistant.monthly_cap_tokens",
            format!("the monthly cap must be 1 to {MAX_CAP_TOKENS} tokens"),
        ));
    }
    let retention_days = change.retention_days.unwrap_or(before.retention_days);
    if !(1..=3650).contains(&retention_days) {
        return Err(invalid(
            "assistant.retention_days",
            "the retention must be 1 to 3650 days",
        ));
    }
    Ok(Settings {
        provider,
        base_url,
        model,
        monthly_cap_tokens,
        retention_days,
        version: before.version + 1,
    })
}

/// Change the settings (a person only: the caller holds a [`Person`]).
/// Each change raises the version and is written to the activity log with
/// the old and new values (the address is not a secret; a key never is in
/// the log). A change of provider, address or model clears the last Check
/// connection and, from here on, leaves out earlier thinking blocks (they
/// go only to the provider and model that wrote them). With a
/// `proposal_id`, the proposal is closed as `saved` in the same transaction
/// (`404 not_found` for one that is not an Assistant proposal, `409
/// proposal_closed` for one not waiting; nothing changes then). `now` is
/// the server clock's Unix seconds.
pub async fn change_settings(
    db: &Db,
    person: &Person,
    change: &SettingsChange,
    own: &OwnListeners,
    now: i64,
) -> Result<Settings, SettingsError> {
    let mut tx = db.write().await?;
    if let Some(proposal_id) = &change.proposal_id {
        crate::fleet::setup::close_assistant_proposal(&mut tx, proposal_id, now).await?;
    }
    let before = {
        let (provider, base_url, model, monthly_cap_tokens, retention_days, version): SettingsRow =
            sqlx::query_as(
                "SELECT provider, base_url, model, monthly_cap_tokens, retention_days, version
                 FROM assistant_settings WHERE singleton = 1",
            )
            .fetch_one(&mut *tx)
            .await?;
        Settings {
            provider: Provider::parse(&provider),
            base_url,
            model,
            monthly_cap_tokens,
            retention_days,
            version,
        }
    };
    if change.base_version.is_some_and(|v| v != before.version) {
        return Err(SettingsError::VersionConflict);
    }
    let after = apply(&before, change, own)?;
    sqlx::query(
        "UPDATE assistant_settings SET provider = ?, base_url = ?, model = ?,
                monthly_cap_tokens = ?, retention_days = ?, version = ?, updated_at = unixepoch()
         WHERE singleton = 1",
    )
    .bind(after.provider.as_str())
    .bind(&after.base_url)
    .bind(&after.model)
    .bind(after.monthly_cap_tokens)
    .bind(after.retention_days)
    .bind(after.version)
    .execute(&mut *tx)
    .await?;
    if after.target() != before.target() {
        sqlx::query("DELETE FROM assistant_check")
            .execute(&mut *tx)
            .await?;
        cut_history(&mut tx).await?;
    }
    activity::record(
        &mut tx,
        Entry::new(
            ActorRef::from(person),
            "assistant.settings_changed",
            Outcome::Ok,
        )
        .subject("assistant")
        .detail(json!({"before": before, "after": after, "proposal_id": change.proposal_id})),
    )
    .await?;
    tx.commit().await?;
    Ok(after)
}

// --- Check connection ----------------------------------------------------------

/// The last Check connection, with the settings it checked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CheckRecord {
    /// `works`, `no_tool_calls`, `key_refused` or `unreachable`.
    pub outcome: String,
    /// Why, for the last three.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// One line for the person.
    pub message: String,
    /// When.
    pub at: Timestamp,
    /// The provider checked.
    pub provider: Provider,
    /// The address checked (under `openai_compatible`).
    pub base_url: Option<String>,
    /// The model checked.
    pub model: String,
}

/// Keep `check` as the last one.
pub async fn save_check(db: &Db, check: &CheckRecord) -> Result<(), ServiceError> {
    sqlx::query(
        "INSERT INTO assistant_check
             (singleton, provider, base_url, model, outcome, detail, message, checked_at)
         VALUES (1, ?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT (singleton) DO UPDATE SET provider = excluded.provider,
             base_url = excluded.base_url, model = excluded.model, outcome = excluded.outcome,
             detail = excluded.detail, message = excluded.message,
             checked_at = excluded.checked_at",
    )
    .bind(check.provider.as_str())
    .bind(&check.base_url)
    .bind(&check.model)
    .bind(&check.outcome)
    .bind(&check.detail)
    .bind(&check.message)
    .bind(ts(check.at))
    .execute(db.pool())
    .await?;
    Ok(())
}

type CheckRow = (
    String,
    Option<String>,
    String,
    String,
    Option<String>,
    String,
    i64,
);

/// The last check, if it was of `settings`' provider, address and model.
pub async fn last_check(db: &Db, settings: &Settings) -> Result<Option<CheckRecord>, ServiceError> {
    let row: Option<CheckRow> = sqlx::query_as(
        "SELECT provider, base_url, model, outcome, detail, message, checked_at
         FROM assistant_check WHERE singleton = 1",
    )
    .fetch_optional(db.pool())
    .await?;
    Ok(row
        .map(
            |(provider, base_url, model, outcome, detail, message, at)| CheckRecord {
                outcome,
                detail,
                message,
                at: from_epoch(at),
                provider: Provider::parse(&provider),
                base_url,
                model,
            },
        )
        .filter(|c| {
            let (provider, base, model) = settings.target();
            c.provider == provider && c.base_url.as_deref() == base && c.model == model
        }))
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
    Ok(usage_of(db, month).await?.0)
}

/// Tokens used in `month`, and whether the count holds an estimate.
pub async fn usage_of(db: &Db, month: &str) -> Result<(i64, bool), ServiceError> {
    let row: Option<(i64, i64)> =
        sqlx::query_as("SELECT tokens, estimated FROM assistant_usage WHERE month = ?")
            .bind(month)
            .fetch_optional(db.pool())
            .await?;
    Ok(row.map_or((0, false), |(t, e)| (t, e != 0)))
}

/// Count `tokens` against `month`; `estimated` marks the month until it
/// ends.
pub async fn add_usage(
    db: &Db,
    month: &str,
    tokens: u64,
    estimated: bool,
    now: Timestamp,
) -> Result<(), ServiceError> {
    let tokens = i64::try_from(tokens).unwrap_or(i64::MAX);
    sqlx::query(
        "INSERT INTO assistant_usage (month, tokens, requests, estimated, updated_at)
         VALUES (?, ?, 1, ?, ?)
         ON CONFLICT (month) DO UPDATE SET tokens = min(tokens + excluded.tokens, 9223372036854775807),
                requests = requests + 1, estimated = max(estimated, excluded.estimated),
                updated_at = excluded.updated_at",
    )
    .bind(month)
    .bind(tokens)
    .bind(i64::from(estimated))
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
        let anthropic = |m| valid_model(Provider::Anthropic, m);
        assert!(anthropic("claude-sonnet-5-5"));
        assert!(!anthropic(""));
        assert!(!anthropic("Claude"));
        assert!(!anthropic("a/b"));
        let openai = |m| valid_model(Provider::OpenaiCompatible, m);
        for ok in [
            "llama3.1:8b",
            "openai/gpt-5",
            "Qwen/Qwen2.5-7B-Instruct",
            "model@v1+x",
        ] {
            assert!(openai(ok), "{ok}");
        }
        for bad in ["", "has space", "a\nb", &"m".repeat(129)] {
            assert!(!openai(bad), "{bad}");
        }
    }

    fn base() -> Settings {
        Settings {
            provider: Provider::Anthropic,
            base_url: None,
            model: "claude-sonnet-5-5".into(),
            monthly_cap_tokens: 5_000_000,
            retention_days: 90,
            version: 3,
        }
    }

    /// A change is checked as a whole, against the provider it leaves.
    #[test]
    fn changes_are_checked_as_a_whole() {
        let own = OwnListeners::default();
        let change = |v: Value| serde_json::from_value::<SettingsChange>(v).unwrap();
        let key = |r: Result<Settings, SettingsError>| match r {
            Err(SettingsError::Invalid { key, reason, .. }) => (key, reason),
            other => panic!("{other:?}"),
        };
        // OpenAI-compatible without an address.
        assert_eq!(
            key(apply(
                &base(),
                &change(json!({"provider": "openai_compatible", "model": "llama3.1:8b"})),
                &own
            )),
            ("assistant.base_url", None)
        );
        let ok = apply(
            &base(),
            &change(json!({"provider": "openai_compatible", "base_url": "http://127.0.0.1:11434/v1/", "model": "llama3.1:8b"})),
            &own,
        )
        .unwrap();
        assert_eq!(ok.base_url.as_deref(), Some("http://127.0.0.1:11434/v1"));
        assert_eq!(ok.version, 4);
        // Back to Anthropic with an OpenAI-style model: refused.
        assert_eq!(
            key(apply(&ok, &change(json!({"provider": "anthropic"})), &own)).0,
            "assistant.model"
        );
        // The address rule's reason.
        assert_eq!(
            key(apply(
                &base(),
                &change(json!({"base_url": "http://8.8.8.8/v1"})),
                &own
            )),
            ("assistant.base_url", Some("http_needs_local_address"))
        );
        // `none` keeps the address and model.
        let off = apply(&ok, &change(json!({"provider": "none"})), &own).unwrap();
        assert_eq!(off.base_url, ok.base_url);
        assert_eq!(off.target(), (Provider::None, None, "llama3.1:8b"));
        assert_eq!(
            key(apply(
                &base(),
                &change(json!({"monthly_cap_tokens": 0})),
                &own
            ))
            .0,
            "assistant.monthly_cap_tokens"
        );
    }
}
