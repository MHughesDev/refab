//! The model behind the Assistant, behind one trait ([`Model`]): one adapter
//! per provider (ADR-0038; app-socket.md, "Model providers"): the Claude
//! Messages API ([`super::claude::ClaudeModel`]) and Chat Completions
//! ([`super::openai::OpenAiModel`]) in the server, a scripted fake in tests
//! (no network in CI). Adapters only translate; neither decides anything.
//!
//! A [`ModelRequest`] is exactly what the model sees: the system prompt, the
//! conversation and the tool definitions. The API key is a separate argument
//! of [`Model::send`] and is never part of a request, so a test that records
//! every request proves no secret reaches the model's context.

use async_trait::async_trait;
use refab_protocol::Secret;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The default model (configuration.md, "Assistant").
pub const DEFAULT_MODEL: &str = "claude-sonnet-5-5";

/// One tool as the model sees it: exactly a tool layer definition's name,
/// description and input schema.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ModelTool {
    /// The tool's name.
    pub name: String,
    /// What it does.
    pub description: String,
    /// JSON Schema of its input.
    pub input_schema: Value,
}

/// Who wrote a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// A person, tool results, notes.
    User,
    /// The model.
    Assistant,
}

/// One message of the conversation: the server's own content blocks
/// (`text`, `tool_use`, `tool_result`, `thinking`).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ModelMessage {
    /// Who wrote it.
    pub role: Role,
    /// Content blocks (`text`, `tool_use`, `tool_result`, `thinking`, …).
    pub content: Vec<Value>,
}

/// Everything the model is given for one step.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ModelRequest {
    /// The model ID.
    pub model: String,
    /// The most tokens it may write in this step.
    pub max_tokens: u32,
    /// The system prompt (fixed, so the cached prefix stays valid).
    pub system: String,
    /// The conversation.
    pub messages: Vec<ModelMessage>,
    /// The tools: exactly the tool layer's, in registry order (none for a
    /// summary).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ModelTool>,
}

/// Token counts the model API reports for one response. A count the
/// provider did not report is `None` (the server then estimates it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Usage {
    /// Uncached input tokens.
    #[serde(default)]
    pub input_tokens: Option<u64>,
    /// Output tokens (thinking included).
    #[serde(default)]
    pub output_tokens: Option<u64>,
    /// Input tokens written to the prompt cache.
    #[serde(default)]
    pub cache_creation_input_tokens: Option<u64>,
    /// Input tokens read from the prompt cache.
    #[serde(default)]
    pub cache_read_input_tokens: Option<u64>,
}

impl Usage {
    /// Input, output, cache-write and cache-read tokens alike (the meter's
    /// unit, configuration.md "Assistant").
    pub fn total(&self) -> u64 {
        [
            self.input_tokens,
            self.output_tokens,
            self.cache_creation_input_tokens,
            self.cache_read_input_tokens,
        ]
        .iter()
        .map(|t| t.unwrap_or(0))
        .fold(0u64, u64::saturating_add)
    }
}

/// A tool call the model asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct ToolUse {
    /// The call's ID, repeated in its result.
    pub id: String,
    /// The tool.
    pub name: String,
    /// Its input.
    pub input: Value,
    /// The provider sent a call that could not be read (no name, or
    /// arguments that are not a JSON object): it is never run.
    pub unreadable: bool,
}

/// The mark the OpenAI-compatible adapter puts on a `tool_use` block it
/// could not read. The Anthropic adapter strips it before sending.
pub const UNREADABLE: &str = "refab_unreadable";

/// One model response.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelResponse {
    /// Content blocks, as returned (kept whole, thinking included, so they
    /// go back to the model unchanged).
    pub content: Vec<Value>,
    /// `end_turn`, `tool_use`, `max_tokens`, `refusal`, …
    pub stop_reason: Option<String>,
    /// Token counts.
    pub usage: Usage,
}

