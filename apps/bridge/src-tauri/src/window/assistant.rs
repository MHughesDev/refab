//! The Assistant in the window (W-06; `desktop-app.md`, "As built (W-06):
//! the Assistant page"; `app-socket.md`).
//!
//! The window never opens a socket. Rust holds the app's one connection to
//! `GET /v1/app/socket` on 127.0.0.1, with the tray credential, which never
//! leaves Rust ([`crate::http::TrayClient::open_socket`]):
//! - [`AssistantLink::start`] (the `assistant_connect` command) starts it
//!   once; it connects again by itself after a close, with the credential of
//!   the server running then;
//! - every server frame of a known type, at most [`MAX_IN`] bytes and never
//!   one that holds the credential, goes to the window through a [`Sink`]
//!   (the shell emits [`EVENT`]); so do `{"type": "window.link", "open"}`
//!   frames when the socket opens or closes;
//! - [`AssistantLink::send`] (the `assistant_send` command, a press) sends
//!   one app → server frame that [`check_outbound`] accepts, and only while
//!   the socket is open: nothing is queued, so nothing is replayed after a
//!   reconnect.
//!
//! The socket never carries a human-only action or a secret: those are the
//! window's own pressed commands and `api` routes. Frames are never logged.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use crate::commands::UiError;
use crate::http::TrayClient;

/// The app socket's path on the server.
pub const SOCKET_PATH: &str = "/v1/app/socket";

/// The app event that carries frames to the window.
pub const EVENT: &str = "refab://assistant";

/// The largest app → server frame (`app-socket.md`, "Framing and limits").
pub const MAX_OUT: usize = 64 * 1024;

/// The largest server → app frame handed to the window.
pub const MAX_IN: usize = 1024 * 1024;

/// A person's message: 1–8000 characters.
pub const MAX_TEXT_CHARS: usize = 8000;

/// How long to wait before connecting again.
pub const RETRY: Duration = Duration::from_secs(2);

/// The server → app frame types (`app-socket.md`, "Server → app").
pub const INBOUND_TYPES: &[&str] = &[
    "assistant.status",
    "assistant.text",
    "assistant.a2ui",
    "user.text",
    "event",
    "design.progress",
    "error",
];

/// The Refab catalog's source, built into the app: the human-only names the
/// window refuses are read from it ([`catalog_human_only_names`]), so a card
/// or function the catalog gains is refused without a change here.
const CATALOG_SOURCE: &str = include_str!("../../../../mobile/src/a2ui/catalogs/refab-catalog.ts");

