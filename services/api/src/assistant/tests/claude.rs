//! The real model client against a fake Messages API on 127.0.0.1: what it
//! sends, how it maps failures, and that the key is never logged.

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde_json::{Value, json};

use super::*;
use crate::assistant::claude::{API_VERSION, ClaudeModel, FALLBACK_BETA};
use crate::assistant::frames::Unavailable;
use crate::assistant::model::{Model, ModelError, ModelMessage, ModelRequest, Role};

/// One request the fake API saw: its headers (name, value) and body.
type Seen = (Vec<(String, String)>, Value);

/// What the fake API answers next.
#[derive(Clone, Copy)]
enum Answer {
    Reply,
    Unauthorized,
    Overloaded,
    /// 400 for a request that asks for fallbacks; a reply otherwise.
    NoFallbacks,
    /// 400 "a thinking block does not belong" for a request whose history
    /// holds a thinking block; a reply otherwise.
    ThinkingMismatch,
    /// That 400 for every request.
    AlwaysThinkingMismatch,
}

/// The 400 the API answers for a thinking block from another conversation.
fn thinking_mismatch() -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"type": "error", "error": {"type": "invalid_request_error",
            "message": "messages.1.content.0: Invalid `signature` in `thinking` block: this thinking block does not belong to this conversation"}})),
    )
        .into_response()
}

#[derive(Clone)]
struct Fake {
    answer: Arc<Mutex<Answer>>,
    /// Each request's headers (name: value) and body.
    seen: Arc<Mutex<Vec<Seen>>>,
}

async fn messages(
    State(fake): State<Fake>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let pairs = headers
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or("").to_owned()))
        .collect();
    let asks_fallbacks = body.get("fallbacks").is_some();
    let has_thinking = body["messages"].as_array().is_some_and(|ms| {
        ms.iter().any(|m| {
            m["content"].as_array().is_some_and(|c| {
                c.iter()
                    .any(|b| b["type"] == "thinking" || b["type"] == "redacted_thinking")
            })
        })
    });
    fake.seen.lock().unwrap().push((pairs, body));
    if headers.get("x-api-key").and_then(|v| v.to_str().ok()) != Some(KEY) {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}})),
        )
            .into_response();
    }
    let answer = *fake.answer.lock().unwrap();
    match answer {
        Answer::Unauthorized => (
            StatusCode::UNAUTHORIZED,
            Json(json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}})),
        )
            .into_response(),
        Answer::Overloaded => (
            StatusCode::from_u16(529).unwrap(),
            Json(json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}})),
        )
            .into_response(),
        Answer::NoFallbacks if asks_fallbacks => (
            StatusCode::BAD_REQUEST,
            Json(json!({"type": "error", "error": {"type": "invalid_request_error", "message": "fallbacks: this beta is not enabled for your organization"}})),
        )
            .into_response(),
        Answer::ThinkingMismatch if has_thinking => thinking_mismatch(),
        Answer::AlwaysThinkingMismatch => thinking_mismatch(),
        Answer::Reply | Answer::NoFallbacks | Answer::ThinkingMismatch => Json(json!({
            "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-sonnet-5-5",
            "content": [{"type": "text", "text": "Hello from the fake API."}],
            "stop_reason": "end_turn",
            "usage": {"input_tokens": 12, "output_tokens": 7, "cache_read_input_tokens": 3}
        }))
        .into_response(),
    }
}

async fn serve_fake() -> (String, Fake) {
    let fake = Fake {
        answer: Arc::new(Mutex::new(Answer::Reply)),
        seen: Arc::default(),
    };
    let app = axum::Router::new()
        .route("/v1/messages", post(messages))
        .with_state(fake.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), fake)
}

fn request() -> ModelRequest {
    ModelRequest {
        model: "claude-sonnet-5-5".into(),
        max_tokens: 1000,
        system: "system".into(),
        messages: vec![ModelMessage {
            role: Role::User,
            content: vec![json!({"type": "text", "text": "hi"})],
        }],
        tools: Vec::new(),
    }
}

/// The request the client sends: the key only in `x-api-key`, the API
/// version, automatic caching and low effort; failures map to the
/// Assistant's states.
#[tokio::test]
async fn claude_client_speaks_the_messages_api() {
    let (base, fake) = serve_fake().await;
    let model = ClaudeModel::with_base(&base).unwrap();
    let key = Secret::new(KEY);

    let res = model.send(&key, &request()).await.unwrap();
    assert_eq!(res.texts(), ["Hello from the fake API."]);
    assert_eq!(res.usage.total(), 22);
    let (headers, body) = fake.seen.lock().unwrap()[0].clone();
    let header = |n: &str| headers.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
    assert_eq!(header("x-api-key").as_deref(), Some(KEY));
    assert_eq!(header("anthropic-version").as_deref(), Some(API_VERSION));
    assert_eq!(header("anthropic-beta").as_deref(), Some(FALLBACK_BETA));
    assert!(header("authorization").is_none());
    assert!(
        !body.to_string().contains(KEY),
        "the key is never in the body"
    );
    assert_eq!(body["cache_control"], json!({"type": "ephemeral"}));
    assert_eq!(body["output_config"], json!({"effort": "low"}));
    assert_eq!(body["fallbacks"], "default");
    assert!(body.get("thinking").is_none() && body.get("temperature").is_none());

    *fake.answer.lock().unwrap() = Answer::Unauthorized;
    assert_eq!(
        model.send(&key, &request()).await,
        Err(ModelError::Unauthorized { key_sent: true })
    );
    *fake.answer.lock().unwrap() = Answer::Overloaded;
    assert!(matches!(
        model.send(&key, &request()).await,
        Err(ModelError::Unreachable(_))
    ));

    // An account without the fallback beta: sent again without it, and
    // never asked for again.
    *fake.answer.lock().unwrap() = Answer::NoFallbacks;
    let before = fake.seen.lock().unwrap().len();
    assert!(model.send(&key, &request()).await.is_ok());
    assert!(model.send(&key, &request()).await.is_ok());
    let seen = fake.seen.lock().unwrap()[before..].to_vec();
    assert_eq!(seen.len(), 3);
    assert!(seen[0].1.get("fallbacks").is_some());
    assert!(seen[1..].iter().all(|(h, b)| {
        b.get("fallbacks").is_none() && !h.iter().any(|(k, _)| k == "anthropic-beta")
    }));

    // Nothing listens here: unreachable.
    let gone = ClaudeModel::with_base("http://127.0.0.1:9").unwrap();
    assert!(matches!(
        gone.send(&key, &request()).await,
        Err(ModelError::Unreachable(_))
    ));
}

