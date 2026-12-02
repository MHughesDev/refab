//! The Assistant's model, scripted: each step is a function of the request
//! the Assistant sends (so a step can use an ID an earlier tool returned).
//! No network: the real Claude API is never called in a test.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use refab_api::assistant::model::{Model, ModelError, ModelRequest, ModelResponse, Usage};
use refab_protocol::Secret;
use serde_json::{Value, json};

type Step = Box<dyn Fn(&ModelRequest) -> ModelResponse + Send + Sync>;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A model that answers from its script, in order, then with "Done.".
pub struct ScriptedModel {
    steps: Mutex<VecDeque<Step>>,
    requests: Mutex<Vec<ModelRequest>>,
    /// The key each request came with must be this one (the user's own);
    /// it is checked and never kept.
    key: String,
    wrong_key: Mutex<bool>,
}

impl ScriptedModel {
    pub fn new(key: &str) -> Arc<ScriptedModel> {
        Arc::new(ScriptedModel {
            steps: Mutex::default(),
            requests: Mutex::default(),
            key: key.to_owned(),
            wrong_key: Mutex::new(false),
        })
    }

    /// Add a step.
    pub fn then(&self, step: impl Fn(&ModelRequest) -> ModelResponse + Send + Sync + 'static) {
        lock(&self.steps).push_back(Box::new(step));
    }

    /// Every request the model was sent.
    pub fn requests(&self) -> Vec<ModelRequest> {
        lock(&self.requests).clone()
    }

    /// Everything the model saw, as JSON text.
    pub fn seen(&self) -> String {
        serde_json::to_string(&self.requests()).unwrap()
    }

    /// Whether a request came with another key than the user's.
    pub fn saw_wrong_key(&self) -> bool {
        *lock(&self.wrong_key)
    }

    /// Steps not used yet.
    pub fn steps_left(&self) -> usize {
        lock(&self.steps).len()
    }
}

#[async_trait]
impl Model for ScriptedModel {
    async fn send(
        &self,
        api_key: &Secret,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelError> {
        if api_key.expose() != self.key {
            *lock(&self.wrong_key) = true;
        }
        lock(&self.requests).push(request.clone());
        let step = lock(&self.steps).pop_front();
        Ok(match step {
            Some(step) => step(request),
            None => text("Done."),
        })
    }
}

fn usage() -> Usage {
    Usage {
        input_tokens: Some(100),
        output_tokens: Some(20),
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
    }
}

/// A reply with text only.
pub fn text(t: &str) -> ModelResponse {
    ModelResponse {
        content: vec![json!({"type": "text", "text": t})],
        stop_reason: Some("end_turn".into()),
        usage: usage(),
    }
}

/// A reply calling the given tools, in order: `(call id, tool, input)`.
pub fn tools(calls: &[(&str, &str, Value)]) -> ModelResponse {
    ModelResponse {
        content: calls
            .iter()
            .map(|(id, name, input)| {
                json!({"type": "tool_use", "id": id, "name": name, "input": input})
            })
            .collect(),
        stop_reason: Some("tool_use".into()),
        usage: usage(),
    }
}

/// A reply calling one tool.
pub fn tool(id: &str, name: &str, input: Value) -> ModelResponse {
    tools(&[(id, name, input)])
}

/// The result the Assistant fed back for tool call `id`: its content parsed
/// as JSON (`{summary, result}` or `{error}`) and whether it was an error.
pub fn tool_result(request: &ModelRequest, id: &str) -> Option<(Value, bool)> {
    request.messages.iter().rev().find_map(|m| {
        m.content.iter().find_map(|b| {
            (b["type"] == "tool_result" && b["tool_use_id"] == id).then(|| {
                let content = b["content"].as_str().unwrap_or_default();
                (
                    serde_json::from_str(content).unwrap_or(Value::String(content.to_owned())),
                    b["is_error"] == true,
                )
            })
        })
    })
}

/// The first string value of `key` anywhere in `value`.
pub fn find_str(value: &Value, key: &str) -> Option<String> {
    match value {
        Value::Object(map) => map
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| map.values().find_map(|v| find_str(v, key))),
        Value::Array(items) => items.iter().find_map(|v| find_str(v, key)),
        _ => None,
    }
}