/// The human-only functions and components the catalog source declares:
/// each `humanOnlyFunction('name'` and `humanOnlyComponent('name'`, and each
/// key of its `HUMAN_ONLY_COMPONENTS` map.
pub fn catalog_human_only_names(source: &str) -> Vec<String> {
    fn plain(name: &str) -> bool {
        !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric())
    }
    let mut names = Vec::new();
    for marker in ["humanOnlyFunction('", "humanOnlyComponent('"] {
        for (i, _) in source.match_indices(marker) {
            let rest = &source[i + marker.len()..];
            // `plain` skips the helpers' own definitions.
            if let Some(end) = rest.find('\'')
                && plain(&rest[..end])
            {
                names.push(rest[..end].to_owned());
            }
        }
    }
    if let Some(start) = source.find("HUMAN_ONLY_COMPONENTS: ReadonlyMap") {
        let map = &source[start..];
        let map = &map[..map.find("]);").unwrap_or(map.len())];
        for line in map.lines() {
            if let Some(rest) = line.trim_start().strip_prefix("['")
                && let Some(end) = rest.find('\'')
                && plain(&rest[..end])
            {
                names.push(rest[..end].to_owned());
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

/// Every human-only name the window refuses: the catalog's
/// ([`catalog_human_only_names`]) and the [`REFUSED_FLOOR`].
pub fn human_only_names() -> &'static [String] {
    static NAMES: std::sync::LazyLock<Vec<String>> = std::sync::LazyLock::new(|| {
        let mut names = catalog_human_only_names(CATALOG_SOURCE);
        names.extend(REFUSED_FLOOR.iter().map(|s| (*s).to_owned()));
        names.sort();
        names.dedup();
        names
    });
    &NAMES
}

/// Whether `word` is a human-only function or component.
pub fn is_human_only_name(word: &str) -> bool {
    human_only_names().iter().any(|n| n == word)
}

/// Refused even if the catalog source could not be read: the human-only
/// names as of W-06, and those `app-socket.md` names before the catalog has
/// them (`dismissProposal`, `checkAssistantConnection`). The catalog's own
/// list is added to these, never replaces them.
pub const REFUSED_FLOOR: &[&str] = &[
    // Functions.
    "approveJob",
    "denyJob",
    "cancelJob",
    "stopPrinter",
    "engageKillSwitch",
    "submitSecret",
    "saveSettings",
    "dismissProposal",
    "checkAssistantConnection",
    "openScaleCard",
    "uploadPhoto",
    "removePhoto",
    "finishCapture",
    "approveDesign",
    "setComputePin",
    "detectCompute",
    "renameProject",
    "archiveProject",
    "exportProject",
    "deleteProject",
    "importProject",
    "editProjectNote",
    "deleteProjectNote",
    // Components.
    "ApprovalCard",
    "CancelJobButton",
    "StopPrinterButton",
    "KillSwitch",
    "SecureInput",
    "SettingsCard",
    "CaptureCard",
    "ApproveDesignButton",
    "ComputeTierCard",
    "ProjectCard",
    "ProjectImportCard",
];

/// Where frames for the window go (the shell emits [`EVENT`]).
pub type Sink = Arc<dyn Fn(Value) + Send + Sync>;

/// The client of the server running now, if any.
pub type ClientSource = Arc<dyn Fn() -> Option<TrayClient> + Send + Sync>;

fn refuse(code: &str, message: &str) -> UiError {
    UiError {
        code: code.into(),
        message: message.into(),
    }
}

fn not_allowed() -> UiError {
    refuse(
        "not_allowed",
        "The chat cannot send that. Nothing was sent.",
    )
}

fn names_human_only(text: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .any(is_human_only_name)
}

/// Whether any key or string anywhere in `v` names a human-only function or
/// component.
fn mentions_human_only(v: &Value) -> bool {
    match v {
        Value::String(s) => names_human_only(s),
        Value::Array(items) => items.iter().any(mentions_human_only),
        Value::Object(map) => map
            .iter()
            .any(|(k, v)| names_human_only(k) || mentions_human_only(v)),
        _ => false,
    }
}

fn only_keys(map: &Map<String, Value>, allowed: &[&str], required: &[&str]) -> bool {
    map.keys().all(|k| allowed.contains(&k.as_str()))
        && required.iter().all(|k| map.contains_key(*k))
}

fn short_string(v: &Value) -> bool {
    v.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 200)
}

fn message_id(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        (1..=64).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    })
}

fn user_text(frame: &Map<String, Value>) -> bool {
    only_keys(
        frame,
        &["type", "message_id", "text"],
        &["type", "message_id", "text"],
    ) && message_id(&frame["message_id"])
        && frame["text"].as_str().is_some_and(|t| {
            let n = t.chars().count();
            (1..=MAX_TEXT_CHARS).contains(&n)
        })
}

fn agent_action(frame: &Map<String, Value>) -> bool {
    if !only_keys(frame, &["type", "message"], &["type", "message"]) {
        return false;
    }
    let Some(message) = frame["message"].as_object() else {
        return false;
    };
    if !only_keys(message, &["version", "action"], &["version", "action"])
        || message["version"] != "1.0"
    {
        return false;
    }
    let Some(action) = message["action"].as_object() else {
        return false;
    };
    let keys = [
        "name",
        "surfaceId",
        "sourceComponentId",
        "timestamp",
        "context",
    ];
    if !only_keys(action, &keys, &keys)
        || !["name", "surfaceId", "sourceComponentId", "timestamp"]
            .iter()
            .all(|k| short_string(&action[*k]))
    {
        return false;
    }
    let Some(context) = action["context"].as_object() else {
        return false;
    };
    context.len() <= 16
        && context.iter().all(|(k, v)| {
            k.len() <= 64
                && match v {
                    Value::String(s) => s.len() <= 1000,
                    Value::Null | Value::Bool(_) | Value::Number(_) => true,
                    _ => false,
                }
        })
}

