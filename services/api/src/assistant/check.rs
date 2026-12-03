//! Check connection (ADR-0038; app-socket.md, "Check connection"): a short
//! request with one test tool through the saved provider's adapter. It
//! reports `works`, `no_tool_calls`, `key_refused` or `unreachable`; a
//! `no_tool_calls` keeps the Assistant off (`tools_unsupported`) until a
//! later check works or the provider, address or model changes.
//!
//! A person's route only. It does not touch the conversation, runs no tool
//! of the tool layer (the test tool's call is never run, only its
//! arguments read) and needs no grant. Its usage counts toward the month.

use std::collections::VecDeque;
use std::sync::Arc;

use refab_protocol::Secret;
use serde_json::json;

use super::model::{Model, ModelError, ModelMessage, ModelRequest, ModelResponse, ModelTool, Role};
use super::store::{self, CheckRecord, Provider};
use super::{Assistant, lock, net};
use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::error::ServiceError;
use crate::principal::Person;

/// The test tool's name.
pub const TOOL: &str = "refab_connection_check";
/// The check's system prompt.
pub const SYSTEM: &str =
    "This is a connection test. Call the tool refab_connection_check once, with {\"ok\": true}.";
/// The check's one user message.
pub const USER: &str = "Run the connection test.";
/// The check's `max_tokens`.
pub const MAX_TOKENS: u32 = 1024;
/// At most this many checks a minute.
pub const PER_MINUTE: usize = 6;

/// `works`.
pub const WORKS: &str = "works";
/// `no_tool_calls`.
pub const NO_TOOL_CALLS: &str = "no_tool_calls";
/// `key_refused`.
pub const KEY_REFUSED: &str = "key_refused";
/// `unreachable`.
pub const UNREACHABLE: &str = "unreachable";

/// The one test tool, and nothing else.
pub fn tool() -> ModelTool {
    ModelTool {
        name: TOOL.into(),
        description: "Reports that tool calls work. Call it once with {\"ok\": true}.".into(),
        input_schema: json!({
            "type": "object",
            "properties": {"ok": {"type": "boolean"}},
            "required": ["ok"],
            "additionalProperties": false
        }),
    }
}

/// The check's request for `model`.
pub fn request(model: &str, with_tool: bool) -> ModelRequest {
    ModelRequest {
        model: model.to_owned(),
        max_tokens: MAX_TOKENS,
        system: SYSTEM.into(),
        messages: vec![ModelMessage {
            role: Role::User,
            content: vec![json!({"type": "text", "text": USER})],
        }],
        tools: if with_tool { vec![tool()] } else { Vec::new() },
    }
}

/// Whether one runs, and when the recent ones began (Unix seconds).
#[derive(Default)]
pub struct Gate {
    running: bool,
    recent: VecDeque<i64>,
}

/// Why a check was not run (`409` or `429`).
#[derive(Debug)]
pub enum NotRun {
    /// The provider is `none`.
    TurnedOff,
    /// This month's cap is reached.
    UsageCapReached,
    /// Another check runs.
    Running,
    /// More than 6 in a minute.
    RateLimited,
    /// Anything else.
    Service(ServiceError),
}

impl From<ServiceError> for NotRun {
    fn from(e: ServiceError) -> Self {
        NotRun::Service(e)
    }
}

/// What a response shows: the test call (works), another call or a
/// malformed one, or only text.
enum Seen {
    Works,
    BadToolCall,
    NoToolCall,
}

fn seen(res: &ModelResponse) -> Seen {
    let calls = res.tool_uses();
    if calls
        .iter()
        .any(|c| c.name == TOOL && !c.unreadable && c.input.is_object())
    {
        Seen::Works
    } else if calls.is_empty() {
        Seen::NoToolCall
    } else {
        Seen::BadToolCall
    }
}

/// The line for an `unreachable` detail.
pub fn unreachable_line(detail: &str) -> &'static str {
    match detail {
        "address_not_allowed" => "Refab uses http only on this PC or your local network.",
        "dns" => "The name wasn't found.",
        "connect" => "Nothing answered.",
        "tls" => "This PC doesn't trust its certificate.",
        "timeout" => "It took too long.",
        "redirect" => "It redirected, and Refab doesn't follow.",
        "not_found" => "It has no such model or API.",
        "rate_limited" => "It's busy. Try again later.",
        "server_error" => "It had an error.",
        "rejected" => "It refused the request.",
        _ => "Its answer wasn't a model's.",
    }
}

/// The outcome, detail and message for a failure.
fn failed(e: &ModelError) -> (&'static str, &'static str, String) {
    match e {
        ModelError::Unauthorized { key_sent: true } => {
            (KEY_REFUSED, "unauthorized", "The key was refused.".into())
        }
        ModelError::Unauthorized { key_sent: false } => {
            (KEY_REFUSED, "no_key", "This address needs a key.".into())
        }
        ModelError::Unreachable(u) => (
            UNREACHABLE,
            u.code(),
            format!("Can't reach the address. {}", unreachable_line(u.code())),
        ),
        ModelError::Rejected { .. } => (
            UNREACHABLE,
            "rejected",
            format!("Can't reach the address. {}", unreachable_line("rejected")),
        ),
    }
}

