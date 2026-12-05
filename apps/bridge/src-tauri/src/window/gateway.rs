//! The `api` command: the window's one way to the server
//! (`desktop-app.md`, "How the window reaches the server"; ADR-0035).
//!
//! The web view hands over a method, a path from [`super::routes::ROUTES`]
//! and a JSON body, never an address or a header. This side checks the
//! route, checks the press for a route that acts, adds the tray credential
//! (which stays in Rust, `supervision-channel.md`) and calls the server on
//! 127.0.0.1. The answer goes back as the status and the body; an answer
//! that holds the credential is never handed over. Bodies are never logged:
//! an access code typed at the PC travels in one.

use reqwest::Method;
use serde::{Deserialize, Serialize};

use super::activation::{Activation, ActivationGuard};
use super::routes::{self, Access};
use crate::commands::UiError;
use crate::http::TrayClient;

/// The largest body the window may send.
pub const MAX_BODY: usize = 64 * 1024;

/// The body field that carries a printer's API key (`POST /v1/printers`).
pub const SECRET_FIELD: &str = "access_code";

/// Add a network printer with the key typed in the window's own secret field
/// (`desktop-app.md`, "Add printer"; ADR-0045): the web view hands over the
/// add request without a key, and the key separately; the key goes from
/// here into the request's body to the server once and never comes back to
/// the web view (an answer that holds it is withheld) or into a log. The
/// shell's command checks the press first (`pressed`, as every command that
/// acts).
pub async fn add_network_printer(
    client: Option<&TrayClient>,
    request: &str,
    key: &refab_bridge_core::protocol::Secret,
) -> Result<WindowAnswer, UiError> {
    let k = key.expose();
    if k.is_empty()
        || k.chars().count() > 256
        || k.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(refuse(
            "bad_request",
            "The API key must be 1 to 256 characters, with no spaces.",
        ));
    }
    let mut body = match serde_json::from_str::<serde_json::Value>(request) {
        Ok(serde_json::Value::Object(map)) if request.len() <= MAX_BODY => map,
        _ => return Err(refuse("bad_request", "The request's body is not valid.")),
    };
    if body.contains_key(SECRET_FIELD)
        || body.get("connection").and_then(|c| c.get("kind")) != Some(&serde_json::json!("network"))
    {
        return Err(refuse(
            "bad_request",
            "Only a network printer is added this way.",
        ));
    }
    body.insert(SECRET_FIELD.into(), serde_json::Value::String(k.to_owned()));
    let Some(client) = client else {
        return Ok(server_down());
    };
    let bytes = serde_json::to_vec(&body)
        .map_err(|_| refuse("bad_request", "The request's body is not valid."))?;
    drop(body);
    let (status, answer) = client
        .raw(Method::POST, "/v1/printers", Some(bytes))
        .await
        .map_err(|_| refuse("server_down", "The Refab server on this PC did not answer."))?;
    let holds_key = k.len() >= 4 && answer.windows(k.len()).any(|w| w == k.as_bytes());
    if holds_key || client.holds_credential(&answer) {
        tracing::error!("an answer to adding a printer held a secret: withheld");
        return Err(refuse("bad_answer", "The server's answer was withheld."));
    }
    let body = String::from_utf8(answer)
        .map_err(|_| refuse("bad_answer", "The server's answer did not parse."))?;
    Ok(WindowAnswer { status, body })
}

/// One request from the window.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowRequest {
    /// `GET`, `POST`, `PATCH`, `PUT` or `DELETE`.
    pub method: String,
    /// The API path, with a query for reads: `/v1/jobs?active_only=true`.
    pub path: String,
    /// A JSON body, already encoded.
    #[serde(default)]
    pub body: Option<String>,
}

/// The server's answer, as the window's client reads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct WindowAnswer {
    /// The HTTP status.
    pub status: u16,
    /// The body (JSON, or empty).
    pub body: String,
}

fn refuse(code: &str, message: &str) -> UiError {
    UiError {
        code: code.into(),
        message: message.into(),
    }
}

fn server_down() -> WindowAnswer {
    WindowAnswer {
        status: 503,
        body: serde_json::json!({"error": {
            "code": "server_down",
            "message": "The Refab server on this PC is not running right now. It is being restarted; this page updates when it is back.",
        }})
        .to_string(),
    }
}

/// Forward one request for the window: the route must be listed, a route
/// that acts needs `activation` (one press, one request), the body must be
/// a JSON object. `client` is `None` while the server is down: the answer is
/// then `503 server_down` with the window's own words.
pub async fn forward(
    client: Option<&TrayClient>,
    guard: &ActivationGuard,
    request: &WindowRequest,
    activation: Option<&Activation>,
) -> Result<WindowAnswer, UiError> {
    let Some(route) = routes::find(&request.method, &request.path) else {
        tracing::warn!(
            method = %request.method,
            "the window asked for a route it may not call"
        );
        return Err(refuse(
            "not_allowed",
            "The window cannot do that. Nothing was sent.",
        ));
    };
    if route.access == Access::Press {
        guard.require(route.pattern, activation)?;
    }
    let body = match request.body.as_deref() {
        None | Some("") => None,
        Some(_) if route.access == Access::Read => {
            return Err(refuse("bad_request", "A read takes no body."));
        }
        Some(text) => {
            let Some(object) = (text.len() <= MAX_BODY)
                .then(|| serde_json::from_str::<serde_json::Value>(text).ok())
                .flatten()
                .filter(serde_json::Value::is_object)
            else {
                return Err(refuse("bad_request", "The request's body is not valid."));
            };
            // A printer's API key never travels through here: only through
            // the window's own secret field ([`add_network_printer`],
            // `set_access_code`). Refused without sending anything.
            if object.get(SECRET_FIELD).is_some() {
                return Err(refuse(
                    "bad_request",
                    "A printer's API key goes only in the window's own secret field. Nothing was sent.",
                ));
            }
            Some(text.as_bytes().to_vec())
        }
    };
    let Some(client) = client else {
        return Ok(server_down());
    };
    let method = match route.method {
        "GET" => Method::GET,
        "POST" => Method::POST,
        "PATCH" => Method::PATCH,
        "PUT" => Method::PUT,
        "DELETE" => Method::DELETE,
        _ => return Err(refuse("not_allowed", "The window cannot do that.")),
    };
    let (status, bytes) = client
        .raw(method, &request.path, body)
        .await
        .map_err(|_| refuse("server_down", "The Refab server on this PC did not answer."))?;
    if client.holds_credential(&bytes) {
        // Never expected; never handed over.
        tracing::error!(
            route = route.pattern,
            "an answer held the tray credential: withheld"
        );
        return Err(refuse("bad_answer", "The server's answer was withheld."));
    }
    if route.method == "POST" && route.pattern == KILL_SWITCH && (200..300).contains(&status) {
        // Stop everything also turns the remote link off (ADR-0055).
        crate::remote_link::link_off_after_stop(client).await;
    }
    let body = String::from_utf8(bytes)
        .map_err(|_| refuse("bad_answer", "The server's answer did not parse."))?;
    Ok(WindowAnswer { status, body })
}

/// The kill switch's route: the window's **Stop everything** and its card.
pub const KILL_SWITCH: &str = "/v1/kill-switch";
