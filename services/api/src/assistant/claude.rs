//! The Anthropic adapter: the Claude Messages API (`POST /v1/messages`) over
//! HTTPS, with the user's own key (ADR-0028, ADR-0038; app-socket.md, "The
//! Anthropic adapter").
//!
//! TLS is rustls with the `ring` provider and the operating system's trust
//! store (rustls-platform-verifier), as in the bridge. The key goes only in
//! the `x-api-key` header, marked sensitive; it is never in the body, never
//! in an error, never logged. No redirect is followed, no proxy is used.
//! Errors carry the status and the API's error type only, never a URL, a
//! header or the API's error text (it may echo a key or the prompt).
//!
//! Requests are not streamed: the Assistant sends whole replies to the app
//! (`assistant.text`), and `max_tokens` is small enough (see
//! [`super::Limits`]) for a plain request.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use refab_protocol::Secret;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use serde::Deserialize;
use serde_json::{Value, json};

use super::model::{
    Model, ModelError, ModelRequest, ModelResponse, UNREADABLE, Unreach, Usage, safe_code,
};
use super::net;

/// The Claude API.
pub const API_BASE: &str = "https://api.anthropic.com";
/// The API version this client speaks.
pub const API_VERSION: &str = "2026-10-21";
/// The beta that lets the API retry a declined request on a fallback model.
pub const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

/// Does this model take `output_config.effort`? (Current Claude models do;
/// an unknown model ID gets no effort field.)
fn supports_effort(model: &str) -> bool {
    [
        "claude-sonnet-5",
        "claude-opus-5",
        "claude-opus-4-8",
        "claude-opus-4-7",
        "claude-opus-4-6",
        "claude-sonnet-4-6",
        "claude-haiku-5",
        "claude-fable-",
        "claude-mythos-",
    ]
    .iter()
    .any(|p| model.starts_with(p))
}

/// Does this model take server-side refusal fallbacks (`fallbacks:
/// "default"`)?
fn supports_fallbacks(model: &str) -> bool {
    [
        "claude-sonnet-5-5",
        "claude-opus-5-5",
        "claude-opus-5",
        "claude-fable-5-1",
        "claude-fable-5-2",
    ]
    .contains(&model)
}

/// A `tool_use` block as the Messages API takes it: the OpenAI-compatible
/// adapter's mark on an unreadable call is left out.
fn clean_block(block: &Value) -> Value {
    if block["type"] == "tool_use" && block.get(UNREADABLE).is_some() {
        let mut b = block.clone();
        if let Some(o) = b.as_object_mut() {
            o.remove(UNREADABLE);
        }
        return b;
    }
    block.clone()
}

/// The JSON body for `request`: the request itself plus the transport
/// settings (automatic prompt caching, effort, refusal fallback). It holds
/// nothing the request does not, and never the key.
pub fn request_body(request: &ModelRequest, fallbacks: bool) -> Value {
    let mut body = serde_json::to_value(request).unwrap_or(Value::Null);
    if let Some(messages) = body["messages"].as_array_mut() {
        for m in messages {
            if let Some(content) = m["content"].as_array_mut() {
                for b in content.iter_mut() {
                    *b = clean_block(b);
                }
            }
        }
    }
    body["cache_control"] = json!({"type": "ephemeral"});
    if supports_effort(&request.model) {
        // A chat that runs tools: `low` keeps replies quick (the Claude
        // Sonnet 5.5 starting point for chat).
        body["output_config"] = json!({"effort": "low"});
    }
    if fallbacks && supports_fallbacks(&request.model) {
        body["fallbacks"] = json!("default");
    }
    body
}

/// The Claude Messages API client.
pub struct ClaudeModel {
    http: reqwest::Client,
    base: String,
    /// Whether to ask for refusal fallbacks; turned off for good if the
    /// account refuses the beta.
    fallbacks: AtomicBool,
}

impl ClaudeModel {
    /// A client for the Claude API.
    pub fn new() -> Result<Self, String> {
        Self::build(API_BASE, net::REQUEST_TIMEOUT)
    }

    /// A client for the Claude API with Check connection's time limit.
    pub fn for_check() -> Result<Self, String> {
        Self::build(API_BASE, net::CHECK_TIMEOUT)
    }

    /// A client for `base`: tests point it at a fake model API on
    /// 127.0.0.1.
    pub fn with_base(base: &str) -> Result<Self, String> {
        Self::build(base, net::REQUEST_TIMEOUT)
    }

    fn build(base: &str, timeout: Duration) -> Result<Self, String> {
        let tls = net::tls_config().map_err(|e| e.to_string())?;
        let http = net::builder(tls, timeout)
            .build()
            .map_err(|e| e.without_url().to_string())?;
        Ok(ClaudeModel {
            http,
            base: base.trim_end_matches('/').to_owned(),
            fallbacks: AtomicBool::new(true),
        })
    }

    fn headers(api_key: &Secret, fallbacks: bool) -> Result<HeaderMap, ModelError> {
        let mut headers = HeaderMap::new();
        let mut key = HeaderValue::from_str(api_key.expose())
            .map_err(|_| ModelError::Unauthorized { key_sent: false })?;
        key.set_sensitive(true);
        headers.insert("x-api-key", key);
        headers.insert("anthropic-version", HeaderValue::from_static(API_VERSION));
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        if fallbacks {
            headers.insert("anthropic-beta", HeaderValue::from_static(FALLBACK_BETA));
        }
        Ok(headers)
    }

