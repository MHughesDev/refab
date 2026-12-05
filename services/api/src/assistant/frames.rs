//! The app socket's frames (app-socket.md): [`ServerFrame`] out, [`AppFrame`]
//! in, and the checks every inbound frame passes before anything happens.
//! Only conversation comes in: never a secret, never a human-only action.

use serde::Serialize;
use serde_json::{Map, Value};

use super::cards::{HUMAN_ONLY_COMPONENTS, HUMAN_ONLY_FUNCTIONS};
use crate::notifications::AppEvent;

/// The largest app → server message.
pub const MAX_IN_BYTES: usize = 64 * 1024;
/// The largest server → app message.
pub const MAX_OUT_BYTES: usize = 1024 * 1024;
/// The longest `user.text`, in characters.
pub const MAX_TEXT_CHARS: usize = 8000;
/// The most keys in an A2UI action's context.
pub const MAX_CONTEXT_KEYS: usize = 16;

/// Why the Assistant cannot answer (the app's `AssistantUnavailableReason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Unavailable {
    /// The provider is `none`: no model request is made (ADR-0038).
    TurnedOff,
    /// No model API key, or the model API refused it.
    NoApiKey,
    /// The model API could not be reached or is overloaded.
    ModelUnreachable,
    /// This month's tokens reached the cap.
    UsageCapReached,
    /// The kill switch suspended the Assistant's grant.
    SuspendedByKillSwitch,
    /// No grant, a revoked grant, or the model API refused the request.
    NotAvailable,
    /// The last Check connection of the saved settings found the model
    /// cannot call tools.
    ToolsUnsupported,
}

/// The Assistant's availability, as `assistant.status` carries it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Status {
    /// Can it answer?
    pub available: bool,
    /// Why not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Unavailable>,
    /// One sentence for the person.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// `anthropic`, `openai_compatible` or `none`, so the app can word its
    /// notice. Never a key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<&'static str>,
}

impl Status {
    /// Available.
    pub fn up() -> Self {
        Status {
            available: true,
            reason: None,
            message: None,
            provider: None,
        }
    }

    /// Not available, and why.
    pub fn down(reason: Unavailable, message: impl Into<String>) -> Self {
        Status {
            available: false,
            reason: Some(reason),
            message: Some(message.into()),
            provider: None,
        }
    }

    /// The same status, naming the provider.
    pub fn with_provider(mut self, provider: &'static str) -> Self {
        self.provider = Some(provider);
        self
    }
}

/// Server → app.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type")]
pub enum ServerFrame {
    /// The Assistant's reply text.
    #[serde(rename = "assistant.text")]
    AssistantText {
        /// `asm_…`.
        message_id: String,
        /// The text.
        text: String,
    },
    /// An A2UI v1.0 agent-to-renderer message.
    #[serde(rename = "assistant.a2ui")]
    AssistantA2ui {
        /// The message.
        payload: Value,
    },
    /// The Assistant's availability.
    #[serde(rename = "assistant.status")]
    AssistantStatus(Status),
    /// A person's message, as stored (shown on every socket).
    #[serde(rename = "user.text")]
    UserText {
        /// The app's ID for it.
        message_id: String,
        /// The text.
        text: String,
    },
    /// An in-app event.
    #[serde(rename = "event")]
    Event {
        /// The event.
        event: AppEvent,
    },
    /// A refused frame.
    #[serde(rename = "error")]
    Error(Refused),
}

/// Why an inbound frame was refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Refused {
    /// `bad_frame`, `too_large`, `human_only` or `not_allowed`.
    pub code: &'static str,
    /// For the person and the app's log.
    pub message: String,
    /// The refused frame's `message_id`, if it had one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
}

impl Refused {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Refused {
            code,
            message: message.into(),
            message_id: None,
        }
    }

    fn bad(message: impl Into<String>) -> Self {
        Refused::new("bad_frame", message)
    }

    fn human_only() -> Self {
        Refused::new(
            "human_only",
            "Only a person can do this, with the card's own button in the app or in the tray on the PC; \
             it never goes through the Assistant.",
        )
    }

    /// A frame over the size limit.
    pub fn too_large() -> Self {
        Refused::new("too_large", "The message is too large.")
    }
}

