//! The real model: the Claude Messages API (`POST /v1/messages`) over HTTPS,
//! with the user's own API key (ADR-0028).
//!
//! TLS is rustls with the `ring` provider and the operating system's trust
//! store (rustls-platform-verifier), as in the bridge. The key goes only in
//! the `x-api-key` header, marked sensitive; it is never in the body, never
//! in an error, never logged. Errors carry the status and the API's error
//! type only, never a URL, header or body.
//!
//! Requests are not streamed: the Assistant sends whole replies to the app
//! (`assistant.text`), and `max_tokens` is small enough (see
//! [`super::Limits`]) for a plain request.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use refab_protocol::Secret;
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderValue};
use rustls_platform_verifier::BuilderVerifierExt;
use serde::Deserialize;
use serde_json::{Value, json};

use super::model::{Model, ModelError, ModelRequest, ModelResponse, Usage};

/// The Claude API.
pub const API_BASE: &str = "https://api.anthropic.com";
/// The API version this client speaks.
pub const API_VERSION: &str = "2026-10-21";
/// The beta that lets the API retry a declined request on a fallback model.
pub const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);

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

/// The JSON body for `request`: the request itself plus the transport
/// settings (automatic prompt caching, effort, refusal fallback). It holds
/// nothing the request does not, and never the key.
pub fn request_body(request: &ModelRequest, fallbacks: bool) -> Value {
    let mut body = serde_json::to_value(request).unwrap_or(Value::Null);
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

/// The TLS settings: rustls, `ring`, the OS trust store.
fn tls_config() -> Result<rustls::ClientConfig, rustls::Error> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    Ok(rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_platform_verifier()?
        .with_no_client_auth())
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
        Self::build(API_BASE, false)
    }

    /// A client for `base` that ignores proxy settings: tests point it at a
    /// fake model API on 127.0.0.1.
    pub fn with_base(base: &str) -> Result<Self, String> {
        Self::build(base, true)
    }

    fn build(base: &str, no_proxy: bool) -> Result<Self, String> {
        let tls = tls_config().map_err(|e| e.to_string())?;
        let mut builder = reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT);
        if no_proxy {
            builder = builder.no_proxy();
        }
        let http = builder.build().map_err(|e| e.without_url().to_string())?;
        Ok(ClaudeModel {
            http,
            base: base.trim_end_matches('/').to_owned(),
            fallbacks: AtomicBool::new(true),
        })
    }

    fn headers(api_key: &Secret, fallbacks: bool) -> Result<HeaderMap, ModelError> {
        let mut headers = HeaderMap::new();
        let mut key =
            HeaderValue::from_str(api_key.expose()).map_err(|_| ModelError::Unauthorized)?;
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
            .map_err(|e| Failure::Model(ModelError::Rejected(e.to_string())))?;
        let res = self
            .http
            .post(format!("{}/v1/messages", self.base))
            .headers(Self::headers(api_key, use_fallbacks).map_err(Failure::Model)?)
            .body(body)
            .send()
            .await
            .map_err(|e| Failure::Model(ModelError::Unreachable(e.without_url().to_string())))?;
        let status = res.status().as_u16();
        let bytes = res
            .bytes()
            .await
            .map_err(|e| Failure::Model(ModelError::Unreachable(e.without_url().to_string())))?;
        if (200..300).contains(&status) {
            let parsed: WireResponse = serde_json::from_slice(&bytes).map_err(|_| {
                Failure::Model(ModelError::Unreachable(
                    "the model API's answer did not parse".into(),
                ))
            })?;
            return Ok(ModelResponse {
                content: parsed.content,
                stop_reason: parsed.stop_reason,
                usage: parsed.usage.unwrap_or_default(),
            });
        }
        let error: Option<WireError> = serde_json::from_slice::<WireErrorBody>(&bytes)
            .ok()
            .map(|b| b.error);
        let kind = error
            .as_ref()
            .map_or_else(|| "unknown".to_owned(), |e| e.kind.clone());
        tracing::warn!(
            target: "refab_api::assistant",
            status,
            error_type = %kind,
            "the model API refused a request"
        );
        Err(match status {
            401 | 403 => Failure::Model(ModelError::Unauthorized),
            408 | 409 | 429 | 500..=599 => {
                Failure::Model(ModelError::Unreachable(format!("HTTP {status} ({kind})")))
            }
            400 if use_fallbacks
                && error.as_ref().is_some_and(|e| {
                    e.message.contains("anthropic-beta") || e.message.contains("fallbacks")
                }) =>
            {
                Failure::FallbacksRefused
            }
            _ => Failure::Model(ModelError::Rejected(format!(
                "HTTP {status} ({kind}): {}",
                error
                    .map(|e| e.message.chars().take(300).collect::<String>())
                    .unwrap_or_default()
            ))),
        })
    }
}

enum Failure {
    Model(ModelError),
    /// The account does not take the fallback beta: send again without it.
    FallbacksRefused,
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

#[derive(Deserialize)]
struct WireErrorBody {
    error: WireError,
}

#[derive(Deserialize)]
struct WireError {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    message: String,
}

#[async_trait]
impl Model for ClaudeModel {
    async fn send(
        &self,
        api_key: &Secret,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelError> {
        let fallbacks = self.fallbacks.load(Ordering::Relaxed);
        match self.post(api_key, request, fallbacks).await {
            Ok(res) => Ok(res),
            Err(Failure::Model(e)) => Err(e),
            Err(Failure::FallbacksRefused) => {
                self.fallbacks.store(false, Ordering::Relaxed);
                match self.post(api_key, request, false).await {
                    Ok(res) => Ok(res),
                    Err(Failure::Model(e)) => Err(e),
                    Err(Failure::FallbacksRefused) => Err(ModelError::Rejected(
                        "the model API refused the request".into(),
                    )),
                }
            }
        }
    }
}
