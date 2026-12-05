//! **Reach from anywhere** (ADR-0055; `remote-link.md`, "The Windows app"
//! and "Security requirements"): the tray's own switch for the remote link.
//!
//! Only a person's click in this window reaches [`switch`] (the shell's
//! `set_remote_link`, which checks the press first). No server route the
//! window's `api` command forwards changes the link, no agent and no tool
//! reach the tray, and the Assistant's cards have no component for it
//! (CLAUDE.md rule 6).
//!
//! - On: the link's port from `GET /v1/remote-link`, then Windows Firewall's
//!   rule for it with one administrator prompt ([`Firewall::remote_rule`]),
//!   then `POST /v1/remote-link {"enabled": true}`. If the person declines
//!   the prompt, nothing is sent: the switch stays off and says why.
//! - Off: `POST /v1/remote-link {"enabled": false}` first (the link closes
//!   at once whatever happens next), then the rule removed with one prompt.
//!   A declined prompt leaves the rule; the answer says so.
//! - [`link_off_after_stop`]: **Stop everything** also turns the link off,
//!   without a prompt (the rule stays; nothing answers while the link is
//!   off).

use std::future::Future;

use reqwest::Method;
use serde::{Deserialize, Serialize};

use crate::commands::UiError;
use crate::firewall::{
    Elevated, Firewall, REMOTE_DECLINED, REMOTE_NOT_ADDED, REMOTE_RULE_LEFT, RemoteRule,
};
use crate::http::{ApiError, TrayClient};

/// The link's default port (`remote_link.port`).
pub const DEFAULT_PORT: u16 = 47102;

/// The route that reads and changes the link (tray only on the server).
pub const ROUTE: &str = "/v1/remote-link";

/// The server's side of the switch: [`TrayClient`], a fake in tests.
pub trait LinkServer: Send + Sync {
    /// `GET /v1/remote-link`: the status and the body.
    fn read(&self) -> impl Future<Output = Result<(u16, Vec<u8>), ApiError>> + Send;
    /// `POST /v1/remote-link {enabled}`: the status and the body.
    fn set(&self, enabled: bool) -> impl Future<Output = Result<(u16, Vec<u8>), ApiError>> + Send;
    /// Whether `bytes` hold the tray credential (never handed to the window).
    fn holds_credential(&self, bytes: &[u8]) -> bool;
}

impl LinkServer for TrayClient {
    fn read(&self) -> impl Future<Output = Result<(u16, Vec<u8>), ApiError>> + Send {
        self.raw(Method::GET, ROUTE, None)
    }

    fn set(&self, enabled: bool) -> impl Future<Output = Result<(u16, Vec<u8>), ApiError>> + Send {
        let body = serde_json::json!({ "enabled": enabled })
            .to_string()
            .into_bytes();
        self.raw(Method::POST, ROUTE, Some(body))
    }

    fn holds_credential(&self, bytes: &[u8]) -> bool {
        TrayClient::holds_credential(self, bytes)
    }
}

/// What the switch answers the window: the server's answer to the `POST`
/// (read by the shared client like any route's), and a line about the
/// firewall rule when there is one to say.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SwitchAnswer {
    /// The HTTP status of `POST /v1/remote-link`.
    pub status: u16,
    /// Its body.
    pub body: String,
    /// What happened to the firewall rule, when the person should know.
    pub note: Option<String>,
}

fn refuse(code: &str, message: impl Into<String>) -> UiError {
    UiError {
        code: code.into(),
        message: message.into(),
    }
}

fn server_down() -> UiError {
    refuse(
        "server_down",
        "The Refab server on this PC is not running right now. Try again when it is back.",
    )
}

#[derive(Deserialize)]
struct PortOnly {
    port: u16,
}

#[derive(Deserialize)]
struct Wrapped {
    remote_link: PortOnly,
}

