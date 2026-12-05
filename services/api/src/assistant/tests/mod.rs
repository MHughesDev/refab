//! The Assistant's tests: a scripted fake model behind [`Model`], a fake
//! tool registry behind [`ToolSource`], no network.

mod a2ui;
mod claude;
mod fixtures;
mod looping;
mod proposals;
mod providers;
mod socket;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::http::{Method, StatusCode};
use refab_config::GrantScope;
use refab_protocol::{AgentId, Secret};
use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::frames::ServerFrame;
use super::model::{Model, ModelError, ModelRequest, ModelResponse, Usage};
use super::source::ToolSource;
use super::{Assistant, Limits};
use crate::listen::testing::{World, call};
use crate::state::AppState;
use crate::tools::{ToolDef, ToolError, ToolOutput};

/// A made-up model API key; never a real one.
pub const KEY: &str = "sk-ant-test-0123456789abcdef-NEVER-IN-CONTEXT";

/// What the fake model answers to every summary request.
pub const SUMMARY: &str = "SUMMARY: the person is printing brackets on prn_1.";

/// A scripted model: answers from its script in order (then plain "ok"),
/// and records every request it is sent. The key is checked, never kept.
#[derive(Default)]
pub struct FakeModel {
    script: Mutex<VecDeque<Result<ModelResponse, ModelError>>>,
    pub requests: Mutex<Vec<ModelRequest>>,
}

impl FakeModel {
    pub fn new(script: Vec<Result<ModelResponse, ModelError>>) -> Arc<Self> {
        Arc::new(FakeModel {
            script: Mutex::new(script.into()),
            requests: Mutex::default(),
        })
    }

    pub fn requests(&self) -> Vec<ModelRequest> {
        self.requests.lock().unwrap().clone()
    }

    /// The requests that were not summaries.
    pub fn turns(&self) -> Vec<ModelRequest> {
        self.requests()
            .into_iter()
            .filter(|r| r.system != super::SUMMARY_PROMPT)
            .collect()
    }

    /// Every request as the JSON the model would see.
    pub fn seen(&self) -> String {
        serde_json::to_string(&self.requests()).unwrap()
    }
}

pub fn usage(input: u64, output: u64) -> Usage {
    Usage {
        input_tokens: Some(input),
        output_tokens: Some(output),
        cache_creation_input_tokens: None,
        cache_read_input_tokens: None,
    }
}

/// A reply with text only.
pub fn text(t: &str) -> Result<ModelResponse, ModelError> {
    Ok(ModelResponse {
        content: vec![
            json!({"type": "thinking", "thinking": "", "signature": "sig"}),
            json!({"type": "text", "text": t}),
        ],
        stop_reason: Some("end_turn".into()),
        usage: usage(10, 5),
    })
}

/// A reply calling one tool.
pub fn tool(id: &str, name: &str, input: Value) -> Result<ModelResponse, ModelError> {
    Ok(ModelResponse {
        content: vec![
            json!({"type": "thinking", "thinking": "", "signature": "sig"}),
            json!({"type": "tool_use", "id": id, "name": name, "input": input}),
        ],
        stop_reason: Some("tool_use".into()),
        usage: usage(10, 5),
    })
}

#[async_trait]
impl Model for FakeModel {
    async fn send(
        &self,
        api_key: &Secret,
        request: &ModelRequest,
    ) -> Result<ModelResponse, ModelError> {
        assert_eq!(api_key.expose(), KEY, "the user's key is used");
        self.requests.lock().unwrap().push(request.clone());
        if request.system == super::SUMMARY_PROMPT {
            return text(SUMMARY);
        }
        self.script
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| text("ok"))
    }
}

/// A fake tool registry with the same types as the tool layer.
pub struct FakeTools {
    defs: Vec<ToolDef>,
    results: Mutex<HashMap<String, Result<ToolOutput, ToolError>>>,
    pub calls: Mutex<Vec<(AgentId, String, Value)>>,
    /// Suspend the Assistant's grant (the kill switch) during each call.
    pub suspend_on_call: bool,
}

pub fn def(name: &'static str, scope: GrantScope) -> ToolDef {
    ToolDef {
        name,
        description: "A fake tool.",
        scope,
        input_schema: json!({"type": "object", "properties": {"printer_id": {"type": "string"}}}),
        output_schema: json!({"type": "object"}),
    }
}

impl FakeTools {
    pub fn new() -> Arc<Self> {
        Self::build(false)
    }

    pub fn suspending() -> Arc<Self> {
        Self::build(true)
    }

    fn build(suspend_on_call: bool) -> Arc<Self> {
        Arc::new(FakeTools {
            defs: vec![
                def("list_printers", GrantScope::View),
                def("request_print", GrantScope::Print),
                def("add_printer", GrantScope::Prepare),
            ],
            results: Mutex::default(),
            calls: Mutex::default(),
            suspend_on_call,
        })
    }

