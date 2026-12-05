//! The OpenAI-compatible adapter: Chat Completions with tool calls, at the
//! address the person chose (ADR-0038; app-socket.md, "The OpenAI-compatible
//! adapter"). One adapter covers OpenAI-style clouds (OpenAI, OpenRouter,
//! Together, Groq, …) and local servers (Ollama, LM Studio, vLLM,
//! llama.cpp's server).
//!
//! It only translates, both ways, between the server's own form
//! ([`ModelRequest`], [`ModelResponse`]) and the wire format; it decides
//! nothing about tools, scopes or cards.
//!
//! On every request the address rules are checked on what the host
//! resolves to ([`super::address::resolve`]), and the client connects only
//! to those addresses: it is built per request with exactly them and no
//! resolver of its own. No redirect is followed, no proxy used, no cookie
//! kept. The key, when one is stored for this origin, goes only in
//! `Authorization: Bearer`, marked sensitive; an error body is never logged
//! or kept beyond its `error.type` or `error.code`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use refab_protocol::Secret;
use reqwest::Url;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, USER_AGENT};
use serde_json::{Map, Value, json};

use super::address::{self, OwnListeners, Refused, Resolver};
use super::model::{
    Model, ModelError, ModelRequest, ModelResponse, Role, UNREADABLE, Unreach, Usage, safe_code,
};
use super::net;

/// What an error result's content starts with (Chat Completions has no
/// error flag).
pub const ERROR_PREFIX: &str = "ERROR: ";

/// The result fed back for a call that could not be read.
pub const UNREADABLE_RESULT: &str = "ERROR: The tool call could not be read (its arguments are not a JSON object). Nothing was run.";

/// The most model IDs the list of models returns.
pub const MAX_LISTED_MODELS: usize = 200;

fn texts_of(content: &[Value]) -> Vec<&str> {
    content
        .iter()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect()
}

/// The Chat Completions body for `request` (the request table of
/// app-socket.md). `completion_tokens`: send `max_completion_tokens` in
/// place of `max_tokens`.
pub fn request_body(request: &ModelRequest, completion_tokens: bool) -> Value {
    let mut messages = vec![json!({"role": "system", "content": request.system})];
    for m in &request.messages {
        match m.role {
            Role::User => {
                for b in m.content.iter().filter(|b| b["type"] == "tool_result") {
                    let text = match &b["content"] {
                        Value::String(s) => s.clone(),
                        Value::Array(parts) => texts_of(parts).join("\n\n"),
                        Value::Null => String::new(),
                        other => other.to_string(),
                    };
                    let content = if b["is_error"] == true && !text.starts_with(ERROR_PREFIX) {
                        format!("{ERROR_PREFIX}{text}")
                    } else {
                        text
                    };
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": b["tool_use_id"],
                        "content": content,
                    }));
                }
                let texts = texts_of(&m.content);
                if !texts.is_empty() {
                    messages.push(json!({"role": "user", "content": texts.join("\n\n")}));
                }
            }
            Role::Assistant => {
                let texts = texts_of(&m.content);
                let calls: Vec<Value> = m
                    .content
                    .iter()
                    .filter(|b| b["type"] == "tool_use")
                    .map(|b| {
                        let input = match b.get("input") {
                            Some(Value::Object(o)) => Value::Object(o.clone()),
                            _ => json!({}),
                        };
                        json!({
                            "id": b["id"],
                            "type": "function",
                            "function": {"name": b["name"], "arguments": input.to_string()},
                        })
                    })
                    .collect();
                if texts.is_empty() && calls.is_empty() {
                    // Only thinking blocks: nothing this provider takes.
                    continue;
                }
                let mut msg = json!({
                    "role": "assistant",
                    "content": if texts.is_empty() { Value::Null } else { json!(texts.join("\n\n")) },
                });
                if !calls.is_empty() {
                    msg["tool_calls"] = Value::Array(calls);
                }
                messages.push(msg);
            }
        }
    }
    let mut body = json!({
        "model": request.model,
        "messages": messages,
        "stream": false,
    });
    let limit = if completion_tokens {
        "max_completion_tokens"
    } else {
        "max_tokens"
    };
    body[limit] = json!(request.max_tokens);
    if !request.tools.is_empty() {
        body["tools"] = request
            .tools
            .iter()
            .map(|t| {
                json!({"type": "function", "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.input_schema,
                }})
            })
            .collect();
    }
    body
}