/// Check one app → server frame from the window and give it back encoded.
/// Only `user.text` and an agent card's A2UI `action` pass (see the module
/// docs); anything that names a human-only function or component is
/// refused, before the server's own check.
pub fn check_outbound(frame: &Value) -> Result<String, UiError> {
    let Some(map) = frame.as_object() else {
        return Err(not_allowed());
    };
    let ok = match map.get("type").and_then(Value::as_str) {
        Some("user.text") => user_text(map),
        Some("a2ui") => agent_action(map) && !mentions_human_only(frame),
        _ => false,
    };
    if !ok {
        tracing::warn!("the window's chat tried a frame it may not send: refused");
        return Err(not_allowed());
    }
    let text = frame.to_string();
    if text.len() > MAX_OUT {
        return Err(refuse("too_large", "That message is too long."));
    }
    Ok(text)
}

/// A server frame for the window: a JSON object of a known type, at most
/// [`MAX_IN`] bytes. Anything else is dropped.
pub fn check_inbound(text: &str) -> Option<Value> {
    if text.len() > MAX_IN {
        return None;
    }
    let frame: Value = serde_json::from_str(text).ok()?;
    let kind = frame.get("type")?.as_str()?;
    INBOUND_TYPES.contains(&kind).then_some(frame)
}

/// The window's link to the app socket.
#[derive(Clone)]
pub struct AssistantLink {
    inner: Arc<Inner>,
}

struct Inner {
    started: AtomicBool,
    open: AtomicBool,
    out: Mutex<Option<mpsc::UnboundedSender<String>>>,
    retry: Duration,
}

impl std::fmt::Debug for AssistantLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AssistantLink")
            .field("open", &self.is_open())
            .finish_non_exhaustive()
    }
}

impl Default for AssistantLink {
    fn default() -> Self {
        Self::new()
    }
}

impl AssistantLink {
    /// A link that connects again [`RETRY`] after a close.
    pub fn new() -> Self {
        Self::with_retry(RETRY)
    }

    /// A link with another wait between connections (tests).
    pub fn with_retry(retry: Duration) -> Self {
        AssistantLink {
            inner: Arc::new(Inner {
                started: AtomicBool::new(false),
                open: AtomicBool::new(false),
                out: Mutex::new(None),
                retry,
            }),
        }
    }

    /// Whether the socket is open now.
    pub fn is_open(&self) -> bool {
        self.inner.open.load(Ordering::SeqCst)
    }

    /// Start the link, once (later calls do nothing): it connects whenever
    /// `source` gives a client and hands frames to `sink`. Needs a Tokio
    /// runtime.
    pub fn start(&self, source: ClientSource, sink: Sink) {
        if self.inner.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let inner = self.inner.clone();
        tokio::spawn(async move {
            loop {
                if let Some(client) = source() {
                    match client.open_socket(SOCKET_PATH).await {
                        Ok(socket) => pump(&inner, &client, socket, &sink).await,
                        Err(e) => {
                            tracing::info!(code = %e.code, "the Assistant's socket did not open");
                        }
                    }
                }
                tokio::time::sleep(inner.retry).await;
            }
        });
    }

    /// Send one frame from the window, if [`check_outbound`] takes it and
    /// the socket is open now. Never queued.
    pub fn send(&self, frame: &Value) -> Result<(), UiError> {
        let text = check_outbound(frame)?;
        let out = self.inner.out.lock().unwrap_or_else(|e| e.into_inner());
        match out.as_ref() {
            Some(tx) if self.is_open() => tx.send(text).map_err(|_| not_connected()),
            _ => Err(not_connected()),
        }
    }
}

fn not_connected() -> UiError {
    refuse(
        "not_connected",
        "The Assistant is not connected right now. Try again in a moment.",
    )
}

fn link_frame(open: bool) -> Value {
    json!({"type": "window.link", "open": open})
}