/// App → server.
#[derive(Clone, Debug, PartialEq)]
pub enum AppFrame {
    /// A person's chat message.
    UserText {
        /// The app's ID for it.
        message_id: String,
        /// The text.
        text: String,
    },
    /// A file the person uploaded, given to the Assistant.
    UserFile {
        /// `fil_…`.
        file_id: String,
        /// Its name.
        name: String,
    },
    /// An action from an agent card.
    Action {
        /// The action's name.
        name: String,
        /// The card's surface.
        surface_id: String,
        /// Its context (scalars only).
        context: Map<String, Value>,
    },
    /// A renderer error report.
    RendererError {
        /// The error object.
        error: Value,
    },
}

/// The Settings → Assistant card's renderer-only functions (ADR-0038): run
/// only from the person's own press, never through the socket.
const ASSISTANT_SETTINGS_FUNCTIONS: &[&str] = &["checkAssistantConnection"];

/// Words that mark a frame type as an attempt at a human-only action.
const HUMAN_ONLY_WORDS: &[&str] = &[
    "approv", "deny", "bed", "cancel", "stop", "kill", "setting", "secret", "access", "grant",
    "pair", "key", "auto",
];

fn is_message_id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

fn only_keys(obj: &Map<String, Value>, allowed: &[&str]) -> Result<(), Refused> {
    match obj.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => Err(Refused::bad(format!("unexpected field '{k}'"))),
        None => Ok(()),
    }
}

fn string<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a str, Refused> {
    obj.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| Refused::bad(format!("'{key}' must be a string")))
}

/// Does `value` refer anywhere to a human-only function (`@call`/`call`)
/// or name a human-only component?
fn names_human_only(value: &Value, depth: usize) -> Option<&'static str> {
    if depth > 32 {
        return Some("not_allowed");
    }
    match value {
        Value::Object(obj) => {
            for key in ["@call", "call", "name"] {
                if let Some(Value::String(name)) = obj.get(key)
                    && (HUMAN_ONLY_FUNCTIONS.contains(&name.as_str())
                        || ASSISTANT_SETTINGS_FUNCTIONS.contains(&name.as_str()))
                {
                    return Some("human_only");
                }
            }
            if let Some(Value::String(c)) = obj.get("component")
                && HUMAN_ONLY_COMPONENTS.iter().any(|(n, _)| n == c)
            {
                return Some("not_allowed");
            }
            obj.values().find_map(|v| names_human_only(v, depth + 1))
        }
        Value::Array(items) => items.iter().find_map(|v| names_human_only(v, depth + 1)),
        _ => None,
    }
}

fn parse_a2ui(message: &Value) -> Result<AppFrame, Refused> {
    let obj = message
        .as_object()
        .ok_or_else(|| Refused::bad("'message' must be an A2UI object"))?;
    if obj.get("version").and_then(Value::as_str) != Some("1.0") {
        return Err(Refused::bad("only A2UI version 1.0 is taken"));
    }
    match names_human_only(message, 0) {
        Some("human_only") => return Err(Refused::human_only()),
        Some(_) => {
            return Err(Refused::new(
                "not_allowed",
                "The Assistant does not take messages about human-only cards.",
            ));
        }
        None => {}
    }
    if obj.len() != 2 {
        return Err(Refused::bad("an A2UI message has exactly one body"));
    }
    if let Some(action) = obj.get("action") {
        let a = action
            .as_object()
            .ok_or_else(|| Refused::bad("'action' must be an object"))?;
        let name = string(a, "name")?.to_owned();
        let surface_id = string(a, "surfaceId")?.to_owned();
        let context = a
            .get("context")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if context.len() > MAX_CONTEXT_KEYS
            || context.values().any(|v| v.is_object() || v.is_array())
        {
            return Err(Refused::new(
                "not_allowed",
                "An action's context may hold only plain values.",
            ));
        }
        return Ok(AppFrame::Action {
            name,
            surface_id,
            context,
        });
    }
    if let Some(error) = obj.get("error") {
        return Ok(AppFrame::RendererError {
            error: error.clone(),
        });
    }
    Err(Refused::new(
        "not_allowed",
        "The Assistant takes only card actions and renderer errors.",
    ))
}