impl ModelResponse {
    /// The text blocks' text, in order (empty ones skipped).
    pub fn texts(&self) -> Vec<String> {
        self.content
            .iter()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .filter(|t| !t.trim().is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// The tool calls, in order.
    pub fn tool_uses(&self) -> Vec<ToolUse> {
        tool_uses(&self.content)
    }

    /// Did the model decline (`stop_reason: refusal`)?
    pub fn refused(&self) -> bool {
        self.stop_reason.as_deref() == Some("refusal")
    }

    /// Was the reply cut off at `max_tokens`?
    pub fn cut_off(&self) -> bool {
        self.stop_reason.as_deref() == Some("max_tokens")
    }

    /// Characters of the reply's text and of its tool calls' names and
    /// arguments: what an output estimate counts (app-socket.md, "Usage
    /// meter").
    pub fn output_chars(&self) -> usize {
        self.content
            .iter()
            .map(|b| match b["type"].as_str() {
                Some("text") => b["text"].as_str().map_or(0, |t| t.chars().count()),
                Some("tool_use") => {
                    b["name"].as_str().map_or(0, |n| n.chars().count())
                        + b.get("input").map_or(0, |i| i.to_string().chars().count())
                }
                _ => 0,
            })
            .sum()
    }
}

/// The `tool_use` blocks of `content`.
pub fn tool_uses(content: &[Value]) -> Vec<ToolUse> {
    content
        .iter()
        .filter(|b| b["type"] == "tool_use")
        .filter_map(|b| {
            Some(ToolUse {
                id: b["id"].as_str()?.to_owned(),
                name: b["name"].as_str()?.to_owned(),
                input: b.get("input").cloned().unwrap_or(Value::Null),
                unreadable: b[UNREADABLE] == true,
            })
        })
        .collect()
}

/// Why a model could not be reached or did not answer as a model: the
/// Assistant's `model_unreachable`, and Check connection's `detail`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unreach {
    /// The address rules refuse the address; nothing was sent.
    AddressNotAllowed,
    /// The name was not found.
    Dns,
    /// Nothing answered.
    Connect,
    /// The TLS handshake failed (an untrusted certificate, …).
    Tls,
    /// It took too long (or 408).
    Timeout,
    /// A 3xx: never followed.
    Redirect,
    /// 404: no such model or API at the address.
    NotFound,
    /// 429 (or 409): busy.
    RateLimited,
    /// 5xx.
    ServerError,
    /// The answer was not a model response.
    BadResponse,
}

impl Unreach {
    /// The `detail` code.
    pub fn code(self) -> &'static str {
        match self {
            Unreach::AddressNotAllowed => "address_not_allowed",
            Unreach::Dns => "dns",
            Unreach::Connect => "connect",
            Unreach::Tls => "tls",
            Unreach::Timeout => "timeout",
            Unreach::Redirect => "redirect",
            Unreach::NotFound => "not_found",
            Unreach::RateLimited => "rate_limited",
            Unreach::ServerError => "server_error",
            Unreach::BadResponse => "bad_response",
        }
    }
}

/// Why the model could not answer. It carries codes and an HTTP status
/// only: never a key, a URL, a header or anything of a provider's error
/// text (some providers echo the key or the prompt in it; ADR-0038).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelError {
    /// Not reached, timed out, redirected, rate-limited, overloaded, a
    /// server error, or not a model's answer: try again later.
    Unreachable(Unreach),
    /// The provider refused the key, or asked for one (401/403).
    Unauthorized {
        /// Whether a key was sent.
        key_sent: bool,
    },
    /// The provider refused the request itself (another 4xx), with its
    /// `error.type` or `error.code` (at most 64 of `A-Z a-z 0-9 _ . -`).
    Rejected {
        /// The HTTP status.
        status: u16,
        /// The provider's error type or code, if any.
        code: Option<String>,
    },
}

impl std::fmt::Display for ModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ModelError::Unreachable(why) => {
                write!(f, "the model API is unreachable ({})", why.code())
            }
            ModelError::Unauthorized { key_sent: true } => {
                f.write_str("the model API refused the API key")
            }
            ModelError::Unauthorized { key_sent: false } => {
                f.write_str("the model API needs an API key")
            }
            ModelError::Rejected { status, code } => write!(
                f,
                "the model API refused the request (HTTP {status}, {})",
                code.as_deref().unwrap_or("no code")
            ),
        }
    }
}

impl std::error::Error for ModelError {}

/// A provider's error `type` or `code`, cut to what is safe to keep: at most
/// 64 of `A-Z a-z 0-9 _ . -`, else nothing.
pub fn safe_code(value: &Value) -> Option<String> {
    let s = match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return None,
    };
    let ok = (1..=64).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'));
    ok.then_some(s)
}

/// A model the Assistant can talk to: one provider's adapter.
#[async_trait]
pub trait Model: Send + Sync + 'static {
    /// Send one request with the user's own `api_key`.
    async fn send(
        &self,
        api_key: &Secret,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelError>;

    /// Send one request with the key bound to this endpoint, or none. A
    /// provider whose key is required never sends without one.
    async fn send_with(
        &self,
        api_key: Option<&Secret>,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelError> {
        match api_key {
            Some(key) => self.send(key, request).await,
            None => Err(ModelError::Unauthorized { key_sent: false }),
        }
    }

    /// Characters of the body this adapter sends for `request`: what an
    /// input estimate counts when the provider reports no usage.
    fn body_chars(&self, request: &ModelRequest) -> usize {
        serde_json::to_string(request).map_or(0, |s| s.chars().count())
    }
}

/// A model that is never reachable: used when the real client cannot be
/// built on this PC (no trust store), so the Assistant reports
/// `model_unreachable` instead of failing to start.
pub struct NoModel;

#[async_trait]
impl Model for NoModel {
    async fn send(&self, _key: &Secret, _req: &ModelRequest) -> Result<ModelResponse, ModelError> {
        Err(ModelError::Unreachable(Unreach::Tls))
    }

    async fn send_with(
        &self,
        _key: Option<&Secret>,
        _req: &ModelRequest,
    ) -> Result<ModelResponse, ModelError> {
        Err(ModelError::Unreachable(Unreach::Tls))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn provider_codes_are_kept_only_when_safe() {
        assert_eq!(
            safe_code(&json!("invalid_api_key")).as_deref(),
            Some("invalid_api_key")
        );
        assert_eq!(safe_code(&json!(401)).as_deref(), Some("401"));
        assert_eq!(safe_code(&json!("Incorrect key sk-abc...")), None);
        assert_eq!(safe_code(&json!("a".repeat(65))), None);
        assert_eq!(safe_code(&json!({"x": 1})), None);
    }
}