    pub fn answer(&self, name: &str, result: Result<ToolOutput, ToolError>) {
        self.results.lock().unwrap().insert(name.into(), result);
    }

    pub fn calls(&self) -> Vec<(AgentId, String, Value)> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl ToolSource for FakeTools {
    fn definitions(&self) -> Vec<ToolDef> {
        self.defs.clone()
    }

    async fn call(
        &self,
        app: &AppState,
        agent: &AgentId,
        name: &str,
        input: Value,
    ) -> Result<ToolOutput, ToolError> {
        self.calls
            .lock()
            .unwrap()
            .push((agent.clone(), name.into(), input));
        if self.suspend_on_call {
            suspend_assistant(app).await;
        }
        self.results
            .lock()
            .unwrap()
            .get(name)
            .cloned()
            .unwrap_or_else(|| {
                Ok(ToolOutput {
                    result: json!({"printers": []}),
                    summary: "No printers.".into(),
                })
            })
    }
}

/// What M1-10's kill switch does to the Assistant's grant.
pub async fn suspend_assistant(app: &AppState) {
    sqlx::query("UPDATE agent_grants SET suspended = 1 WHERE kind = 'assistant'")
        .execute(app.db.pool())
        .await
        .unwrap();
}

/// The install's Assistant grant.
pub async fn assistant_grant(app: &AppState) -> AgentId {
    let (id,): (String,) =
        sqlx::query_as("SELECT agent_id FROM agent_grants WHERE kind = 'assistant'")
            .fetch_one(app.db.pool())
            .await
            .unwrap();
    AgentId::parse(&id).unwrap()
}

/// Set the model API key as a person does: `PUT /v1/secrets/model-api-key`
/// from the tray.
pub async fn set_key(world: &World) {
    let (status, body) = call(
        &world.loopback,
        Method::PUT,
        "/v1/secrets/model-api-key",
        Some(world.tray()),
        Some(json!({"value": KEY})),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}

/// A world with a key set and an Assistant on `model` and `tools`.
pub async fn setup(
    model: Arc<FakeModel>,
    tools: Arc<FakeTools>,
    limits: Limits,
) -> (World, Arc<Assistant>) {
    let world = World::new().await;
    set_key(&world).await;
    let a = super::install(&world.app, model, tools, limits);
    (world, a)
}

/// A person's message from the tray, answered before this returns.
pub async fn say(a: &Assistant, text: &str) {
    a.handle_text("tray", &crate::ids::new_id("m"), text).await;
}

/// Every frame sent so far.
pub fn drain(rx: &mut broadcast::Receiver<ServerFrame>) -> Vec<ServerFrame> {
    let mut out = Vec::new();
    while let Ok(f) = rx.try_recv() {
        out.push(f);
    }
    out
}

/// The A2UI payloads among `frames`.
pub fn cards(frames: &[ServerFrame]) -> Vec<Value> {
    frames
        .iter()
        .filter_map(|f| match f {
            ServerFrame::AssistantA2ui { payload } => Some(payload.clone()),
            _ => None,
        })
        .collect()
}

/// The texts among `frames`.
pub fn texts(frames: &[ServerFrame]) -> Vec<String> {
    frames
        .iter()
        .filter_map(|f| match f {
            ServerFrame::AssistantText { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// The last status among `frames`.
pub fn last_status(frames: &[ServerFrame]) -> Option<super::frames::Status> {
    frames.iter().rev().find_map(|f| match f {
        ServerFrame::AssistantStatus(s) => Some(s.clone()),
        _ => None,
    })
}

/// A split design's plate may not fit the printer: the Assistant's
/// instructions (its system prompt, and the `slice` tool's description and
/// `piece` input it is given) say to slice each piece then, not the plate.
#[test]
fn assistant_instructions_say_slice_each_piece() {
    let prompt = super::SYSTEM_PROMPT;
    assert!(prompt.contains("plate_too_large"), "{prompt}");
    assert!(prompt.contains("slice each piece"), "{prompt}");
    assert!(prompt.contains("not the plate"), "{prompt}");
    assert!(prompt.contains("one job per piece"), "{prompt}");
    let slice = crate::tools::registry()
        .iter()
        .find(|t| t.name == "slice")
        .expect("the slice tool");
    assert!(
        slice.description.contains("plate_too_large"),
        "{}",
        slice.description
    );
    assert!(
        slice.description.contains("slice each piece instead"),
        "{}",
        slice.description
    );
    let piece = slice.input_schema["properties"]["piece"]["description"]
        .as_str()
        .unwrap();
    assert!(piece.contains("plate_too_large"), "{piece}");
    assert!(piece.contains("slice each piece"), "{piece}");
}