    async fn post(
        &self,
        api_key: &Secret,
        request: &ModelRequest,
        fallbacks: bool,
    ) -> Result<ModelResponse, Failure> {
        let use_fallbacks = fallbacks && supports_fallbacks(&request.model);
        let body = serde_json::to_vec(&request_body(request, use_fallbacks))
            .map_err(|_| Failure::Model(ModelError::Unreachable(Unreach::BadResponse)))?;
        let mut res = self
            .http
            .post(format!("{}/v1/messages", self.base))
            .headers(Self::headers(api_key, use_fallbacks).map_err(Failure::Model)?)
            .body(body)
            .send()
            .await
            .map_err(|e| Failure::Model(ModelError::Unreachable(net::classify(&e))))?;
        let status = res.status().as_u16();
        if (300..400).contains(&status) {
            tracing::warn!(target: "refab_api::assistant", status, "the model API redirected; not followed");
            return Err(Failure::Model(ModelError::Unreachable(Unreach::Redirect)));
        }
        if (200..300).contains(&status) {
            let bytes = net::read_body(&mut res, net::MAX_BODY)
                .await
                .map_err(|u| Failure::Model(ModelError::Unreachable(u)))?;
            let parsed: WireResponse = serde_json::from_slice(&bytes)
                .map_err(|_| Failure::Model(ModelError::Unreachable(Unreach::BadResponse)))?;
            return Ok(ModelResponse {
                content: parsed.content,
                stop_reason: parsed.stop_reason,
                usage: parsed.usage.unwrap_or_default(),
            });
        }
        let bytes = net::read_error_body(&mut res, net::MAX_ERROR_BODY).await;
        let error: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let code = safe_code(&error["error"]["type"]);
        tracing::warn!(
            target: "refab_api::assistant",
            status,
            error_type = code.as_deref().unwrap_or("unknown"),
            "the model API refused a request"
        );
        // Read, never kept: whether the refusal names the fallback beta, or
        // a thinking block that does not belong to this conversation.
        let message = error["error"]["message"].as_str().unwrap_or("");
        let names_beta = message.contains("anthropic-beta") || message.contains("fallbacks");
        let thinking_mismatch = is_thinking_mismatch(message);
        Err(match status {
            401 | 403 => Failure::Model(ModelError::Unauthorized { key_sent: true }),
            408 => Failure::Model(ModelError::Unreachable(Unreach::Timeout)),
            409 | 429 => Failure::Model(ModelError::Unreachable(Unreach::RateLimited)),
            500..=599 => Failure::Model(ModelError::Unreachable(Unreach::ServerError)),
            400 if use_fallbacks && names_beta => Failure::FallbacksRefused,
            400 if thinking_mismatch && has_thinking(request) => {
                Failure::ThinkingMismatch(ModelError::Rejected { status, code })
            }
            _ => Failure::Model(ModelError::Rejected { status, code }),
        })
    }
}

enum Failure {
    Model(ModelError),
    /// The account does not take the fallback beta: send again without it.
    FallbacksRefused,
    /// A `thinking` block in the history does not belong to this
    /// conversation (its signature does not check, e.g. after a change of
    /// key or model): send again once without the thinking blocks. The
    /// error is what a second failure answers.
    ThinkingMismatch(ModelError),
}

/// Does a `400`'s message say a thinking block does not belong here? The
/// message is only read for this, never kept or logged.
fn is_thinking_mismatch(message: &str) -> bool {
    let m = message.to_ascii_lowercase();
    m.contains("thinking")
        && (m.contains("signature") || m.contains("does not belong") || m.contains("conversation"))
}

fn is_thinking(block: &Value) -> bool {
    matches!(
        block["type"].as_str(),
        Some("thinking" | "redacted_thinking")
    )
}

/// Does the request's history hold a thinking block?
fn has_thinking(request: &ModelRequest) -> bool {
    request
        .messages
        .iter()
        .any(|m| m.content.iter().any(is_thinking))
}

/// `request` with every thinking block left out of the history sent. A
/// message left empty by it is dropped (the API takes no empty message).
pub fn without_thinking(request: &ModelRequest) -> ModelRequest {
    let mut out = request.clone();
    for m in &mut out.messages {
        m.content.retain(|b| !is_thinking(b));
    }
    out.messages.retain(|m| !m.content.is_empty());
    out
}

#[derive(Deserialize)]
struct WireResponse {
    #[serde(default)]
    content: Vec<Value>,
    #[serde(default)]
    stop_reason: Option<String>,
    #[serde(default)]
    usage: Option<Usage>,
}

#[async_trait]
impl Model for ClaudeModel {
    async fn send(
        &self,
        api_key: &Secret,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelError> {
        // At most one resend for each cause: the fallback beta refused (then
        // never asked for again), and a thinking block that does not belong
        // to this conversation (app-socket.md, "The Anthropic adapter").
        let mut stripped: Option<ModelRequest> = None;
        let mut beta_retried = false;
        loop {
            let fallbacks = self.fallbacks.load(Ordering::Relaxed);
            let sent = stripped.as_ref().unwrap_or(request);
            match self.post(api_key, sent, fallbacks).await {
                Ok(res) => return Ok(res),
                Err(Failure::Model(e)) => return Err(e),
                Err(Failure::FallbacksRefused) if !beta_retried => {
                    beta_retried = true;
                    self.fallbacks.store(false, Ordering::Relaxed);
                }
                Err(Failure::FallbacksRefused) => {
                    return Err(ModelError::Rejected {
                        status: 400,
                        code: None,
                    });
                }
                Err(Failure::ThinkingMismatch(e)) => {
                    if stripped.is_some() {
                        return Err(e);
                    }
                    tracing::info!(
                        target: "refab_api::assistant",
                        "a thinking block did not belong to this conversation; sending once more without thinking blocks"
                    );
                    stripped = Some(without_thinking(request));
                }
            }
        }
    }

    fn body_chars(&self, request: &ModelRequest) -> usize {
        request_body(request, false).to_string().chars().count()
    }
}