/// Parse and check one inbound text message.
pub fn parse(text: &str) -> Result<AppFrame, Refused> {
    if text.len() > MAX_IN_BYTES {
        return Err(Refused::too_large());
    }
    let value: Value =
        serde_json::from_str(text).map_err(|_| Refused::bad("the frame is not JSON"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| Refused::bad("the frame must be a JSON object"))?;
    let message_id = obj
        .get("message_id")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let with_id = |mut r: Refused| {
        r.message_id = message_id.clone().filter(|m| is_message_id(m));
        r
    };
    let kind = obj
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| with_id(Refused::bad("the frame has no 'type'")))?;
    match kind {
        "user.text" => {
            only_keys(obj, &["type", "message_id", "text"]).map_err(with_id)?;
            let id = string(obj, "message_id").map_err(with_id)?;
            if !is_message_id(id) {
                return Err(Refused::bad(
                    "'message_id' must be 1 to 64 of A-Z, a-z, 0-9, '_' and '-'",
                ));
            }
            let text = string(obj, "text").map_err(with_id)?;
            let chars = text.chars().count();
            if text.trim().is_empty() || chars > MAX_TEXT_CHARS {
                return Err(with_id(Refused::bad(format!(
                    "'text' must be 1 to {MAX_TEXT_CHARS} characters"
                ))));
            }
            Ok(AppFrame::UserText {
                message_id: id.to_owned(),
                text: text.to_owned(),
            })
        }
        "user.file" => {
            only_keys(obj, &["type", "file_id", "name"])?;
            let file_id = string(obj, "file_id")?;
            let name = string(obj, "name")?;
            if !crate::ids::is_id(file_id, "fil")
                || name.trim().is_empty()
                || name.chars().count() > 255
            {
                return Err(Refused::bad(
                    "'file_id' must be a file ID and 'name' 1 to 255 characters",
                ));
            }
            Ok(AppFrame::UserFile {
                file_id: file_id.to_owned(),
                name: name.to_owned(),
            })
        }
        "a2ui" => {
            only_keys(obj, &["type", "message", "metadata"])?;
            parse_a2ui(obj.get("message").unwrap_or(&Value::Null))
        }
        other => {
            let lower = other.to_ascii_lowercase();
            if HUMAN_ONLY_WORDS.iter().any(|w| lower.contains(w)) {
                Err(with_id(Refused::human_only()))
            } else {
                Err(with_id(Refused::bad(format!(
                    "unknown frame type '{other}'"
                ))))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn status_frames_match_the_app() {
        let up = serde_json::to_value(ServerFrame::AssistantStatus(Status::up())).unwrap();
        assert_eq!(up, json!({"type": "assistant.status", "available": true}));
        let down = serde_json::to_value(ServerFrame::AssistantStatus(Status::down(
            Unavailable::UsageCapReached,
            "cap",
        )))
        .unwrap();
        assert_eq!(
            down,
            json!({"type": "assistant.status", "available": false, "reason": "usage_cap_reached", "message": "cap"})
        );
    }

    #[test]
    fn user_text_is_checked() {
        assert!(matches!(
            parse(r#"{"type":"user.text","message_id":"m-1","text":"hi"}"#),
            Ok(AppFrame::UserText { .. })
        ));
        for bad in [
            r#"{"type":"user.text","message_id":"m 1","text":"hi"}"#,
            r#"{"type":"user.text","message_id":"m1","text":"  "}"#,
            r#"{"type":"user.text","message_id":"m1","text":"hi","secret":"x"}"#,
            r#"[1]"#,
            r#"nope"#,
        ] {
            assert_eq!(parse(bad).unwrap_err().code, "bad_frame", "{bad}");
        }
        let long = format!(
            r#"{{"type":"user.text","message_id":"m1","text":"{}"}}"#,
            "a".repeat(MAX_TEXT_CHARS + 1)
        );
        assert_eq!(parse(&long).unwrap_err().code, "bad_frame");
    }
}