/// The key never reaches the log: not in a success, a refused key, an
/// overloaded service, or an Assistant turn on the real client.
#[tokio::test]
async fn api_key_never_logged() {
    let logs = crate::auth::test_logs::capture();
    let (base, fake) = serve_fake().await;
    let world = World::new().await;
    set_key(&world).await;
    let model = Arc::new(ClaudeModel::with_base(&base).unwrap());
    let a = crate::assistant::install(
        &world.app,
        model.clone(),
        FakeTools::new(),
        Limits::default(),
    );
    let mut rx = a.subscribe();

    say(&a, "Hello").await;
    assert_eq!(texts(&drain(&mut rx)), ["Hello from the fake API."]);
    *fake.answer.lock().unwrap() = Answer::Unauthorized;
    say(&a, "Again").await;
    assert_eq!(
        last_status(&drain(&mut rx)).unwrap().reason,
        Some(Unavailable::NoApiKey)
    );
    *fake.answer.lock().unwrap() = Answer::Overloaded;
    say(&a, "Once more").await;
    assert_eq!(
        last_status(&drain(&mut rx)).unwrap().reason,
        Some(Unavailable::ModelUnreachable)
    );
    let _ = model.send(&Secret::new(KEY), &request()).await;
    assert!(fake.seen.lock().unwrap().len() >= 4);

    let text = logs.text();
    assert!(
        text.contains("the model API refused a request"),
        "the refusals were logged (without the key)"
    );
    logs.assert_none(&[KEY]);
}

/// A history with thinking blocks: the person's message, the model's reply
/// (thinking, redacted thinking and text), and the next message.
fn request_with_thinking() -> ModelRequest {
    let mut r = request();
    r.messages.push(ModelMessage {
        role: Role::Assistant,
        content: vec![
            json!({"type": "thinking", "thinking": "", "signature": "from-another-key"}),
            json!({"type": "redacted_thinking", "data": "xyz"}),
            json!({"type": "text", "text": "Hello."}),
        ],
    });
    r.messages.push(ModelMessage {
        role: Role::Assistant,
        content: vec![json!({"type": "thinking", "thinking": "", "signature": "s"})],
    });
    r.messages.push(ModelMessage {
        role: Role::User,
        content: vec![json!({"type": "text", "text": "Again"})],
    });
    r
}

/// A 400 saying a thinking block does not belong to this conversation: the
/// same request is sent once more with every thinking block left out (a
/// message left empty dropped), and that answer is the reply. A second such
/// 400 is the ordinary error, after exactly one resend; a request without
/// thinking blocks is never sent again.
#[tokio::test]
async fn thinking_mismatch_strips_and_retries_once() {
    let logs = crate::auth::test_logs::capture();
    let (base, fake) = serve_fake().await;
    let model = ClaudeModel::with_base(&base).unwrap();
    let key = Secret::new(KEY);

    *fake.answer.lock().unwrap() = Answer::ThinkingMismatch;
    let res = model.send(&key, &request_with_thinking()).await.unwrap();
    assert_eq!(res.texts(), ["Hello from the fake API."]);
    let seen = fake.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2, "sent once, then once more");
    let first = seen[0].1["messages"].to_string();
    assert!(first.contains("from-another-key") && first.contains("redacted_thinking"));
    let second = &seen[1].1;
    assert!(!second["messages"].to_string().contains("thinking"));
    assert_eq!(
        second["messages"],
        json!([
            {"role": "user", "content": [{"type": "text", "text": "hi"}]},
            {"role": "assistant", "content": [{"type": "text", "text": "Hello."}]},
            {"role": "user", "content": [{"type": "text", "text": "Again"}]},
        ]),
        "the rest of the history is sent as it was"
    );
    assert_eq!(second["system"], seen[0].1["system"]);
    assert_eq!(second["fallbacks"], "default");

    // The resend fails the same way: the ordinary error, no third request.
    *fake.answer.lock().unwrap() = Answer::AlwaysThinkingMismatch;
    let before = fake.seen.lock().unwrap().len();
    assert_eq!(
        model.send(&key, &request_with_thinking()).await,
        Err(ModelError::Rejected {
            status: 400,
            code: Some("invalid_request_error".into())
        })
    );
    assert_eq!(fake.seen.lock().unwrap().len() - before, 2);

    // No thinking block to drop: not sent again.
    let before = fake.seen.lock().unwrap().len();
    assert!(matches!(
        model.send(&key, &request()).await,
        Err(ModelError::Rejected { status: 400, .. })
    ));
    assert_eq!(fake.seen.lock().unwrap().len() - before, 1);

    // The API's message is read, never logged.
    logs.assert_none(&["does not belong", "from-another-key", KEY]);
}