async fn pump(inner: &Inner, client: &TrayClient, socket: crate::http::AppSocket, sink: &Sink) {
    let (mut write, mut read) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    *inner.out.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    inner.open.store(true, Ordering::SeqCst);
    sink(link_frame(true));
    loop {
        tokio::select! {
            incoming = read.next() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    if client.holds_credential(text.as_bytes()) {
                        tracing::error!("a socket frame held the tray credential: withheld");
                        continue;
                    }
                    if let Some(frame) = check_inbound(text.as_str()) {
                        sink(frame);
                    }
                }
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                Some(Ok(_)) => {}
            },
            outgoing = rx.recv() => match outgoing {
                Some(text) => {
                    if write.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                None => break,
            },
        }
    }
    // Whatever was not sent is dropped: nothing is replayed later.
    inner.open.store(false, Ordering::SeqCst);
    *inner.out.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let _ = write.close().await;
    sink(link_frame(false));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(context: Value) -> Value {
        json!({"type": "a2ui", "message": {"version": "1.0", "action": {
            "name": "printer_picked",
            "surfaceId": "srf_1",
            "sourceComponentId": "root",
            "timestamp": "2027-01-15T10:00:00Z",
            "context": context,
        }}})
    }

    #[test]
    fn chat_text_and_agent_actions_pass() {
        let text = json!({"type": "user.text", "message_id": "m_1-a", "text": "Print the benchy"});
        assert!(check_outbound(&text).is_ok());
        assert!(
            check_outbound(&action(
                json!({"printerId": "prn_1", "n": 2, "ok": true, "x": null})
            ))
            .is_ok()
        );
    }

    #[test]
    fn anything_else_is_refused() {
        let long = "x".repeat(MAX_TEXT_CHARS + 1);
        let many: Map<String, Value> = (0..17).map(|i| (format!("k{i}"), json!(i))).collect();
        for bad in [
            json!("user.text"),
            json!({"type": "user.text", "message_id": "m1", "text": ""}),
            json!({"type": "user.text", "message_id": "m1", "text": long}),
            json!({"type": "user.text", "message_id": "m 1", "text": "hi"}),
            json!({"type": "user.text", "message_id": "m1", "text": "hi", "as": "agent"}),
            json!({"type": "user.file", "file_id": "fil_1", "name": "a.stl"}),
            json!({"type": "approve", "job_id": "job_1"}),
            json!({"type": "secret", "value": "sk-ant"}),
            json!({"type": "stop", "printer_id": "prn_1"}),
            action(json!({"printerId": {"@path": "/x"}})),
            action(json!({"list": [1, 2]})),
            action(Value::Object(many)),
            action(json!({"fn": "approveJob"})),
            action(json!({"card": "the SettingsCard here"})),
            action(json!({"approveDesign": true})),
            json!({"type": "a2ui", "message": {"version": "1.0", "callAgentFunction": {}}}),
            json!({"type": "a2ui", "message": {"version": "1.0", "error": {"code": "X"}}}),
            json!({"type": "a2ui", "message": {"version": "1.0", "rendererFunctionResponse": {}}}),
            json!({"type": "a2ui", "message": {"version": "0.8", "action": {}}}),
            json!({"type": "a2ui", "message": action(json!({}))["message"], "metadata": {}}),
        ] {
            assert!(check_outbound(&bad).is_err(), "{bad}");
        }
        // Only the refusal's words, never the frame.
        let e = check_outbound(&json!({"type": "secret"})).unwrap_err();
        assert_eq!(e.code, "not_allowed");
    }

    #[test]
    fn only_known_server_frames_reach_the_window() {
        assert!(
            check_inbound(r#"{"type":"assistant.text","message_id":"asm_1","text":"Hi"}"#)
                .is_some()
        );
        assert!(
            check_inbound(r#"{"type":"assistant.status","available":false,"reason":"turned_off"}"#)
                .is_some()
        );
        assert!(check_inbound(r#"{"type":"something.else"}"#).is_none());
        assert!(check_inbound("not json").is_none());
        assert!(check_inbound(r#"["assistant.text"]"#).is_none());
        let big = format!(
            r#"{{"type":"assistant.text","text":"{}"}}"#,
            "x".repeat(MAX_IN)
        );
        assert!(check_inbound(&big).is_none());
    }
}
