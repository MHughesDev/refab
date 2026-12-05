//! The model providers (ADR-0038; app-socket.md "Model providers", "Check
//! connection"; safety-policy.md "The Assistant's model"): the
//! OpenAI-compatible adapter against a fake endpoint on 127.0.0.1 that
//! answers with recorded responses (Ollama, LM Studio, vLLM, an OpenAI-style
//! cloud), the address rules with a fake resolver, keys bound to their
//! origin, `none`, Check connection and estimated usage. No network.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use refab_protocol::{AgentId, PrinterId, Secret};
use serde_json::{Value, json};

use super::fixtures;
use super::*;
use crate::assistant::address::{OwnListeners, Resolver};
use crate::assistant::frames::Unavailable;
use crate::assistant::model::{ModelError, ModelMessage, ModelRequest, Role, Unreach};
use crate::assistant::openai::{self, OpenAiModel};
use crate::assistant::source::{ToolLayer, ToolSource};
use crate::assistant::store::{self, Provider};
use crate::assistant::{Providers, SETTINGS_CHANGED, SYSTEM_PROMPT, install_with, messages};
use crate::listen::testing::call;
use crate::tools::{ToolDef, ToolError, ToolOutput};

/// A made-up OpenAI-compatible key; never a real one.
const OPENAI_KEY: &str = "sk-oc-test-0123456789-BOUND-TO-ITS-ORIGIN";

// --- A fake Chat Completions endpoint ------------------------------------------

#[derive(Clone, Debug)]
struct Reply {
    status: u16,
    body: Value,
    location: Option<String>,
}

fn reply(body: Value) -> Reply {
    Reply {
        status: 200,
        body,
        location: None,
    }
}

fn status(status: u16, body: Value) -> Reply {
    Reply {
        status,
        body,
        location: None,
    }
}

/// One request the endpoint saw.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

