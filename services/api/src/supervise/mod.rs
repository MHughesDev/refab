//! The supervision channel, server side (`docs/specs/supervision-channel.md`).
//!
//! JSON lines: the server writes to its standard output, the tray (its
//! parent) writes to the server's standard input. At start the server sends
//! `ready` (the channel version, the listeners, the certificate fingerprint,
//! the tray's per-start credential and the approval-token key set); on
//! request it sends a bridge pairing code. Nothing else is ever written to
//! standard output, and no line of this channel is logged: `ready` and
//! `bridge_pairing_code` hold secrets. When standard input closes or the tray
//! sends `shutdown`, [`serve`] returns and the server stops.
//!
//! The approval-token key set and bridge pairing codes belong to the Device
//! Hub (M1-08); they come in through [`TokenKeySource`] and
//! [`BridgePairingCodes`].

use std::net::SocketAddr;
use std::sync::Arc;

use async_trait::async_trait;
use refab_protocol::{PairingCode, Secret, Timestamp, TokenKeySet};
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::Mutex;

/// The channel's version (`ready.v`).
pub const VERSION: u32 = 1;
/// The longest line either side may send, in bytes.
pub const MAX_LINE: usize = 64 * 1024;

/// Where the approval-token public key set comes from (the Device Hub's
/// signing key, M1-08).
#[async_trait]
pub trait TokenKeySource: Send + Sync + 'static {
    /// The key set the bridge must pin.
    async fn token_keys(&self) -> Result<TokenKeySet, String>;
}

/// Where bridge pairing codes come from (the Device Hub, M1-08).
#[async_trait]
pub trait BridgePairingCodes: Send + Sync + 'static {
    /// A new code and when it expires.
    async fn new_code(&self) -> Result<(PairingCode, Timestamp), String>;

    /// The Windows notifications to send the tray as `notification`
    /// messages (supervision-channel spec), if this source has them.
    fn tray_notifications(
        &self,
    ) -> Option<tokio::sync::broadcast::Receiver<crate::notifications::TrayNotification>> {
        None
    }
}

/// The Device Hub's pairing codes with the server's Windows notifications
/// (M1-10): what `main` hands the supervision channel.
pub struct HubWithNotifications {
    /// The Device Hub.
    pub hub: Arc<crate::hub::Hub>,
    /// The server's event stream.
    pub notifier: Arc<crate::notifications::Notifier>,
}

#[async_trait]
impl BridgePairingCodes for HubWithNotifications {
    async fn new_code(&self) -> Result<(PairingCode, Timestamp), String> {
        BridgePairingCodes::new_code(&*self.hub).await
    }

    fn tray_notifications(
        &self,
    ) -> Option<tokio::sync::broadcast::Receiver<crate::notifications::TrayNotification>> {
        Some(self.notifier.subscribe_tray())
    }
}

/// Aborts the notification forwarder when `serve` ends.
struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Send each Windows notification to the tray as it comes.
fn forward_notifications(
    channel: &Arc<Channel>,
    codes: &Arc<dyn BridgePairingCodes>,
) -> Option<AbortOnDrop> {
    let mut rx = codes.tray_notifications()?;
    let channel = channel.clone();
    Some(AbortOnDrop(tokio::spawn(async move {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            match rx.recv().await {
                Ok(n) => {
                    if channel.send(&n.message()).await.is_err() {
                        return;
                    }
                }
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(missed, "the tray missed some Windows notifications");
                }
                Err(RecvError::Closed) => return,
            }
        }
    })))
}

/// The Device Hub (M1-08) is the key set's and the codes' source.
#[async_trait]
impl TokenKeySource for crate::hub::Hub {
    async fn token_keys(&self) -> Result<TokenKeySet, String> {
        Ok(crate::hub::keys::TokenKeySource::token_keys(self))
    }
}

#[async_trait]
impl BridgePairingCodes for crate::hub::Hub {
    async fn new_code(&self) -> Result<(PairingCode, Timestamp), String> {
        crate::hub::codes::BridgePairingCodes::issue(self)
            .map(|c| (c.code, c.expires_at))
            .map_err(|e| format!("no bridge pairing code: {e:?}"))
    }
}

/// Stand-ins for tests.
pub mod stubs {
    use super::*;

    /// No hub yet: an empty key set (which a bridge refuses to pin) and no
    /// bridge pairing codes.
    #[derive(Clone, Copy, Debug, Default)]
    pub struct NoHubYet;

    #[async_trait]
    impl TokenKeySource for NoHubYet {
        async fn token_keys(&self) -> Result<TokenKeySet, String> {
            Ok(TokenKeySet { keys: Vec::new() })
        }
    }

    #[async_trait]
    impl BridgePairingCodes for NoHubYet {
        async fn new_code(&self) -> Result<(PairingCode, Timestamp), String> {
            Err("bridge pairing is not available yet".into())
        }
    }

    /// A fixed key set.
    #[derive(Clone, Debug)]
    pub struct FixedKeys(pub TokenKeySet);

    #[async_trait]
    impl TokenKeySource for FixedKeys {
        async fn token_keys(&self) -> Result<TokenKeySet, String> {
            Ok(self.0.clone())
        }
    }

