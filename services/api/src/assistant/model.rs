//! The model behind the Assistant, behind one trait ([`Model`]): the real
//! Claude Messages API ([`super::claude::ClaudeModel`]) in the server, a
//! scripted fake in tests (no network in CI).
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

/// One message of the conversation: the model API's content blocks.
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

/// Token counts the model API reports for one response.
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
}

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
            })
        })
        .collect()
}

/// Why the model could not answer. Messages never hold the API key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelError {
    /// Not reached, timed out, rate-limited, overloaded or a server error:
    /// try again later.
    Unreachable(String),
    /// The model API refused the key (401/403).
    Unauthorized,
    /// The model API refused the request itself (another 4xx).
    Rejected(String),
}

impl std::fmt::Display for ModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ModelError::Unreachable(why) => write!(f, "the model API is unreachable: {why}"),
            ModelError::Unauthorized => f.write_str("the model API refused the API key"),
            ModelError::Rejected(why) => write!(f, "the model API refused the request: {why}"),
        }
    }
}

impl std::error::Error for ModelError {}

/// A model the Assistant can talk to.
#[async_trait]
pub trait Model: Send + Sync + 'static {
    /// Send one request with the user's own `api_key`.
    async fn send(
        &self,
        api_key: &Secret,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelError>;
}

/// A model that is never reachable: used when the real client cannot be
/// built on this PC (no trust store), so the Assistant reports
/// `model_unreachable` instead of failing to start.
pub struct NoModel(pub String);

#[async_trait]
impl Model for NoModel {
    async fn send(&self, _key: &Secret, _req: &ModelRequest) -> Result<ModelResponse, ModelError> {
        Err(ModelError::Unreachable(self.0.clone()))
    }
}