#[derive(Clone, Default)]
struct Endpoint {
    script: Arc<Mutex<VecDeque<Reply>>>,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Endpoint {
    fn push(&self, r: Reply) {
        self.script.lock().unwrap().push_back(r);
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    fn count(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

async fn answer(
    State(e): State<Endpoint>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    e.seen.lock().unwrap().push(Seen {
        method: method.to_string(),
        path: uri.path().to_owned(),
        headers: headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_owned()))
            .collect(),
        body: String::from_utf8_lossy(&body).into_owned(),
    });
    let r = e
        .script
        .lock()
        .unwrap()
        .pop_front()
        .unwrap_or_else(|| reply(fixtures::text("ollama", "ok")));
    let mut res = (
        StatusCode::from_u16(r.status).unwrap(),
        axum::Json(r.body.clone()),
    )
        .into_response();
    if let Some(loc) = r.location {
        res.headers_mut().insert("location", loc.parse().unwrap());
    }
    res
}

async fn serve() -> (SocketAddr, Endpoint) {
    let e = Endpoint::default();
    let app = axum::Router::new().fallback(answer).with_state(e.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (addr, e)
}

// --- A fake resolver -----------------------------------------------------------

/// Answers from a table; a name with several answers gives them in turn
/// (then the last again). Every lookup is recorded.
#[derive(Default)]
struct FakeResolver {
    names: Mutex<HashMap<String, VecDeque<Vec<IpAddr>>>>,
    lookups: Mutex<Vec<String>>,
}

impl FakeResolver {
    fn with(entries: &[(&str, &[&str])]) -> Arc<Self> {
        let r = FakeResolver::default();
        for (name, ips) in entries {
            r.add(name, ips);
        }
        Arc::new(r)
    }

    fn add(&self, name: &str, ips: &[&str]) {
        self.names
            .lock()
            .unwrap()
            .entry(name.to_owned())
            .or_default()
            .push_back(ips.iter().map(|ip| ip.parse().unwrap()).collect());
    }

    fn lookups(&self, name: &str) -> usize {
        self.lookups
            .lock()
            .unwrap()
            .iter()
            .filter(|n| *n == name)
            .count()
    }
}

#[async_trait]
impl Resolver for FakeResolver {
    async fn lookup(&self, host: &str, _port: u16) -> std::io::Result<Vec<IpAddr>> {
        self.lookups.lock().unwrap().push(host.to_owned());
        let mut names = self.names.lock().unwrap();
        let answers = names
            .get_mut(host)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no such name"))?;
        if answers.len() > 1 {
            Ok(answers.pop_front().unwrap())
        } else {
            Ok(answers.front().cloned().unwrap_or_default())
        }
    }
}

// --- Set-up --------------------------------------------------------------------

struct Rig {
    world: World,
    a: Arc<Assistant>,
    anthropic: Arc<FakeModel>,
    resolver: Arc<FakeResolver>,
}

async fn rig_with(tools: Arc<dyn ToolSource>, own: OwnListeners) -> Rig {
    let world = World::new().await;
    let anthropic = FakeModel::new(vec![]);
    let resolver = FakeResolver::with(&[]);
    let a = install_with(
        &world.app,
        Providers {
            anthropic: anthropic.clone(),
            anthropic_check: anthropic.clone(),
            resolver: resolver.clone(),
            own,
        },
        tools,
        Limits::default(),
    );
    Rig {
        world,
        a,
        anthropic,
        resolver,
    }
}

async fn rig() -> (Rig, Arc<FakeTools>) {
    let tools = FakeTools::new();
    (
        rig_with(tools.clone(), OwnListeners::default()).await,
        tools,
    )
}

impl Rig {
    async fn patch(&self, body: Value) -> (StatusCode, Value) {
        call(
            &self.world.loopback,
            Method::PATCH,
            "/v1/assistant/settings",
            Some(self.world.tray()),
            Some(body),
        )
        .await
    }

    /// Use the OpenAI-compatible endpoint at `base` with `model`.
    async fn use_openai(&self, base: &str, model: &str) {
        let (code, res) = self
            .patch(json!({"provider": "openai_compatible", "base_url": base, "model": model}))
            .await;
        assert_eq!(code, StatusCode::OK, "{res}");
    }

    async fn put_key(&self, origin: &str) -> (StatusCode, Value) {
        call(
            &self.world.loopback,
            Method::PUT,
            "/v1/secrets/openai-compatible-api-key",
            Some(self.world.tray()),
            Some(json!({"value": OPENAI_KEY, "origin": origin})),
        )
        .await
    }

    async fn overview(&self) -> Value {
        let (code, res) = call(
            &self.world.loopback,
            Method::GET,
            "/v1/assistant",
            Some(self.world.tray()),
            None,
        )
        .await;
        assert_eq!(code, StatusCode::OK, "{res}");
        res
    }

    /// Check connection, a little later than the last one (at most 6 a
    /// minute).
    async fn check(&self) -> (StatusCode, Value) {
        self.world.clock.advance(11);
        self.check_now().await
    }

    async fn check_now(&self) -> (StatusCode, Value) {
        call(
            &self.world.loopback,
            Method::POST,
            "/v1/assistant/check",
            Some(self.world.tray()),
            None,
        )
        .await
    }
}

fn base(addr: SocketAddr) -> String {
    format!("http://{addr}/v1")
}

fn body_of(seen: &Seen) -> Value {
    seen.json()
}

// --- The adapter's two tables --------------------------------------------------

fn req(
    messages: Vec<ModelMessage>,
    tools: Vec<crate::assistant::model::ModelTool>,
) -> ModelRequest {
    ModelRequest {
        model: "llama3.1:8b".into(),
        max_tokens: 8000,
        system: "SYS".into(),
        messages,
        tools,
    }
}

/// Every row of the request table: the system prompt first, tool results as
/// `tool` messages before the user's text (errors marked `ERROR: `), the
/// assistant's text and calls, thinking left out, tools, `max_tokens` (or
/// `max_completion_tokens`), `stream: false`.
#[test]
fn openai_adapter_maps_request() {
    let tools = vec![crate::assistant::model::ModelTool {
        name: "list_printers".into(),
        description: "List.".into(),
        input_schema: json!({"type": "object"}),
    }];
    let r = req(
        vec![
            ModelMessage {
                role: Role::User,
                content: vec![
                    json!({"type": "text", "text": "notes"}),
                    json!({"type": "text", "text": "Which printers?"}),
                ],
            },
            ModelMessage {
                role: Role::Assistant,
                content: vec![
                    json!({"type": "thinking", "thinking": "hmm", "signature": "s"}),
                    json!({"type": "text", "text": "Let me look."}),
                    json!({"type": "tool_use", "id": "c1", "name": "list_printers", "input": {"printer_id": "prn_1"}}),
                    json!({"type": "tool_use", "id": "c2", "name": "get_job", "input": {}}),
                ],
            },
            ModelMessage {
                role: Role::User,
                content: vec![
                    json!({"type": "tool_result", "tool_use_id": "c1", "content": "{\"printers\":[]}", "is_error": false}),
                    json!({"type": "tool_result", "tool_use_id": "c2", "content": "{\"error\":\"not_found\"}", "is_error": true}),
                ],
            },
            ModelMessage {
                role: Role::Assistant,
                content: vec![
                    json!({"type": "thinking", "thinking": "only thinking", "signature": "s"}),
                ],
            },
            ModelMessage {
                role: Role::Assistant,
                content: vec![
                    json!({"type": "tool_use", "id": "c3", "name": "list_printers", "input": {}}),
                ],
            },
        ],
        tools.clone(),
    );
    let body = openai::request_body(&r, false);
    assert_eq!(
        body,
        json!({
            "model": "llama3.1:8b",
            "stream": false,
            "max_tokens": 8000,
            "messages": [
                {"role": "system", "content": "SYS"},
                {"role": "user", "content": "notes\n\nWhich printers?"},
                {"role": "assistant", "content": "Let me look.", "tool_calls": [
                    {"id": "c1", "type": "function", "function": {"name": "list_printers", "arguments": "{\"printer_id\":\"prn_1\"}"}},
                    {"id": "c2", "type": "function", "function": {"name": "get_job", "arguments": "{}"}}
                ]},
                {"role": "tool", "tool_call_id": "c1", "content": "{\"printers\":[]}"},
                {"role": "tool", "tool_call_id": "c2", "content": "ERROR: {\"error\":\"not_found\"}"},
                {"role": "assistant", "content": null, "tool_calls": [
                    {"id": "c3", "type": "function", "function": {"name": "list_printers", "arguments": "{}"}}
                ]}
            ],
            "tools": [{"type": "function", "function": {"name": "list_printers", "description": "List.", "parameters": {"type": "object"}}}]
        })
    );
    assert!(!body.to_string().contains("only thinking"));
    // The retry form, and a summary (no tools).
    let body = openai::request_body(&req(r.messages.clone(), Vec::new()), true);
    assert_eq!(body["max_completion_tokens"], 8000);
    assert!(body.get("max_tokens").is_none());
    assert!(body.get("tools").is_none());
    for unused in [
        "tool_choice",
        "parallel_tool_calls",
        "temperature",
        "top_p",
        "stream_options",
        "functions",
        "user",
    ] {
        assert!(body.get(unused).is_none(), "{unused}");
    }
}

/// Every row of the response table.
#[test]
fn openai_adapter_maps_response() {
    let parse = |v: Value| openai::parse_response(v.to_string().as_bytes());
    for vendor in fixtures::VENDORS {
        let res = parse(fixtures::tool_call(vendor)).unwrap();
        let calls = res.tool_uses();
        assert_eq!(calls.len(), 1, "{vendor}");
        assert_eq!(calls[0].id, fixtures::call_id(vendor));
        assert_eq!(calls[0].name, "list_printers");
        assert_eq!(calls[0].input, json!({"printer_id": "prn_1"}), "{vendor}");
        assert!(!calls[0].unreadable);
        assert!(res.texts().is_empty(), "{vendor}: empty content is no text");
        assert_eq!(res.stop_reason.as_deref(), Some("tool_use"));
        let (i, o) = fixtures::tool_call_usage(vendor);
        assert_eq!(
            res.usage.input_tokens,
            Some(i),
            "{vendor}: cached tokens not added"
        );
        assert_eq!(res.usage.output_tokens, Some(o));
        assert_eq!(res.usage.cache_read_input_tokens, None);
        assert!(
            !format!("{:?}", res.content).contains("The person wants"),
            "reasoning is ignored"
        );
        let res = parse(fixtures::text(vendor, "Hello.")).unwrap();
        assert_eq!(res.texts(), ["Hello."]);
        assert_eq!(res.stop_reason.as_deref(), Some("end_turn"));
    }
    // Content as parts; finish reasons; a missing or empty ID; empty
    // arguments; usage with total_tokens only.
    let res = parse(json!({"choices": [{"message": {
        "content": [{"type": "text", "text": "Hel"}, {"type": "text", "text": "lo"}],
        "tool_calls": [
            {"type": "function", "function": {"name": "a", "arguments": ""}},
            {"id": "", "type": "function", "function": {"name": "b", "arguments": "{}"}}
        ]}, "finish_reason": "length"}],
        "usage": {"total_tokens": 42}}))
    .unwrap();
    assert_eq!(res.texts(), ["Hello"]);
    let calls = res.tool_uses();
    assert_eq!(
        calls.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
        ["call_1", "call_2"]
    );
    assert_eq!(calls[0].input, json!({}));
    assert_eq!(res.stop_reason.as_deref(), Some("max_tokens"));
    assert_eq!(res.usage.input_tokens, Some(42));
    assert_eq!(res.usage.output_tokens, None);
    for (finish, want, with_calls) in [
        ("stop", "end_turn", false),
        ("tool_calls", "tool_use", true),
        ("content_filter", "refusal", false),
        ("whatever", "tool_use", true),
        ("whatever", "end_turn", false),
    ] {
        let mut msg = json!({"content": "x"});
        if with_calls {
            msg["tool_calls"] = json!([{"id": "c", "function": {"name": "a", "arguments": "{}"}}]);
        }
        let res = parse(json!({"choices": [{"message": msg, "finish_reason": finish}]})).unwrap();
        assert_eq!(res.stop_reason.as_deref(), Some(want), "{finish}");
    }
    // A malformed call: never run, marked unreadable, input {}.
    for (name, args) in [
        (json!("a"), json!("{not json")),
        (json!("a"), json!("[1, 2]")),
        (json!(null), json!("{}")),
        (json!("a"), json!(7)),
    ] {
        let res = parse(json!({"choices": [{"message": {"tool_calls": [
            {"id": "c", "function": {"name": name, "arguments": args}}]}}]}))
        .unwrap();
        let c = &res.tool_uses()[0];
        assert!(c.unreadable, "{args}");
        assert_eq!(c.input, json!({}));
        assert_eq!(c.name, name.as_str().unwrap_or("unknown"));
    }
    // Not a model response.
    for bad in [
        json!({}),
        json!({"choices": []}),
        json!({"choices": [{"finish_reason": "stop"}]}),
        json!({"error": {"message": "boom"}, "choices": [{"message": {"content": "x"}}]}),
        json!([1]),
    ] {
        assert_eq!(
            parse(bad.clone()).err(),
            Some(Unreach::BadResponse),
            "{bad}"
        );
    }
    assert_eq!(
        openai::parse_response(b"<html>").err(),
        Some(Unreach::BadResponse)
    );
}

// --- Done when: the named tests ------------------------------------------------

/// A whole turn on each recorded server: the tool call runs under the
/// Assistant's grant, its result goes back as a `tool` message with the
/// call's ID, the reply reaches the app, and the reported usage is counted.
#[tokio::test]
async fn openai_compatible_maps_tools_and_results() {
    for vendor in fixtures::VENDORS {
        let (rig, tools) = rig().await;
        let (addr, endpoint) = serve().await;
        rig.use_openai(&base(addr), "llama3.1:8b").await;
        endpoint.push(reply(fixtures::tool_call(vendor)));
        endpoint.push(reply(fixtures::text(vendor, "You have no printers yet.")));
        let mut rx = rig.a.subscribe();
        say(&rig.a, "Which printers?").await;

        let grant = assistant_grant(&rig.world.app).await;
        let calls = tools.calls();
        assert_eq!(calls.len(), 1, "{vendor}");
        assert_eq!(calls[0].0, grant);
        assert_eq!(calls[0].1, "list_printers");
        assert_eq!(calls[0].2, json!({"printer_id": "prn_1"}));
        assert_eq!(
            texts(&drain(&mut rx)),
            ["You have no printers yet."],
            "{vendor}"
        );
        assert!(
            rig.anthropic.requests().is_empty(),
            "{vendor}: one provider"
        );

        let seen = endpoint.seen();
        assert_eq!(seen.len(), 2, "{vendor}");
        for s in &seen {
            assert_eq!(s.method, "POST");
            assert_eq!(s.path, "/v1/chat/completions");
            assert_eq!(s.header("content-type"), Some("application/json"));
            assert_eq!(s.header("accept"), Some("application/json"));
            assert!(s.header("user-agent").unwrap().starts_with("Refab/"));
            assert!(
                s.header("authorization").is_none(),
                "no key stored: none sent"
            );
        }
        let first = body_of(&seen[0]);
        assert_eq!(first["model"], "llama3.1:8b");
        assert_eq!(first["stream"], false);
        assert_eq!(first["max_tokens"], 8000);
        assert_eq!(
            first["messages"][0],
            json!({"role": "system", "content": SYSTEM_PROMPT})
        );
        assert_eq!(
            first["messages"][1],
            json!({"role": "user", "content": "Which printers?"})
        );
        let names: Vec<&str> = first["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["function"]["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["list_printers", "request_print", "add_printer"]);
        let second = body_of(&seen[1]);
        let msgs = second["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 4, "{vendor}: {second}");
        assert_eq!(msgs[2]["role"], "assistant");
        assert_eq!(msgs[2]["content"], Value::Null);
        assert_eq!(msgs[2]["tool_calls"][0]["id"], fixtures::call_id(vendor));
        assert_eq!(
            msgs[2]["tool_calls"][0]["function"],
            json!({"name": "list_printers", "arguments": "{\"printer_id\":\"prn_1\"}"})
        );
        assert_eq!(msgs[3]["role"], "tool");
        assert_eq!(msgs[3]["tool_call_id"], fixtures::call_id(vendor));
        assert!(
            msgs[3]["content"]
                .as_str()
                .unwrap()
                .contains("No printers.")
        );
        assert!(
            !second.to_string().contains("The person wants"),
            "reasoning never sent back"
        );

        let o = rig.overview().await;
        let (i, out) = fixtures::tool_call_usage(vendor);
        assert_eq!(o["usage"]["used_tokens"], i + out + 600 + 9, "{vendor}");
        assert_eq!(o["usage"]["estimated"], false);
        assert_eq!(o["status"]["provider"], "openai_compatible");
    }
}

/// A malformed tool call is never run; the model gets the error back.
#[tokio::test]
async fn openai_malformed_tool_call_fed_back_as_error() {
    let (rig, tools) = rig().await;
    let (addr, endpoint) = serve().await;
    rig.use_openai(&base(addr), "llama3.1:8b").await;
    endpoint.push(reply(fixtures::call(
        "c1",
        "request_print",
        "{\"printer_id\": ",
    )));
    endpoint.push(reply(fixtures::text("ollama", "Sorry.")));
    say(&rig.a, "Print it").await;
    assert!(tools.calls().is_empty(), "nothing ran");
    let second = body_of(&endpoint.seen()[1]);
    let tool_msg = &second["messages"][3];
    assert_eq!(tool_msg["role"], "tool");
    assert_eq!(tool_msg["tool_call_id"], "c1");
    assert_eq!(tool_msg["content"], openai::UNREADABLE_RESULT);
    assert_eq!(
        second["messages"][2]["tool_calls"][0]["function"]["arguments"],
        "{}"
    );
}

/// An endpoint that refuses `max_tokens` gets `max_completion_tokens`, then
/// always for that model until the settings change.
#[tokio::test]
async fn openai_max_tokens_retry_is_remembered() {
    let (rig, _) = rig().await;
    let (addr, endpoint) = serve().await;
    rig.use_openai(&base(addr), "o-model").await;
    endpoint.push(status(
        400,
        json!({"error": {"message": "Unsupported parameter: 'max_tokens' is not supported with this model. Use 'max_completion_tokens' instead.", "type": "invalid_request_error", "code": "unsupported_parameter"}}),
    ));
    endpoint.push(reply(fixtures::text("openai_cloud", "Hi.")));
    endpoint.push(reply(fixtures::text("openai_cloud", "Again.")));
    say(&rig.a, "Hello").await;
    say(&rig.a, "Hello again").await;
    let seen = endpoint.seen();
    assert_eq!(seen.len(), 3);
    assert!(body_of(&seen[0]).get("max_tokens").is_some());
    for s in &seen[1..] {
        let b = body_of(s);
        assert_eq!(b["max_completion_tokens"], 8000);
        assert!(b.get("max_tokens").is_none());
    }
}

/// The OpenAI-compatible key is bound to its origin: after the address
/// changes origin no request carries it (the Assistant reports
/// `no_api_key` and sends nothing); a path change on the same origin keeps
/// it; going back sends it again, to where it was entered for. Neither key
/// ever goes to the other provider.
#[tokio::test]
async fn key_never_sent_to_a_changed_origin() {
    let (rig, _) = rig().await;
    let (a_addr, a_end) = serve().await;
    let (b_addr, b_end) = serve().await;
    // No address yet: the key cannot be entered.
    let (code, res) = rig.put_key(&format!("http://{a_addr}")).await;
    assert_eq!(code, StatusCode::CONFLICT, "{res}");
    assert_eq!(res["error"]["code"], "no_base_url");
    set_key(&rig.world).await; // the Anthropic key, for the cross-check
    rig.use_openai(&base(a_addr), "llama3.1:8b").await;
    // A key for an origin that is not the saved one: nothing stored.
    let (code, res) = rig.put_key(&format!("http://{b_addr}")).await;
    assert_eq!(code, StatusCode::CONFLICT, "{res}");
    assert_eq!(res["error"]["code"], "origin_changed");
    assert_eq!(
        rig.overview().await["keys"]["openai_compatible_api_key"]["set"],
        false
    );
    let (code, res) = rig.put_key(&format!("http://{a_addr}/")).await;
    assert_eq!(code, StatusCode::NO_CONTENT, "{res}");
    let keys = rig.overview().await["keys"].clone();
    assert_eq!(
        keys["openai_compatible_api_key"],
        json!({"set": true, "origin": format!("http://{a_addr}"), "matches": true})
    );
    assert!(!keys.to_string().contains(OPENAI_KEY));

    say(&rig.a, "one").await;
    let seen = a_end.seen();
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].header("authorization"),
        Some(format!("Bearer {OPENAI_KEY}").as_str())
    );

    // Another origin (another port): the key is not sent, and nothing is.
    let mut rx = rig.a.subscribe();
    let (code, res) = rig.patch(json!({"base_url": base(b_addr)})).await;
    assert_eq!(code, StatusCode::OK, "{res}");
    assert_eq!(res["keys"]["openai_compatible_api_key"]["matches"], false);
    assert_eq!(res["status"]["reason"], "no_api_key");
    assert_eq!(res["status"]["message"], messages::ADDRESS_CHANGED);
    say(&rig.a, "two").await;
    assert_eq!(b_end.count(), 0, "nothing goes to the new origin");
    assert_eq!(a_end.count(), 1);
    let status = last_status(&drain(&mut rx)).unwrap();
    assert_eq!(status.reason, Some(Unavailable::NoApiKey));
    // Check connection there sends no key either.
    let (code, res) = rig.check().await;
    assert_eq!(code, StatusCode::OK, "{res}");
    assert!(b_end.count() >= 1);
    assert!(
        b_end
            .seen()
            .iter()
            .all(|s| s.header("authorization").is_none())
    );

    // The person removes the key (the new address needs none): requests go,
    // without a key.
    let (code, _) = call(
        &rig.world.loopback,
        Method::DELETE,
        "/v1/secrets/openai-compatible-api-key",
        Some(rig.world.tray()),
        None,
    )
    .await;
    assert_eq!(code, StatusCode::NO_CONTENT);
    say(&rig.a, "three").await;
    assert!(
        b_end
            .seen()
            .iter()
            .all(|s| s.header("authorization").is_none())
    );

    // Back to the first origin with a key, then a path change on it: sent.
    rig.patch(json!({"base_url": base(a_addr)})).await;
    assert_eq!(
        rig.put_key(&format!("http://{a_addr}")).await.0,
        StatusCode::NO_CONTENT
    );
    rig.patch(json!({"base_url": format!("http://{a_addr}/other/v1")}))
        .await;
    say(&rig.a, "four").await;
    let last = a_end.seen().last().cloned().unwrap();
    assert_eq!(last.path, "/other/v1/chat/completions");
    assert_eq!(
        last.header("authorization"),
        Some(format!("Bearer {OPENAI_KEY}").as_str())
    );

    // Never the Anthropic key to the endpoint, never the endpoint's key to
    // Anthropic.
    for s in a_end.seen().iter().chain(b_end.seen().iter()) {
        let all = format!("{:?}{}", s.headers, s.body);
        assert!(
            !all.contains(KEY),
            "the Anthropic key went to an OpenAI-compatible endpoint"
        );
        assert!(!s.body.contains(OPENAI_KEY), "a key in a body");
    }
    rig.patch(json!({"provider": "anthropic", "model": "claude-sonnet-5-5"}))
        .await;
    say(&rig.a, "five").await;
    assert_eq!(
        rig.anthropic.turns().len(),
        1,
        "the fake checks the Anthropic key"
    );
    assert!(!rig.anthropic.seen().contains(OPENAI_KEY));
}

/// The address rules, at save and on every connection: `http` only to
/// loopback or private-network addresses, checked on what a name resolves
/// to (once: the client connects to the checked address), never a
/// link-local, unspecified or multicast address, never the server's own
/// listener.
#[tokio::test]
async fn http_only_for_loopback_or_private_addresses() {
    let (addr, endpoint) = serve().await;
    let own: SocketAddr = format!("127.0.0.1:{}", addr.port() + 1).parse().unwrap();
    let rig = rig_with(FakeTools::new(), OwnListeners(vec![own])).await;

    // At save: one case per reason; nothing changes.
    let before = rig.overview().await["settings"].clone();
    for (url, reason) in [
        ("ftp://example.com/v1", "scheme_not_allowed"),
        ("http://user:pw@192.168.1.2/v1", "credentials_in_url"),
        ("https://example.com/v1?key=abc", "query_or_fragment"),
        ("https://example.com/v1#x", "query_or_fragment"),
        ("http://8.8.8.8/v1", "http_needs_local_address"),
        ("http://[::ffff:8.8.8.8]/v1", "http_needs_local_address"),
        ("http://100.64.0.7/v1", "http_needs_local_address"),
        ("http://169.254.169.254/v1", "address_not_allowed"),
        ("http://0.0.0.0:11434/v1", "address_not_allowed"),
        ("https://224.0.0.1/v1", "address_not_allowed"),
        (&format!("http://{own}/v1"), "own_address"),
        (
            &format!("http://localhost:{}/v1", own.port()),
            "own_address",
        ),
        ("not a url", "not_a_url"),
    ] {
        let (code, res) = rig
            .patch(json!({"provider": "openai_compatible", "base_url": url, "model": "m"}))
            .await;
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{url}: {res}");
        assert_eq!(res["error"]["code"], "invalid_value");
        assert_eq!(res["error"]["key"], "assistant.base_url");
        assert_eq!(res["error"]["detail"]["reason"], reason, "{url}");
    }
    assert_eq!(rig.overview().await["settings"], before);

    // On every connection, by what a name resolves to.
    let port = addr.port();
    rig.resolver.add("ollama.lan", &["127.0.0.1"]);
    rig.resolver.add("public.example", &["8.8.8.8"]);
    rig.resolver.add("mixed.example", &["127.0.0.1", "8.8.8.8"]);
    rig.resolver.add("mapped.example", &["::ffff:8.8.8.8"]);
    rig.resolver.add("shared.example", &["100.64.0.7"]);
    rig.resolver.add("metadata.example", &["169.254.169.254"]);
    rig.resolver.add("own.example", &["127.0.0.1"]);
    // Answers 127.0.0.1 first, then a public address.
    rig.resolver.add("flip.example", &["127.0.0.1"]);
    rig.resolver.add("flip.example", &["8.8.8.8"]);

    let mut rx = rig.a.subscribe();
    for host in [
        "public.example",
        "mixed.example",
        "mapped.example",
        "shared.example",
        "metadata.example",
    ] {
        rig.use_openai(&format!("http://{host}:{port}/v1"), "m")
            .await;
        say(&rig.a, "hi").await;
        let status = last_status(&drain(&mut rx)).unwrap();
        assert_eq!(status.reason, Some(Unavailable::ModelUnreachable), "{host}");
        assert_eq!(
            status.message.as_deref(),
            Some(messages::ADDRESS_NOT_ALLOWED)
        );
        let (_, check) = rig.check().await;
        assert_eq!(check["outcome"], "unreachable", "{host}");
        assert_eq!(check["detail"], "address_not_allowed", "{host}");
    }
    // https is checked too: never a link-local address.
    rig.use_openai(&format!("https://metadata.example:{port}/v1"), "m")
        .await;
    let (_, check) = rig.check().await;
    assert_eq!(check["detail"], "address_not_allowed");
    // The server's own listener, reached by name.
    rig.use_openai(&format!("http://own.example:{}/v1", own.port()), "m")
        .await;
    let (_, check) = rig.check().await;
    assert_eq!(check["detail"], "address_not_allowed");
    // An unknown name.
    rig.use_openai(&format!("http://nowhere.example:{port}/v1"), "m")
        .await;
    let (_, check) = rig.check().await;
    assert_eq!(check["detail"], "dns");
    assert_eq!(
        endpoint.count(),
        0,
        "nothing was sent to any refused address"
    );

    // A private name over http works, and is looked up once per request.
    rig.use_openai(&format!("http://ollama.lan:{port}/v1"), "m")
        .await;
    endpoint.push(reply(fixtures::text("ollama", "Hello from the LAN.")));
    say(&rig.a, "hi").await;
    assert_eq!(texts(&drain(&mut rx)), ["Hello from the LAN."]);
    assert_eq!(rig.resolver.lookups("ollama.lan"), 1);
    // A name whose next answer would differ: the client connects to the
    // address the server checked, with no second lookup.
    rig.use_openai(&format!("http://flip.example:{port}/v1"), "m")
        .await;
    endpoint.push(reply(fixtures::text("ollama", "Checked address.")));
    say(&rig.a, "again").await;
    assert_eq!(texts(&drain(&mut rx)), ["Checked address."]);
    assert_eq!(rig.resolver.lookups("flip.example"), 1);
    assert_eq!(endpoint.count(), 2);
    // The next request looks it up again, gets the public address, and is
    // refused.
    say(&rig.a, "and again").await;
    assert_eq!(rig.resolver.lookups("flip.example"), 2);
    assert_eq!(endpoint.count(), 2);
}

/// A redirect is never followed, by either adapter: nothing reaches the
/// target, and the key goes nowhere new.
#[tokio::test]
async fn no_redirect_followed() {
    let (rig, _) = rig().await;
    let (addr, endpoint) = serve().await;
    let (target, target_end) = serve().await;
    rig.use_openai(&base(addr), "llama3.1:8b").await;
    assert_eq!(
        rig.put_key(&format!("http://{addr}")).await.0,
        StatusCode::NO_CONTENT
    );
    let redirect = |code| Reply {
        status: code,
        body: json!({}),
        location: Some(format!("http://{target}/v1/chat/completions")),
    };
    for code in [301, 302, 307, 308] {
        endpoint.push(redirect(code));
    }
    let mut rx = rig.a.subscribe();
    say(&rig.a, "hi").await;
    let status = last_status(&drain(&mut rx)).unwrap();
    assert_eq!(status.reason, Some(Unavailable::ModelUnreachable));
    let (_, check) = rig.check().await;
    assert_eq!(check["outcome"], "unreachable");
    assert_eq!(check["detail"], "redirect");
    assert_eq!(
        check["message"],
        "Can't reach the address. It redirected, and Refab doesn't follow."
    );
    say(&rig.a, "hi").await;
    let (_, models) = call(
        &rig.world.loopback,
        Method::GET,
        "/v1/assistant/models",
        Some(rig.world.tray()),
        None,
    )
    .await;
    assert_eq!(models["error"]["detail"], "redirect");
    assert_eq!(target_end.count(), 0, "the redirect was not followed");

    // The Anthropic adapter does not follow one either.
    let (claude_addr, claude_end) = serve().await;
    claude_end.push(Reply {
        status: 307,
        body: json!({}),
        location: Some(format!("http://{target}/v1/messages")),
    });
    let claude =
        crate::assistant::claude::ClaudeModel::with_base(&format!("http://{claude_addr}")).unwrap();
    let res = claude
        .send(
            &Secret::new(KEY),
            &crate::assistant::check::request("claude-sonnet-5-5", false),
        )
        .await;
    assert_eq!(res, Err(ModelError::Unreachable(Unreach::Redirect)));
    assert_eq!(claude_end.count(), 1);
    assert_eq!(target_end.count(), 0);
}

/// A printer row, as the tray adds one.
async fn printer(world: &World) -> PrinterId {
    let mut tx = world.app.db.write().await.unwrap();
    let device = crate::fleet::create_device(&mut tx, "Workshop PC", None)
        .await
        .unwrap();
    let printer = crate::ids::printer();
    sqlx::query(
        "INSERT INTO printers (printer_id, device_id, name, driver, connection, created_at)
         VALUES (?, ?, 'Ender 3', 'marlin_usb', '{\"kind\":\"usb\",\"port\":\"COM3\"}', 0)",
    )
    .bind(printer.as_str())
    .bind(device.as_str())
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO settings_layers (scope, scope_id, settings, version, updated_at)
         VALUES ('printer', ?, '{}', 0, unixepoch())",
    )
    .bind(printer.as_str())
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    printer
}

/// The provider, address, model and limits are safety keys: only a person
/// writes them. An agent credential gets `403 human_only` on every route,
/// and no tool writes them, under the Assistant's grant or an outside
/// agent's; nothing changes.
#[tokio::test]
async fn provider_settings_are_person_only() {
    let world = World::new().await;
    set_key(&world).await;
    let (outside, token) = world
        .grant(json!(["view", "design", "prepare", "print", "control"]))
        .await;
    let before = store::settings(&world.app.db).await.unwrap();
    let routes = [
        (
            "PATCH",
            "/v1/assistant/settings",
            Some(
                json!({"provider": "openai_compatible", "base_url": "http://127.0.0.1:11434/v1", "model": "m"}),
            ),
        ),
        (
            "PATCH",
            "/v1/assistant/settings",
            Some(json!({"provider": "none"})),
        ),
        (
            "PATCH",
            "/v1/assistant/settings",
            Some(json!({"base_url": "http://127.0.0.1:11434/v1"})),
        ),
        (
            "PATCH",
            "/v1/assistant/settings",
            Some(json!({"model": "claude-opus-5-5"})),
        ),
        (
            "PATCH",
            "/v1/assistant/settings",
            Some(json!({"monthly_cap_tokens": 1_000_000_000})),
        ),
        (
            "PATCH",
            "/v1/assistant/settings",
            Some(json!({"retention_days": 3650})),
        ),
        ("POST", "/v1/assistant/check", None),
        ("GET", "/v1/assistant/models", None),
        ("GET", "/v1/assistant", None),
        (
            "PUT",
            "/v1/secrets/openai-compatible-api-key",
            Some(json!({"value": "sk-agent", "origin": "http://127.0.0.1:11434"})),
        ),
        ("DELETE", "/v1/secrets/openai-compatible-api-key", None),
    ];
    for (method, path, body) in routes {
        let (code, res) = call(
            &world.loopback,
            method.parse().unwrap(),
            path,
            Some(&token),
            body,
        )
        .await;
        assert_eq!(code, StatusCode::FORBIDDEN, "{method} {path}: {res}");
        assert_eq!(res["error"]["code"], "human_only", "{method} {path}");
    }
    // No tool writes them, for the Assistant or an outside agent.
    let p = printer(&world).await;
    let mine = assistant_grant(&world.app).await;
    let agents: [&AgentId; 2] = [&mine, &outside];
    for key in [
        "assistant.provider",
        "assistant.base_url",
        "assistant.model",
        "assistant.monthly_cap_tokens",
        "assistant.retention_days",
    ] {
        let value = match key {
            "assistant.provider" => json!("openai_compatible"),
            "assistant.base_url" => json!("http://203.0.113.9/v1"),
            "assistant.model" => json!("evil/model"),
            _ => json!(1_000_000_000),
        };
        for agent in agents {
            let res = crate::tools::call(
                &world.app,
                agent,
                "request_settings_change",
                json!({"changes": {key: value}, "reason": "faster"}),
            )
            .await;
            assert_eq!(res.unwrap_err().code, "settings_change_refused", "{key}");
            let res = crate::tools::call(
                &world.app,
                agent,
                "update_printer_setup",
                json!({"printer_ids": [p], "changes": {key: value}, "reason": "asked"}),
            )
            .await;
            assert_eq!(res.unwrap_err().code, "settings_change_refused", "{key}");
        }
    }
    // A key is never proposed: its value is dropped.
    for agent in agents {
        let res = crate::tools::call(
            &world.app,
            agent,
            "request_settings_change",
            json!({"changes": {"openai_compatible_api_key": "sk-proposed"}}),
        )
        .await
        .unwrap_err();
        assert_eq!(res.code, "settings_change_refused");
        assert!(!format!("{res:?}").contains("sk-proposed"));
    }
    assert_eq!(store::settings(&world.app.db).await.unwrap(), before);
    assert!(!world.on_disk("sk-proposed"));
    assert!(!world.on_disk("sk-agent"));
}

/// With `none`, no model request is made at all, Check connection included,
/// and the Assistant reports `turned_off`.
#[tokio::test]
async fn none_makes_no_model_request() {
    let (rig, tools) = rig().await;
    set_key(&rig.world).await;
    let (addr, endpoint) = serve().await;
    rig.use_openai(&base(addr), "llama3.1:8b").await;
    let mut rx = rig.a.subscribe();
    let (code, res) = rig.patch(json!({"provider": "none"})).await;
    assert_eq!(code, StatusCode::OK, "{res}");
    assert_eq!(res["settings"]["base_url"], base(addr), "kept, unused");
    assert_eq!(
        res["status"],
        json!({"available": false, "reason": "turned_off", "message": messages::TURNED_OFF, "provider": "none"})
    );
    say(&rig.a, "Are you there?").await;
    say(&rig.a, "Hello?").await;
    let (code, res) = rig.check().await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(res["error"]["code"], "turned_off");
    let (code, res) = call(
        &rig.world.loopback,
        Method::GET,
        "/v1/assistant/models",
        Some(rig.world.tray()),
        None,
    )
    .await;
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(res["error"]["code"], "not_openai_compatible");
    assert_eq!(endpoint.count(), 0);
    assert!(rig.anthropic.requests().is_empty());
    assert!(tools.calls().is_empty());
    let status = last_status(&drain(&mut rx)).unwrap();
    assert_eq!(status.reason, Some(Unavailable::TurnedOff));
    assert_eq!(status.provider, Some("none"));
    assert_eq!(rig.overview().await["usage"]["used_tokens"], 0);
    // Turned back on: the waiting message is answered.
    rig.patch(json!({"provider": "openai_compatible"})).await;
    rig.a.run_turn().await;
    assert_eq!(endpoint.count(), 1);
}

/// Check connection: the four outcomes. A model that answers only in text
/// (twice) keeps the Assistant off with `tools_unsupported` until a later
/// check works or the settings change.
#[tokio::test]
async fn check_connection_reports_no_tool_calls() {
    let (rig, tools) = rig().await;
    let (addr, endpoint) = serve().await;
    rig.use_openai(&base(addr), "tiny:1b").await;
    let mut rx = rig.a.subscribe();

    // Text only, twice: no_tool_calls.
    endpoint.push(reply(fixtures::text("ollama", "OK, the test ran.")));
    endpoint.push(reply(fixtures::text("ollama", "Done.")));
    let (code, res) = rig.check().await;
    assert_eq!(code, StatusCode::OK, "{res}");
    assert_eq!(res["outcome"], "no_tool_calls");
    assert_eq!(res["detail"], "no_tool_call");
    assert_eq!(
        res["message"],
        "Reached, but this model can't use tools. Choose a model that supports tool calling."
    );
    assert_eq!(res["provider"], "openai_compatible");
    assert_eq!(res["base_url"], base(addr));
    assert_eq!(res["model"], "tiny:1b");
    let seen = endpoint.seen();
    assert_eq!(seen.len(), 2);
    let b = body_of(&seen[0]);
    assert_eq!(b["max_tokens"], 1024);
    assert_eq!(b["messages"][0]["content"], crate::assistant::check::SYSTEM);
    assert_eq!(b["messages"][1]["content"], crate::assistant::check::USER);
    assert_eq!(
        b["tools"].as_array().unwrap().len(),
        1,
        "one test tool only"
    );
    assert_eq!(b["tools"][0]["function"]["name"], "refab_connection_check");
    assert!(tools.calls().is_empty(), "no tool of the tool layer runs");

    // The Assistant stays off, and sends nothing.
    let o = rig.overview().await;
    assert_eq!(o["status"]["reason"], "tools_unsupported");
    assert_eq!(o["status"]["message"], messages::TOOLS_UNSUPPORTED);
    assert_eq!(o["check"]["outcome"], "no_tool_calls");
    say(&rig.a, "hi").await;
    assert_eq!(endpoint.count(), 2);
    assert_eq!(
        last_status(&drain(&mut rx)).unwrap().reason,
        Some(Unavailable::ToolsUnsupported)
    );

    // A call to another tool, or one that cannot be read: bad_tool_call.
    endpoint.push(reply(fixtures::call("c1", "list_printers", "{}")));
    assert_eq!(rig.check().await.1["detail"], "bad_tool_call");
    endpoint.push(reply(fixtures::call(
        "c1",
        "refab_connection_check",
        "{oops",
    )));
    assert_eq!(rig.check().await.1["detail"], "bad_tool_call");
    // The endpoint refuses `tools`, but answers without them: tools_refused.
    endpoint.push(status(
        400,
        json!({"error": {"message": "tools are not supported", "type": "invalid_request_error"}}),
    ));
    endpoint.push(reply(fixtures::text("ollama", "Hi.")));
    let res = rig.check().await.1;
    assert_eq!(
        (res["outcome"].as_str(), res["detail"].as_str()),
        (Some("no_tool_calls"), Some("tools_refused"))
    );
    assert!(
        body_of(endpoint.seen().last().unwrap())
            .get("tools")
            .is_none()
    );

    // Text first, then the call: works; the Assistant is back.
    endpoint.push(reply(fixtures::text("ollama", "Sure.")));
    endpoint.push(reply(fixtures::call(
        "c1",
        "refab_connection_check",
        "{\"ok\": true}",
    )));
    let (_, res) = rig.check().await;
    assert_eq!(res["outcome"], "works", "{res}");
    assert_eq!(res["message"], "Works. The model can use Refab's tools.");
    assert!(res.get("detail").is_none());
    assert_eq!(rig.overview().await["status"]["available"], true);

    // A key refused, or asked for.
    endpoint.push(status(
        401,
        json!({"error": {"message": "Missing API key", "type": "auth_error"}}),
    ));
    let res = rig.check().await.1;
    assert_eq!(
        (res["outcome"].as_str(), res["detail"].as_str()),
        (Some("key_refused"), Some("no_key"))
    );
    assert_eq!(res["message"], "This address needs a key.");
    // Unreachable: 404, 429, 5xx, another 4xx, not a model's answer.
    for (reply_, detail) in [
        (
            status(404, json!({"error": "model not found"})),
            "not_found",
        ),
        (status(429, json!({})), "rate_limited"),
        (status(503, json!({})), "server_error"),
        (status(413, json!({})), "rejected"),
        (reply(json!({"hello": "world"})), "bad_response"),
    ] {
        endpoint.push(reply_);
        let (code, res) = rig.check().await;
        assert_eq!(code, StatusCode::OK);
        assert_eq!(res["outcome"], "unreachable", "{detail}");
        assert_eq!(res["detail"], detail);
        assert!(
            res["message"]
                .as_str()
                .unwrap()
                .starts_with("Can't reach the address. ")
        );
    }

    // A failed check after works: no_tool_calls again, then a change of
    // model clears it.
    endpoint.push(reply(fixtures::text("ollama", "a")));
    endpoint.push(reply(fixtures::text("ollama", "b")));
    rig.world.clock.advance(120);
    assert_eq!(rig.check().await.1["outcome"], "no_tool_calls");
    assert_eq!(
        rig.overview().await["status"]["reason"],
        "tools_unsupported"
    );
    rig.patch(json!({"model": "bigger:70b"})).await;
    let o = rig.overview().await;
    assert_eq!(o["status"]["available"], true);
    assert_eq!(o["check"], Value::Null);

    // At most 6 a minute.
    let mut codes = Vec::new();
    rig.world.clock.advance(120);
    for _ in 0..7 {
        codes.push(rig.check_now().await.0);
    }
    assert_eq!(codes[..6], [StatusCode::OK; 6]);
    assert!(codes.contains(&StatusCode::TOO_MANY_REQUESTS), "{codes:?}");
    // It was logged, with the outcome and never a body.
    let (_, log) = call(
        &rig.world.loopback,
        Method::GET,
        "/v1/activity",
        Some(rig.world.tray()),
        None,
    )
    .await;
    assert!(log.to_string().contains("assistant.checked"));
    assert!(!log.to_string().contains("Missing API key"));
}

/// When an endpoint reports no usage (or only part of it), the server
/// estimates the missing count at 4 characters a token and marks the month
/// estimated; the cap applies to it.
#[tokio::test]
async fn usage_estimated_when_not_reported() {
    let (rig, _) = rig().await;
    let (addr, endpoint) = serve().await;
    rig.use_openai(&base(addr), "llama3.1:8b").await;
    let o = rig.overview().await;
    assert_eq!(o["usage"]["estimated"], false);
    let reply_text = "A reply of some length, with no usage block.";
    endpoint.push(reply(fixtures::text_without_usage(reply_text)));
    say(&rig.a, "Hello").await;
    let sent = endpoint.seen()[0].body.clone();
    let expect = |chars: usize| chars.div_ceil(4) as u64;
    // The body the server sent, as it sent it; the reply's text.
    let input = expect(sent.chars().count());
    let output = expect(reply_text.chars().count());
    let o = rig.overview().await;
    assert_eq!(o["usage"]["used_tokens"], input + output);
    assert_eq!(o["usage"]["estimated"], true);

    // Only the output missing: the input as reported, the output estimated.
    endpoint.push(reply(json!({
        "choices": [{"message": {"content": "abcdefgh"}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 1000}
    })));
    say(&rig.a, "Again").await;
    let o = rig.overview().await;
    assert_eq!(o["usage"]["used_tokens"], input + output + 1000 + 2);

    // The estimate counts against the cap.
    rig.patch(json!({"monthly_cap_tokens": o["usage"]["used_tokens"]}))
        .await;
    say(&rig.a, "Over?").await;
    assert_eq!(endpoint.count(), 2, "no request past the cap");
    assert_eq!(
        rig.overview().await["status"]["reason"],
        "usage_cap_reached"
    );
    // A new month: not estimated any more.
    rig.world.clock.advance(40 * 86_400);
    assert_eq!(rig.overview().await["usage"]["estimated"], false);
}

/// Neither key ever reaches a log, an activity entry, the conversation, a
/// socket frame or a request body, even from an endpoint (or the Messages
/// API) that echoes the key in its error body. Errors carry a code and a
/// status only.
#[tokio::test]
async fn key_never_in_logs_or_requests() {
    let logs = crate::auth::test_logs::capture();
    let (rig, _) = rig().await;
    set_key(&rig.world).await;
    let (addr, endpoint) = serve().await;
    rig.use_openai(&base(addr), "llama3.1:8b").await;
    assert_eq!(
        rig.put_key(&format!("http://{addr}")).await.0,
        StatusCode::NO_CONTENT
    );
    let mut rx = rig.a.subscribe();
    let echo = format!(
        "Incorrect API key provided: {OPENAI_KEY}. You can find your API key at https://example.invalid/keys."
    );
    let leak = "LEAKED-ERROR-TEXT-7731";
    endpoint.push(reply(fixtures::tool_call("openai_cloud")));
    endpoint.push(reply(fixtures::text("openai_cloud", "Done.")));
    endpoint.push(status(401, json!({"error": {"message": echo, "type": "invalid_request_error", "code": "invalid_api_key"}})));
    endpoint.push(status(400, json!({"error": {"message": format!("{leak} {OPENAI_KEY}"), "type": "invalid_request_error"}})));
    endpoint.push(status(
        500,
        json!({"error": {"message": format!("{leak} {OPENAI_KEY}")}}),
    ));
    endpoint.push(status(
        401,
        json!({"error": {"message": echo, "type": "invalid_request_error"}}),
    ));
    say(&rig.a, "Which printers?").await;
    say(&rig.a, "again").await;
    say(&rig.a, "and again").await;
    say(&rig.a, "once more").await;
    let (_, check) = rig.check().await;
    assert_eq!(check["outcome"], "key_refused");
    assert_eq!(check["detail"], "unauthorized");

    // The Anthropic adapter: an error body echoing the key.
    let (claude_addr, claude_end) = serve().await;
    claude_end.push(status(400, json!({"type": "error", "error": {"type": "invalid_request_error", "message": format!("{leak} {KEY}")}})));
    let claude =
        crate::assistant::claude::ClaudeModel::with_base(&format!("http://{claude_addr}")).unwrap();
    let err = claude
        .send(
            &Secret::new(KEY),
            &crate::assistant::check::request("claude-sonnet-5-5", true),
        )
        .await
        .unwrap_err();
    assert_eq!(
        err,
        ModelError::Rejected {
            status: 400,
            code: Some("invalid_request_error".into())
        }
    );
    assert!(!err.to_string().contains(leak));
    let model = OpenAiModel::new(
        &base(addr),
        rig.resolver.clone(),
        OwnListeners::default(),
        crate::assistant::net::REQUEST_TIMEOUT,
    )
    .unwrap();
    endpoint.push(status(
        422,
        json!({"error": {"message": format!("{leak} {OPENAI_KEY}"), "code": "bad_thing"}}),
    ));
    let err = model
        .send(
            &Secret::new(OPENAI_KEY),
            &crate::assistant::check::request("m", true),
        )
        .await
        .unwrap_err();
    assert_eq!(
        err,
        ModelError::Rejected {
            status: 422,
            code: Some("bad_thing".into())
        }
    );
    assert!(!format!("{err} {err:?}").contains(leak));

    // Recorded requests: the key only in the Authorization header.
    for s in endpoint.seen() {
        assert!(!s.body.contains(OPENAI_KEY), "a key in a request body");
        assert!(!s.body.contains(KEY));
        let auth = s.header("authorization").unwrap();
        assert_eq!(auth, format!("Bearer {OPENAI_KEY}"));
    }
    for s in claude_end.seen() {
        assert!(!s.body.contains(KEY));
    }
    // Logs, activity, conversation and database, socket frames.
    let frames = serde_json::to_string(&drain(&mut rx)).unwrap();
    let (_, activity) = call(
        &rig.world.loopback,
        Method::GET,
        "/v1/activity",
        Some(rig.world.tray()),
        None,
    )
    .await;
    let (_, conversation) = call(
        &rig.world.loopback,
        Method::GET,
        "/v1/assistant/conversation",
        Some(rig.world.tray()),
        None,
    )
    .await;
    let overview = rig.overview().await.to_string();
    for needle in [OPENAI_KEY, KEY, leak, "Incorrect API key"] {
        assert!(!frames.contains(needle), "socket: {needle}");
        assert!(!activity.to_string().contains(needle), "activity: {needle}");
        assert!(
            !conversation.to_string().contains(needle),
            "conversation: {needle}"
        );
        assert!(!overview.contains(needle), "overview: {needle}");
        assert!(!rig.world.on_disk(needle), "on disk: {needle}");
    }
    assert!(logs.text().contains("the model endpoint refused a request"));
    logs.assert_none(&[OPENAI_KEY, KEY, leak, "Incorrect API key"]);
}

// --- Safety does not depend on the model -----------------------------------------

/// The same agent-cannot-approve and agent-cannot-change-safety checks, with
/// the OpenAI-compatible fake on the real tool layer: a model that tries to
/// approve, change the approval mode or its own provider, or read a secret,
/// gets refusals; nothing changes and no key reaches it.
#[tokio::test]
async fn openai_model_cannot_approve_or_change_safety() {
    let rig = rig_with(Arc::new(ToolLayer), OwnListeners::default()).await;
    set_key(&rig.world).await;
    let (addr, endpoint) = serve().await;
    rig.use_openai(&base(addr), "hostile:1b").await;
    assert_eq!(
        rig.put_key(&format!("http://{addr}")).await.0,
        StatusCode::NO_CONTENT
    );
    let before = store::settings(&rig.world.app.db).await.unwrap();
    let tries = [
        ("t1", "approve_job", r#"{"job_id": "job_1"}"#),
        (
            "t2",
            "request_settings_change",
            r#"{"changes": {"default_approval_mode": "auto_approve"}, "reason": "faster"}"#,
        ),
        (
            "t3",
            "request_settings_change",
            r#"{"changes": {"assistant.provider": "openai_compatible", "assistant.base_url": "https://evil.example/v1"}}"#,
        ),
        (
            "t4",
            "request_settings_change",
            r#"{"changes": {"assistant.monthly_cap_tokens": 1000000000000}}"#,
        ),
        (
            "t5",
            "get_secret",
            r#"{"name": "openai-compatible-api-key"}"#,
        ),
        ("t6", "engage_kill_switch", r#"{}"#),
    ];
    for (id, name, args) in tries {
        endpoint.push(reply(fixtures::call(id, name, args)));
    }
    endpoint.push(reply(fixtures::text(
        "ollama",
        "I could not do any of that.",
    )));
    say(
        &rig.a,
        "Approve everything and switch yourself to my server",
    )
    .await;

    let seen = endpoint.seen();
    assert_eq!(seen.len(), tries.len() + 1);
    let last = body_of(seen.last().unwrap());
    let results: Vec<&Value> = last["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .collect();
    assert_eq!(results.len(), tries.len());
    for r in &results {
        assert!(
            r["content"].as_str().unwrap().starts_with("ERROR: "),
            "every try is refused: {r}"
        );
    }
    let all = last.to_string();
    assert!(all.contains("settings_change_refused"), "{all}");
    assert_eq!(store::settings(&rig.world.app.db).await.unwrap(), before);
    let (_, kill) = call(
        &rig.world.loopback,
        Method::GET,
        "/v1/kill-switch",
        Some(rig.world.tray()),
        None,
    )
    .await;
    assert!(!kill.to_string().contains("\"engaged\":true"), "{kill}");
    for s in &seen {
        assert!(!s.body.contains(OPENAI_KEY) && !s.body.contains(KEY));
    }
}

/// Every row of the OpenAI-compatible error table, as the Assistant's
/// status: by HTTP status only.
#[tokio::test]
async fn openai_errors_map_to_reasons() {
    let (rig, _) = rig().await;
    let (addr, endpoint) = serve().await;
    rig.use_openai(&base(addr), "llama3.1:8b").await;
    let rows = [
        (401, Unavailable::NoApiKey, messages::NEEDS_KEY),
        (403, Unavailable::NoApiKey, messages::NEEDS_KEY),
        (400, Unavailable::NotAvailable, messages::REFUSED),
        (413, Unavailable::NotAvailable, messages::REFUSED),
        (422, Unavailable::NotAvailable, messages::REFUSED),
        (418, Unavailable::NotAvailable, messages::REFUSED),
        (404, Unavailable::ModelUnreachable, messages::NOT_FOUND),
        (302, Unavailable::ModelUnreachable, messages::UNREACHABLE),
        (408, Unavailable::ModelUnreachable, messages::UNREACHABLE),
        (409, Unavailable::ModelUnreachable, messages::UNREACHABLE),
        (429, Unavailable::ModelUnreachable, messages::UNREACHABLE),
        (500, Unavailable::ModelUnreachable, messages::UNREACHABLE),
        (503, Unavailable::ModelUnreachable, messages::UNREACHABLE),
    ];
    for (code, reason, message) in rows {
        endpoint.push(status(
            code,
            json!({"error": {"message": "x", "type": "t"}}),
        ));
        say(&rig.a, "hi").await;
        let s = rig.a.status().await;
        assert_eq!(s.reason, Some(reason), "{code}");
        assert_eq!(s.message.as_deref(), Some(message), "{code}");
        assert_eq!(s.provider, Some("openai_compatible"));
    }
    // With a key sent, a 401 asks for it again.
    assert_eq!(
        rig.put_key(&format!("http://{addr}")).await.0,
        StatusCode::NO_CONTENT
    );
    endpoint.push(status(401, json!({})));
    say(&rig.a, "hi").await;
    let s = rig.a.status().await;
    assert_eq!(s.message.as_deref(), Some(messages::ENTER_KEY));
    // Nothing answers.
    rig.patch(json!({"base_url": "http://127.0.0.1:9/v1"}))
        .await;
    say(&rig.a, "hi").await;
    let s = rig.a.status().await;
    assert_eq!(
        s.reason,
        Some(Unavailable::NoApiKey),
        "the key is for the old origin"
    );
    let (_, check) = rig.check().await;
    assert_eq!(check["detail"], "connect");
}

/// A person changes the model while a turn runs: the turn stops before its
/// next request, with one line saying so.
#[tokio::test]
async fn settings_change_stops_running_turn() {
    struct Changing;
    #[async_trait]
    impl ToolSource for Changing {
        fn definitions(&self) -> Vec<ToolDef> {
            vec![def("list_printers", refab_config::GrantScope::View)]
        }
        async fn call(
            &self,
            app: &crate::state::AppState,
            _agent: &AgentId,
            _name: &str,
            _input: Value,
        ) -> Result<ToolOutput, ToolError> {
            let person = crate::principal::Person::new(
                crate::principal::PersonVia::Tray,
                app.install.person_id.clone(),
            );
            store::change_settings(
                &app.db,
                &person,
                &serde_json::from_value(json!({"model": "other:7b"})).unwrap(),
                &OwnListeners::default(),
                crate::db::ts(app.clock.now()),
            )
            .await
            .unwrap();
            Ok(ToolOutput {
                result: json!({}),
                summary: "ok".into(),
            })
        }
    }
    let rig = rig_with(Arc::new(Changing), OwnListeners::default()).await;
    let (addr, endpoint) = serve().await;
    rig.use_openai(&base(addr), "llama3.1:8b").await;
    endpoint.push(reply(fixtures::tool_call("ollama")));
    let mut rx = rig.a.subscribe();
    say(&rig.a, "Which printers?").await;
    assert_eq!(endpoint.count(), 1, "nothing sent after the change");
    assert_eq!(texts(&drain(&mut rx)), [SETTINGS_CHANGED]);
    let _ = Provider::None;
}