/// A count as reported: a non-negative integer, else none.
fn count(v: &Value) -> Option<u64> {
    v.as_u64()
}

/// The arguments of a call as an object, or `None` if they cannot be read.
fn arguments(v: Option<&Value>) -> Option<Map<String, Value>> {
    match v {
        Some(Value::Object(o)) => Some(o.clone()),
        Some(Value::String(s)) if s.trim().is_empty() => Some(Map::new()),
        Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
            Ok(Value::Object(o)) => Some(o),
            _ => None,
        },
        None | Some(Value::Null) => Some(Map::new()),
        _ => None,
    }
}

/// A Chat Completions answer in the server's form (the response table of
/// app-socket.md). `Err` when it is not a model response.
pub fn parse_response(bytes: &[u8]) -> Result<ModelResponse, Unreach> {
    let body: Value = serde_json::from_slice(bytes).map_err(|_| Unreach::BadResponse)?;
    if !body.is_object() || body.get("error").is_some_and(|e| !e.is_null()) {
        return Err(Unreach::BadResponse);
    }
    let choice = body["choices"].get(0).ok_or(Unreach::BadResponse)?;
    let message = choice.get("message").filter(|m| m.is_object());
    let message = message.ok_or(Unreach::BadResponse)?;
    let mut content = Vec::new();
    let text = match &message["content"] {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter(|p| p["type"] == "text" || p["type"].is_null())
            .filter_map(|p| p["text"].as_str())
            .collect::<String>(),
        _ => String::new(),
    };
    if !text.trim().is_empty() {
        content.push(json!({"type": "text", "text": text}));
    }
    let calls = message["tool_calls"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut ids: HashSet<String> = HashSet::new();
    let mut n = 0usize;
    for call in &calls {
        n += 1;
        let mut id = call["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("call_{n}"));
        while ids.contains(&id) {
            n += 1;
            id = format!("call_{n}");
        }
        ids.insert(id.clone());
        let function = &call["function"];
        let name = function["name"].as_str().filter(|s| !s.is_empty());
        match (name, arguments(function.get("arguments"))) {
            (Some(name), Some(input)) => content.push(json!({
                "type": "tool_use", "id": id, "name": name, "input": input,
            })),
            (name, _) => content.push(json!({
                "type": "tool_use", "id": id, "name": name.unwrap_or("unknown"),
                "input": {}, UNREADABLE: true,
            })),
        }
    }
    let has_calls = !calls.is_empty();
    let stop_reason = match choice["finish_reason"].as_str() {
        Some("stop") => "end_turn",
        Some("tool_calls") => "tool_use",
        Some("length") => "max_tokens",
        Some("content_filter") => "refusal",
        _ if has_calls => "tool_use",
        _ => "end_turn",
    };
    let u = &body["usage"];
    let input = count(&u["prompt_tokens"]).or_else(|| {
        // `total_tokens` alone is counted as input.
        if count(&u["completion_tokens"]).is_none() {
            count(&u["total_tokens"])
        } else {
            None
        }
    });
    Ok(ModelResponse {
        content,
        stop_reason: Some(stop_reason.to_owned()),
        usage: Usage {
            input_tokens: input,
            output_tokens: count(&u["completion_tokens"]),
            cache_creation_input_tokens: None,
            cache_read_input_tokens: None,
        },
    })
}

/// Does `model` fit `assistant.model`'s pattern for this provider (1–128 of
/// `A-Z a-z 0-9 . _ - : / @ +`)?
pub fn valid_model(model: &str) -> bool {
    (1..=128).contains(&model.len())
        && model
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-:/@+".contains(&c))
}

enum Failure {
    Model(ModelError),
    /// A 400 naming `max_tokens`: send again with `max_completion_tokens`.
    MaxTokensRefused,
}

/// The OpenAI-compatible client for one address.
pub struct OpenAiModel {
    base_url: String,
    resolver: Arc<dyn Resolver>,
    own: OwnListeners,
    tls: rustls::ClientConfig,
    timeout: Duration,
    /// Models this address takes only `max_completion_tokens` for (kept
    /// until the settings change, when a new client is made).
    completion_models: Mutex<HashSet<String>>,
}

impl OpenAiModel {
    /// A client for `base_url` (a saved address: already checked when it
    /// was saved, and checked again on every request).
    pub fn new(
        base_url: &str,
        resolver: Arc<dyn Resolver>,
        own: OwnListeners,
        timeout: Duration,
    ) -> Result<Self, String> {
        Ok(OpenAiModel {
            base_url: base_url.trim_end_matches('/').to_owned(),
            resolver,
            own,
            tls: net::tls_config().map_err(|e| e.to_string())?,
            timeout,
            completion_models: Mutex::default(),
        })
    }

    /// The address.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// A client that can reach `url`'s host only at its checked addresses.
    async fn client(&self, url: &Url) -> Result<reqwest::Client, ModelError> {
        let checked = address::resolve(url, &self.resolver, &self.own)
            .await
            .map_err(|r| {
                ModelError::Unreachable(match r {
                    Refused::Dns => Unreach::Dns,
                    Refused::NotAllowed => Unreach::AddressNotAllowed,
                })
            })?;
        let mut builder =
            net::builder(self.tls.clone(), self.timeout).dns_resolver(Arc::new(net::NoLookups));
        if let Some(name) = &checked.name {
            builder = builder.resolve_to_addrs(name, &checked.addrs);
        }
        builder
            .build()
            .map_err(|_| ModelError::Unreachable(Unreach::Connect))
    }

    fn headers(key: Option<&Secret>) -> Result<HeaderMap, ModelError> {
        let mut h = HeaderMap::new();
        h.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        h.insert(ACCEPT, HeaderValue::from_static("application/json"));
        if let Ok(ua) = HeaderValue::from_str(&net::user_agent()) {
            h.insert(USER_AGENT, ua);
        }
        if let Some(key) = key {
            let v = address::bearer(key.expose())
                .ok_or(ModelError::Unauthorized { key_sent: false })?;
            h.insert(AUTHORIZATION, v);
        }
        Ok(h)
    }

    fn url(&self, path: &str) -> Result<Url, ModelError> {
        Url::parse(&format!("{}{path}", self.base_url))
            .map_err(|_| ModelError::Unreachable(Unreach::AddressNotAllowed))
    }

    /// Map a non-2xx answer (its body read up to 64 KiB, only its type or
    /// code kept).
    async fn refusal(
        res: &mut reqwest::Response,
        key_sent: bool,
        completion_tokens: bool,
    ) -> Failure {
        let status = res.status().as_u16();
        if (300..400).contains(&status) {
            tracing::warn!(target: "refab_api::assistant", status, "the model endpoint redirected; not followed");
            return Failure::Model(ModelError::Unreachable(Unreach::Redirect));
        }
        let bytes = net::read_error_body(res, net::MAX_ERROR_BODY).await;
        let error: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let code =
            safe_code(&error["error"]["type"]).or_else(|| safe_code(&error["error"]["code"]));
        tracing::warn!(
            target: "refab_api::assistant",
            status,
            error_type = code.as_deref().unwrap_or("unknown"),
            "the model endpoint refused a request"
        );
        // Read, never kept: whether a 400 names `max_tokens`.
        let names_max_tokens = String::from_utf8_lossy(&bytes).contains("max_tokens");
        Failure::Model(match status {
            401 | 403 => ModelError::Unauthorized { key_sent },
            400 if !completion_tokens && names_max_tokens => return Failure::MaxTokensRefused,
            404 => ModelError::Unreachable(Unreach::NotFound),
            408 => ModelError::Unreachable(Unreach::Timeout),
            409 | 429 => ModelError::Unreachable(Unreach::RateLimited),
            500..=599 => ModelError::Unreachable(Unreach::ServerError),
            400..=499 => ModelError::Rejected { status, code },
            _ => ModelError::Unreachable(Unreach::BadResponse),
        })
    }

    async fn post(
        &self,
        key: Option<&Secret>,
        request: &ModelRequest,
        completion_tokens: bool,
    ) -> Result<ModelResponse, Failure> {
        let url = self.url("/chat/completions").map_err(Failure::Model)?;
        let client = self.client(&url).await.map_err(Failure::Model)?;
        let body = serde_json::to_vec(&request_body(request, completion_tokens))
            .map_err(|_| Failure::Model(ModelError::Unreachable(Unreach::BadResponse)))?;
        let mut res = client
            .post(url)
            .headers(Self::headers(key).map_err(Failure::Model)?)
            .body(body)
            .send()
            .await
            .map_err(|e| Failure::Model(ModelError::Unreachable(net::classify(&e))))?;
        if !res.status().is_success() {
            return Err(Self::refusal(&mut res, key.is_some(), completion_tokens).await);
        }
        let bytes = net::read_body(&mut res, net::MAX_BODY)
            .await
            .map_err(|u| Failure::Model(ModelError::Unreachable(u)))?;
        parse_response(&bytes).map_err(|u| Failure::Model(ModelError::Unreachable(u)))
    }

    fn takes_completion_tokens(&self, model: &str) -> bool {
        self.completion_models
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(model)
    }

    /// The models the address lists (`GET {base_url}/models`): at most 200
    /// IDs from `data[].id` that fit `assistant.model`'s pattern, in order.
    pub async fn list_models(&self, key: Option<&Secret>) -> Result<Vec<String>, ModelError> {
        let url = self.url("/models")?;
        let client = self.client(&url).await?;
        let mut headers = Self::headers(key)?;
        headers.remove(CONTENT_TYPE);
        let mut res = client
            .get(url)
            .headers(headers)
            .send()
            .await
            .map_err(|e| ModelError::Unreachable(net::classify(&e)))?;
        if !res.status().is_success() {
            return Err(match Self::refusal(&mut res, key.is_some(), true).await {
                Failure::Model(e) => e,
                Failure::MaxTokensRefused => ModelError::Rejected {
                    status: 400,
                    code: None,
                },
            });
        }
        let bytes = net::read_body(&mut res, net::MAX_BODY)
            .await
            .map_err(ModelError::Unreachable)?;
        let body: Value = serde_json::from_slice(&bytes)
            .map_err(|_| ModelError::Unreachable(Unreach::BadResponse))?;
        let data = body["data"]
            .as_array()
            .ok_or(ModelError::Unreachable(Unreach::BadResponse))?;
        Ok(data
            .iter()
            .filter_map(|m| m["id"].as_str())
            .filter(|id| valid_model(id))
            .take(MAX_LISTED_MODELS)
            .map(str::to_owned)
            .collect())
    }
}

#[async_trait]
impl Model for OpenAiModel {
    async fn send(
        &self,
        api_key: &Secret,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelError> {
        self.send_with(Some(api_key), request).await
    }

    async fn send_with(
        &self,
        api_key: Option<&Secret>,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelError> {
        let completion = self.takes_completion_tokens(&request.model);
        match self.post(api_key, request, completion).await {
            Ok(res) => Ok(res),
            Err(Failure::Model(e)) => Err(e),
            Err(Failure::MaxTokensRefused) => {
                self.completion_models
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(request.model.clone());
                match self.post(api_key, request, true).await {
                    Ok(res) => Ok(res),
                    Err(Failure::Model(e)) => Err(e),
                    Err(Failure::MaxTokensRefused) => Err(ModelError::Rejected {
                        status: 400,
                        code: None,
                    }),
                }
            }
        }
    }

    fn body_chars(&self, request: &ModelRequest) -> usize {
        let completion = self.takes_completion_tokens(&request.model);
        request_body(request, completion)
            .to_string()
            .chars()
            .count()
    }
}