    /// Hands out the same code every time.
    #[derive(Clone)]
    pub struct FixedCode(pub PairingCode, pub Timestamp);

    #[async_trait]
    impl BridgePairingCodes for FixedCode {
        async fn new_code(&self) -> Result<(PairingCode, Timestamp), String> {
            Ok((self.0.clone(), self.1))
        }
    }
}

/// What `ready` says.
pub struct Ready {
    /// The loopback listener.
    pub loopback: SocketAddr,
    /// The local-network listener, if any.
    pub lan: Option<SocketAddr>,
    /// The certificate's SHA-256 fingerprint.
    pub cert_fingerprint: String,
    /// The tray's credential for this run.
    pub tray_credential: Secret,
    /// The approval-token key set.
    pub token_keys: TokenKeySet,
}

impl Ready {
    /// The `ready` message.
    pub fn message(&self) -> Value {
        json!({
            "type": "ready",
            "v": VERSION,
            "loopback": {"addr": self.loopback.to_string()},
            "lan": self.lan.map(|a| json!({"addr": a.to_string()})),
            "cert_fingerprint": self.cert_fingerprint,
            "tray_credential": self.tray_credential.expose(),
            "token_keys": self.token_keys,
        })
    }
}

/// The server's end of the channel's output (its standard output).
pub struct Channel {
    out: Mutex<Box<dyn AsyncWrite + Unpin + Send>>,
}

impl Channel {
    /// A channel writing to `out`.
    pub fn new(out: impl AsyncWrite + Unpin + Send + 'static) -> Self {
        Channel {
            out: Mutex::new(Box::new(out)),
        }
    }

    /// Send one message as one line. Never logged.
    pub async fn send(&self, message: &Value) -> std::io::Result<()> {
        let mut line = serde_json::to_vec(message)?;
        line.push(b'\n');
        let mut out = self.out.lock().await;
        out.write_all(&line).await?;
        out.flush().await
    }
}

/// Why [`serve`] returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// Standard input closed: the tray is gone.
    Closed,
    /// The tray asked the server to stop.
    Shutdown,
}

fn error(id: Option<&str>, error: &str, message: &str) -> Value {
    json!({"type": "error", "id": id, "error": error, "message": message})
}

enum Line {
    Eof,
    TooLong,
    Text(Vec<u8>),
}

async fn read_line<I: AsyncBufRead + Unpin>(input: &mut I) -> std::io::Result<Line> {
    let mut buf = Vec::new();
    let n = (&mut *input)
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', &mut buf)
        .await?;
    if n == 0 {
        return Ok(Line::Eof);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
        return Ok(Line::Text(buf));
    }
    if buf.len() <= MAX_LINE {
        // The last line, without a newline.
        return Ok(Line::Text(buf));
    }
    // Too long: drop the rest of it.
    loop {
        buf.clear();
        let n = (&mut *input)
            .take(MAX_LINE as u64)
            .read_until(b'\n', &mut buf)
            .await?;
        if n == 0 || buf.last() == Some(&b'\n') {
            return Ok(Line::TooLong);
        }
    }
}

/// Answer the tray's requests on `input` until it closes or asks to stop.
pub async fn serve<I: AsyncBufRead + Unpin>(
    mut input: I,
    channel: Arc<Channel>,
    codes: Arc<dyn BridgePairingCodes>,
) -> End {
    let _notifications = forward_notifications(&channel, &codes);
    loop {
        let line = match read_line(&mut input).await {
            Ok(Line::Eof) | Err(_) => return End::Closed,
            Ok(Line::TooLong) => {
                let _ = channel
                    .send(&error(None, "malformed", "the line is too long"))
                    .await;
                continue;
            }
            Ok(Line::Text(text)) => text,
        };
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let answer = match serde_json::from_slice::<Value>(&line) {
            Ok(Value::Object(req)) => {
                let id = match req.get("id") {
                    None | Some(Value::Null) => Ok(None),
                    Some(Value::String(s)) if (1..=64).contains(&s.chars().count()) => {
                        Ok(Some(s.clone()))
                    }
                    Some(_) => Err(()),
                };
                match (id, req.get("type").and_then(Value::as_str)) {
                    (Err(()), _) | (_, None) => error(
                        None,
                        "malformed",
                        "a request needs a type and an id of 1 to 64 characters",
                    ),
                    (Ok(_), Some("shutdown")) => return End::Shutdown,
                    (Ok(id), Some("bridge_pairing_code")) => match codes.new_code().await {
                        Ok((code, expires_at)) => json!({
                            "type": "bridge_pairing_code",
                            "id": id,
                            "code": code.expose(),
                            "expires_at": expires_at,
                        }),
                        Err(why) => {
                            tracing::warn!(error = %why, "no bridge pairing code");
                            error(
                                id.as_deref(),
                                "unavailable",
                                "no bridge pairing code is available now",
                            )
                        }
                    },
                    (Ok(id), Some(_)) => {
                        error(id.as_deref(), "unknown_type", "unknown request type")
                    }
                }
            }
            _ => error(None, "malformed", "a request is one JSON object per line"),
        };
        if channel.send(&answer).await.is_err() {
            return End::Closed;
        }
    }
}

#[cfg(test)]
mod tests;