const NO_TOOLS_MESSAGE: &str =
    "Reached, but this model can't use tools. Choose a model that supports tool calling.";

impl Assistant {
    /// Run Check connection on the saved settings, for `person`.
    pub async fn check_connection(&self, person: &Person) -> Result<CheckRecord, NotRun> {
        let settings = store::settings(&self.app.db).await?;
        if settings.provider == Provider::None {
            return Err(NotRun::TurnedOff);
        }
        let now = self.app.clock.now();
        let used = store::usage(&self.app.db, &store::month(now)).await?;
        if used >= settings.monthly_cap_tokens {
            return Err(NotRun::UsageCapReached);
        }
        {
            let mut gate = lock(&self.checks);
            if gate.running {
                return Err(NotRun::Running);
            }
            let t = now.unix_seconds();
            while gate.recent.front().is_some_and(|s| t - s >= 60) {
                gate.recent.pop_front();
            }
            if gate.recent.len() >= PER_MINUTE {
                return Err(NotRun::RateLimited);
            }
            gate.recent.push_back(t);
            gate.running = true;
        }
        let result = self.run_check(&settings).await;
        lock(&self.checks).running = false;
        let (outcome, detail, message) = result?;
        let record = CheckRecord {
            outcome: outcome.into(),
            detail: detail.map(str::to_owned),
            message,
            at: self.app.clock.now(),
            provider: settings.provider,
            base_url: settings.target().1.map(str::to_owned),
            model: settings.model.clone(),
        };
        // Kept only if the settings it checked are still the saved ones.
        let still = store::settings(&self.app.db).await?;
        if still.target() == settings.target() {
            store::save_check(&self.app.db, &record).await?;
        }
        activity::record_alone(
            &self.app.db,
            Entry::new(ActorRef::from(person), "assistant.checked", Outcome::Ok)
                .subject("assistant")
                .detail(json!({
                    "outcome": record.outcome,
                    "detail": record.detail,
                    "provider": record.provider,
                    "base_url": record.base_url,
                    "model": record.model,
                })),
        )
        .await
        .map_err(ServiceError::from)?;
        self.settings_changed().await;
        Ok(record)
    }

    /// The check itself: `(outcome, detail, message)`.
    async fn run_check(
        &self,
        settings: &store::Settings,
    ) -> Result<(&'static str, Option<&'static str>, String), ServiceError> {
        let (model, key): (Arc<dyn Model>, Option<Secret>) = match settings.provider {
            Provider::Anthropic => {
                match self.key_for(settings).await {
                    Ok(key) => (self.providers.anthropic_check.clone(), key),
                    // No key: nothing is sent.
                    Err(_) => {
                        return Ok((
                            KEY_REFUSED,
                            Some("no_key"),
                            "This address needs a key.".into(),
                        ));
                    }
                }
            }
            _ => {
                let Some(base) = settings.base_url.as_deref() else {
                    return Ok((
                        UNREACHABLE,
                        Some("address_not_allowed"),
                        format!(
                            "Can't reach the address. {}",
                            unreachable_line("address_not_allowed")
                        ),
                    ));
                };
                let Some(m) = self.providers.openai(base, net::CHECK_TIMEOUT) else {
                    return Ok((
                        UNREACHABLE,
                        Some("tls"),
                        format!("Can't reach the address. {}", unreachable_line("tls")),
                    ));
                };
                // A key stored for another origin is not sent.
                let key = crate::secrets::bound::get(&*self.app.secrets)
                    .await
                    .map_err(|e| ServiceError::Unavailable(e.to_string()))?
                    .and_then(|b| b.for_origin(settings.origin().as_deref()).cloned());
                (Arc::new(m), key)
            }
        };
        let with_tool = request(&settings.model, true);
        for _ in 0..2 {
            let res = match model.send_with(key.as_ref(), &with_tool).await {
                Ok(res) => res,
                Err(ModelError::Rejected {
                    status: 400 | 422, ..
                }) => {
                    // Does it answer without tools? Then it refused them.
                    let bare = request(&settings.model, false);
                    return Ok(match model.send_with(key.as_ref(), &bare).await {
                        Ok(res) => {
                            self.count(&*model, &bare, &res).await?;
                            (
                                NO_TOOL_CALLS,
                                Some("tools_refused"),
                                NO_TOOLS_MESSAGE.into(),
                            )
                        }
                        Err(_) => {
                            let (o, d, m) = failed(&ModelError::Rejected {
                                status: 400,
                                code: None,
                            });
                            (o, Some(d), m)
                        }
                    });
                }
                Err(e) => {
                    let (o, d, m) = failed(&e);
                    return Ok((o, Some(d), m));
                }
            };
            self.count(&*model, &with_tool, &res).await?;
            match seen(&res) {
                Seen::Works => {
                    return Ok((
                        WORKS,
                        None,
                        "Works. The model can use Refab's tools.".into(),
                    ));
                }
                Seen::BadToolCall => {
                    return Ok((
                        NO_TOOL_CALLS,
                        Some("bad_tool_call"),
                        NO_TOOLS_MESSAGE.into(),
                    ));
                }
                // Text only: one more try.
                Seen::NoToolCall => {}
            }
        }
        Ok((NO_TOOL_CALLS, Some("no_tool_call"), NO_TOOLS_MESSAGE.into()))
    }
}