/// The link's port from `GET /v1/remote-link`'s body (the status object, or
/// `{remote_link: …}`).
pub fn port_of(body: &[u8]) -> Option<u16> {
    serde_json::from_slice::<PortOnly>(body)
        .map(|p| p.port)
        .or_else(|_| serde_json::from_slice::<Wrapped>(body).map(|w| w.remote_link.port))
        .ok()
        .filter(|p| *p >= 1024)
}

fn answer<S: LinkServer>(
    server: &S,
    (status, bytes): (u16, Vec<u8>),
    note: Option<String>,
) -> Result<SwitchAnswer, UiError> {
    if server.holds_credential(&bytes) {
        tracing::error!("an answer about the remote link held the tray credential: withheld");
        return Err(refuse("bad_answer", "The server's answer was withheld."));
    }
    let body = String::from_utf8(bytes)
        .map_err(|_| refuse("bad_answer", "The server's answer did not parse."))?;
    Ok(SwitchAnswer { status, body, note })
}

/// Turn the remote link on or off: a person's click on **Reach from
/// anywhere** (the shell checked its press). `server` is `None` while the
/// server is down.
pub async fn switch<S: LinkServer>(
    firewall: &Firewall,
    server: Option<&S>,
    enabled: bool,
) -> Result<SwitchAnswer, UiError> {
    let server = server.ok_or_else(server_down)?;
    if enabled {
        // The installer's rule (W-09) already lets the link in: no prompt.
        let in_place = firewall.view().remote == crate::firewall::RuleState::InPlace;
        if in_place {
            tracing::info!("Reach from anywhere: the firewall rule is in place, no prompt");
        }
        if firewall.can_change() && !in_place {
            let (status, body) = server.read().await.map_err(|_| server_down())?;
            if !(200..300).contains(&status) {
                // The server refused the read: say so as it did, change nothing.
                return answer(server, (status, body), None);
            }
            let port = port_of(&body).unwrap_or(DEFAULT_PORT);
            match firewall.remote_rule(RemoteRule::Add { port }).await? {
                Elevated::Exited(0) => {}
                Elevated::Declined => return Err(refuse("firewall_declined", REMOTE_DECLINED)),
                Elevated::Exited(_) => return Err(refuse("firewall_not_added", REMOTE_NOT_ADDED)),
                Elevated::Failed(e) => {
                    return Err(refuse(
                        "firewall_not_added",
                        format!(
                            "The administrator prompt could not be shown ({e}), so Reach from anywhere stays off."
                        ),
                    ));
                }
            }
        }
        let sent = server.set(true).await.map_err(|_| server_down())?;
        tracing::info!(status = sent.0, "Reach from anywhere turned on in the tray");
        return answer(server, sent, None);
    }
    let sent = server.set(false).await.map_err(|_| server_down())?;
    tracing::info!(
        status = sent.0,
        "Reach from anywhere turned off in the tray"
    );
    if !(200..300).contains(&sent.0) || !firewall.can_change() {
        return answer(server, sent, None);
    }
    let note = match firewall.remote_rule(RemoteRule::Remove).await {
        // `netsh` exits 1 when there was no rule to delete: nothing left.
        Ok(Elevated::Exited(_)) => None,
        Ok(Elevated::Declined | Elevated::Failed(_)) | Err(_) => Some(REMOTE_RULE_LEFT.to_owned()),
    };
    answer(server, sent, note)
}

/// **Stop everything** (the kill switch, from the window, its cards or the
/// tray menu) also turns the link off (`remote-link.md`, "Security
/// requirements"). Called after the kill switch was engaged; the tray's own
/// credential, no prompt. A server without the link (`404`) or a failure is
/// logged and otherwise ignored: the kill switch already stands.
pub async fn link_off_after_stop<S: LinkServer>(server: &S) {
    match server.set(false).await {
        Ok((status, _)) if (200..300).contains(&status) => {
            tracing::info!("Stop everything: Reach from anywhere turned off");
        }
        Ok((status, _)) => {
            tracing::warn!(
                status,
                "Stop everything: the remote link was not turned off"
            );
        }
        Err(e) => {
            tracing::warn!(code = %e.code, "Stop everything: the remote link was not turned off");
        }
    }
}
