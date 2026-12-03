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
            if text.len() > MAX_BODY
                || !serde_json::from_str::<serde_json::Value>(text).is_ok_and(|v| v.is_object())
            {
                return Err(refuse("bad_request", "The request's body is not valid."));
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
    let body = String::from_utf8(bytes)
        .map_err(|_| refuse("bad_answer", "The server's answer did not parse."))?;
    Ok(WindowAnswer { status, body })
}
