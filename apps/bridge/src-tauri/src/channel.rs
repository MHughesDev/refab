//! The supervision channel, tray side (`docs/specs/supervision-channel.md`).
//!
//! One JSON object per line in both directions, at most 64 KiB. The server
//! sends `ready` once, then answers `bridge_pairing_code` requests and sends
//! `notification` lines (M1-10); the tray sends `bridge_pairing_code` and
//! `shutdown`. `ready` holds the tray's
//! credential and `bridge_pairing_code` a pairing code, so no line of this
//! channel is ever logged: the types here keep both as
//! [`Secret`]/[`PairingCode`], which print `<redacted>`.

use std::fmt;
use std::net::SocketAddr;

use refab_bridge_core::protocol::{PairingCode, Secret, Timestamp, TokenKeySet};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::lan::is_private;
use crate::logging::redact;

/// The channel version this tray speaks (`ready.v`).
pub const VERSION: u32 = 1;
/// The longest line either side may send, in bytes.
pub const MAX_LINE: usize = 64 * 1024;

/// What `ready` says: everything the tray needs for this run of the server.
#[derive(Clone)]
pub struct Ready {
    /// Where the bridge, the tray and agents reach the server (`http://`).
    pub loopback: SocketAddr,
    /// The local-network listener for phones, if on.
    pub lan: Option<SocketAddr>,
    /// SHA-256 of the server's certificate (the `f` of the QR code).
    pub cert_fingerprint: String,
    /// The tray's credential for this run of the server. Memory only.
    pub tray_credential: Secret,
    /// The approval-token key set the bridge must pin.
    pub token_keys: TokenKeySet,
}

impl fmt::Debug for Ready {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ready")
            .field("loopback", &self.loopback)
            .field("lan", &self.lan)
            .field("cert_fingerprint", &self.cert_fingerprint)
            .field("tray_credential", &"<redacted>")
            .field("token_keys", &self.token_keys.keys.len())
            .finish()
    }
}

/// One line from the server.
#[derive(Debug)]
pub enum ServerLine {
    /// The server is up.
    Ready(Ready),
    /// A bridge pairing code, the answer to request `id`.
    BridgePairingCode {
        /// The request's ID.
        id: Option<String>,
        /// The code (a secret).
        code: PairingCode,
        /// When it expires.
        expires_at: Timestamp,
    },
    /// A request could not be answered.
    Error {
        /// The request's ID, when the server could read it.
        id: Option<String>,
        /// `malformed`, `unknown_type` or `unavailable`.
        error: String,
        /// Why; never a secret.
        message: String,
    },
    /// Something for the person at the PC: a Windows notification.
    Notification(Notification),
    /// A type this tray does not know: ignored (versioning rule).
    Unknown(String),
}

/// What a notification is about (M1-10). The tray shows every kind the same
/// way; only a click on [`NotificationKind::JobAwaitingApproval`] has a
/// destination of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationKind {
    /// `job.awaiting_approval`.
    JobAwaitingApproval,
    /// `job.awaiting_bed_clear`.
    JobAwaitingBedClear,
    /// `job.started`.
    JobStarted,
    /// `job.completed`.
    JobCompleted,
    /// `job.failed`.
    JobFailed,
    /// `job.cancelled`.
    JobCancelled,
    /// `job.needs_attention`.
    JobNeedsAttention,
    /// `printer.changed`.
    PrinterChanged,
    /// `settings.changed`.
    SettingsChanged,
    /// `kill_switch.engaged`.
    KillSwitchEngaged,
    /// A kind added after this tray: still shown, by its title.
    Other(String),
}

impl NotificationKind {
    /// Read a kind.
    pub fn parse(s: &str) -> NotificationKind {
        match s {
            "job.awaiting_approval" => NotificationKind::JobAwaitingApproval,
            "job.awaiting_bed_clear" => NotificationKind::JobAwaitingBedClear,
            "job.started" => NotificationKind::JobStarted,
            "job.completed" => NotificationKind::JobCompleted,
            "job.failed" => NotificationKind::JobFailed,
            "job.cancelled" => NotificationKind::JobCancelled,
            "job.needs_attention" => NotificationKind::JobNeedsAttention,
            "printer.changed" => NotificationKind::PrinterChanged,
            "settings.changed" => NotificationKind::SettingsChanged,
            "kill_switch.engaged" => NotificationKind::KillSwitchEngaged,
            other => NotificationKind::Other(other.to_owned()),
        }
    }

    /// The kind as the server wrote it.
    pub fn as_str(&self) -> &str {
        match self {
            NotificationKind::JobAwaitingApproval => "job.awaiting_approval",
            NotificationKind::JobAwaitingBedClear => "job.awaiting_bed_clear",
            NotificationKind::JobStarted => "job.started",
            NotificationKind::JobCompleted => "job.completed",
            NotificationKind::JobFailed => "job.failed",
            NotificationKind::JobCancelled => "job.cancelled",
            NotificationKind::JobNeedsAttention => "job.needs_attention",
            NotificationKind::PrinterChanged => "printer.changed",
            NotificationKind::SettingsChanged => "settings.changed",
            NotificationKind::KillSwitchEngaged => "kill_switch.engaged",
            NotificationKind::Other(s) => s,
        }
    }
}

/// The longest title shown, in characters; longer ones are cut.
pub const MAX_TITLE_CHARS: usize = 120;
/// The longest detail shown, in characters; longer ones are cut.
pub const MAX_DETAIL_CHARS: usize = 500;

/// A `notification` line: something to show the person at the PC.
///
/// The title and the detail are the server's text for a person. They are
/// never meant to hold a secret; as a second line of defence anything
/// shaped like one (a token, a credential, a pairing link, an API key) is
/// replaced by `<redacted>` when the line is read, and control characters
/// are dropped, so nothing secret reaches the screen or the window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    /// `evt_…`: the same event is shown once.
    pub event_id: String,
    /// What it is about.
    pub kind: NotificationKind,
    /// The notification's title.
    pub title: String,
    /// More detail, when there is any.
    pub detail: Option<String>,
}

/// Make server text fit for the screen: no control characters, nothing
/// secret-shaped, at most `max` characters.
fn shown_text(text: &str, max: usize) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let clean = redact(clean.trim());
    if clean.chars().count() <= max {
        return clean;
    }
    let mut cut: String = clean.chars().take(max.saturating_sub(1)).collect();
    cut.push('…');
    cut
}

/// Why a line could not be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelError {
    /// Not a JSON object with a known shape. The text is never kept: it may
    /// hold a secret.
    Malformed(&'static str),
    /// Longer than [`MAX_LINE`].
    TooLong,
    /// `ready.v` is a version this tray does not know.
    Version(u64),
    /// An address the tray must not use (not loopback, or a LAN listener
    /// on a non-private address).
    BadAddress(&'static str),
}

impl fmt::Display for ChannelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChannelError::Malformed(why) => write!(f, "malformed line: {why}"),
            ChannelError::TooLong => f.write_str("a line is longer than 64 KiB"),
            ChannelError::Version(v) => write!(f, "unknown supervision channel version {v}"),
            ChannelError::BadAddress(why) => write!(f, "refused address: {why}"),
        }
    }
}

impl std::error::Error for ChannelError {}

#[derive(Deserialize)]
struct AddrWire {
    addr: SocketAddr,
}

#[derive(Deserialize)]
struct ReadyWire {
    loopback: AddrWire,
    lan: Option<AddrWire>,
    cert_fingerprint: String,
    tray_credential: Secret,
    token_keys: TokenKeySet,
}

#[derive(Deserialize)]
struct CodeWire {
    id: Option<String>,
    code: Secret,
    expires_at: Timestamp,
}

#[derive(Deserialize)]
struct NotificationWire {
    event_id: String,
    kind: String,
    title: String,
    #[serde(default)]
    detail: Option<String>,
}

#[derive(Deserialize)]
struct ErrorWire {
    id: Option<String>,
    error: String,
    #[serde(default)]
    message: String,
}

fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Read one line (without its newline).
pub fn parse_line(line: &[u8]) -> Result<ServerLine, ChannelError> {
    if line.len() > MAX_LINE {
        return Err(ChannelError::TooLong);
    }
    let value: Value =
        serde_json::from_slice(line).map_err(|_| ChannelError::Malformed("not JSON"))?;
    let Value::Object(map) = &value else {
        return Err(ChannelError::Malformed("not a JSON object"));
    };
    let kind = map
        .get("type")
        .and_then(Value::as_str)
        .ok_or(ChannelError::Malformed("no type"))?
        .to_owned();
    match kind.as_str() {
        "ready" => {
            let v = map
                .get("v")
                .and_then(Value::as_u64)
                .ok_or(ChannelError::Malformed("ready has no version"))?;
            if v != u64::from(VERSION) {
                return Err(ChannelError::Version(v));
            }
            let wire: ReadyWire = serde_json::from_value(value)
                .map_err(|_| ChannelError::Malformed("ready does not have the spec's fields"))?;
            if !wire.loopback.addr.ip().is_loopback() {
                return Err(ChannelError::BadAddress(
                    "the loopback listener is not loopback",
                ));
            }
            if let Some(lan) = &wire.lan
                && !is_private(lan.addr.ip())
            {
                return Err(ChannelError::BadAddress(
                    "the local-network listener is not on a private address",
                ));
            }
            if !is_lower_hex(&wire.cert_fingerprint, 64) {
                return Err(ChannelError::Malformed("bad certificate fingerprint"));
            }
            if wire.tray_credential.expose().is_empty() {
                return Err(ChannelError::Malformed("empty tray credential"));
            }
            Ok(ServerLine::Ready(Ready {
                loopback: wire.loopback.addr,
                lan: wire.lan.map(|a| a.addr),
                cert_fingerprint: wire.cert_fingerprint,
                tray_credential: wire.tray_credential,
                token_keys: wire.token_keys,
            }))
        }
        "bridge_pairing_code" => {
            let wire: CodeWire = serde_json::from_value(value)
                .map_err(|_| ChannelError::Malformed("bridge_pairing_code"))?;
            let code = PairingCode::parse(wire.code.expose())
                .map_err(|_| ChannelError::Malformed("the pairing code has the wrong form"))?;
            Ok(ServerLine::BridgePairingCode {
                id: wire.id,
                code,
                expires_at: wire.expires_at,
            })
        }
        "error" => {
            let wire: ErrorWire =
                serde_json::from_value(value).map_err(|_| ChannelError::Malformed("error"))?;
            Ok(ServerLine::Error {
                id: wire.id,
                error: wire.error,
                message: wire.message,
            })
        }
        "notification" => {
            // A version this tray does not know is ignored, not refused:
            // a notification is never worth stopping the server for.
            match map.get("v").and_then(Value::as_u64) {
                Some(v) if v == u64::from(VERSION) => {}
                Some(v) => return Ok(ServerLine::Unknown(format!("notification v{v}"))),
                None => return Err(ChannelError::Malformed("notification has no version")),
            }
            let wire: NotificationWire = serde_json::from_value(value)
                .map_err(|_| ChannelError::Malformed("notification"))?;
            let title = shown_text(&wire.title, MAX_TITLE_CHARS);
            if wire.event_id.is_empty() || wire.event_id.len() > 64 || title.is_empty() {
                return Err(ChannelError::Malformed("notification"));
            }
            Ok(ServerLine::Notification(Notification {
                event_id: wire.event_id,
                kind: NotificationKind::parse(&wire.kind),
                title,
                detail: wire
                    .detail
                    .map(|d| shown_text(&d, MAX_DETAIL_CHARS))
                    .filter(|d| !d.is_empty()),
            }))
        }
        _ => Ok(ServerLine::Unknown(kind)),
    }
}

/// The request for a bridge pairing code, as one line.
pub fn pairing_code_request(id: &str) -> Vec<u8> {
    line(&json!({"type": "bridge_pairing_code", "id": id}))
}

/// The request to stop, as one line.
pub fn shutdown_request() -> Vec<u8> {
    line(&json!({"type": "shutdown"}))
}

fn line(value: &Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(value).expect("a JSON value serializes");
    bytes.push(b'\n');
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    const CRED: &str = "rft.0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn ready(v: u64, loopback: &str, lan: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "type": "ready", "v": v,
            "loopback": {"addr": loopback},
            "lan": lan,
            "cert_fingerprint": "ab".repeat(32),
            "tray_credential": CRED,
            "token_keys": {"keys": []},
            "later_field": "ignored",
        }))
        .unwrap()
    }

    #[test]
    fn reads_ready_and_hides_the_credential() {
        let ServerLine::Ready(r) = parse_line(&ready(
            1,
            "127.0.0.1:47100",
            json!({"addr": "192.168.1.20:47101"}),
        ))
        .unwrap() else {
            panic!("not ready")
        };
        assert_eq!(r.loopback.to_string(), "127.0.0.1:47100");
        assert_eq!(r.lan.unwrap().to_string(), "192.168.1.20:47101");
        assert_eq!(r.tray_credential.expose(), CRED);
        let shown = format!("{r:?}");
        assert!(!shown.contains(CRED), "{shown}");
        assert!(shown.contains("<redacted>"));
        // No LAN listener.
        assert!(matches!(
            parse_line(&ready(1, "127.0.0.1:1", Value::Null)).unwrap(),
            ServerLine::Ready(Ready { lan: None, .. })
        ));
    }

    #[test]
    fn refuses_unknown_versions_and_wrong_addresses() {
        assert_eq!(
            parse_line(&ready(2, "127.0.0.1:1", Value::Null)).unwrap_err(),
            ChannelError::Version(2)
        );
        assert!(matches!(
            parse_line(&ready(1, "192.168.1.2:1", Value::Null)).unwrap_err(),
            ChannelError::BadAddress(_)
        ));
        assert!(matches!(
            parse_line(&ready(1, "127.0.0.1:1", json!({"addr": "8.8.8.8:47101"}))).unwrap_err(),
            ChannelError::BadAddress(_)
        ));
        assert!(matches!(
            parse_line(b"not json").unwrap_err(),
            ChannelError::Malformed(_)
        ));
        assert!(matches!(
            parse_line(b"[1]").unwrap_err(),
            ChannelError::Malformed(_)
        ));
        assert_eq!(
            parse_line(&vec![b' '; MAX_LINE + 1]).unwrap_err(),
            ChannelError::TooLong
        );
    }

    #[test]
    fn reads_codes_errors_and_ignores_unknown_types() {
        let line = br#"{"type":"bridge_pairing_code","id":"7","code":"K7QX2M9P","expires_at":"2026-12-02T10:10:00Z"}"#;
        let ServerLine::BridgePairingCode { id, code, .. } = parse_line(line).unwrap() else {
            panic!()
        };
        assert_eq!(id.as_deref(), Some("7"));
        assert_eq!(code.expose(), "K7QX2M9P");
        assert!(!format!("{code:?}").contains("K7QX2M9P"));
        let err = br#"{"type":"error","id":"7","error":"unavailable","message":"later"}"#;
        assert!(matches!(
            parse_line(err).unwrap(),
            ServerLine::Error { error, .. } if error == "unavailable"
        ));
        assert!(matches!(
            parse_line(br#"{"type":"news"}"#).unwrap(),
            ServerLine::Unknown(t) if t == "news"
        ));
    }

    #[test]
    fn reads_a_notification_line() {
        // The sample line agreed with M1-10.
        let line = br#"{"type":"notification","v":1,"event_id":"evt_01JD7X8K3M5N6P7Q8R9S0T1V2W","kind":"job.completed","title":"Benchy finished","detail":"Prusa MK4 is idle."}"#;
        let ServerLine::Notification(n) = parse_line(line).unwrap() else {
            panic!("not a notification")
        };
        assert_eq!(n.event_id, "evt_01JD7X8K3M5N6P7Q8R9S0T1V2W");
        assert_eq!(n.kind, NotificationKind::JobCompleted);
        assert_eq!(n.title, "Benchy finished");
        assert_eq!(n.detail.as_deref(), Some("Prusa MK4 is idle."));

        // `detail` is optional; every agreed kind reads as itself.
        for kind in [
            "job.awaiting_approval",
            "job.awaiting_bed_clear",
            "job.started",
            "job.completed",
            "job.failed",
            "job.cancelled",
            "job.needs_attention",
            "printer.changed",
            "settings.changed",
            "kill_switch.engaged",
        ] {
            let line = serde_json::to_vec(&json!({
                "type": "notification", "v": 1, "event_id": "evt_1", "kind": kind, "title": "t",
            }))
            .unwrap();
            let ServerLine::Notification(n) = parse_line(&line).unwrap() else {
                panic!("{kind}")
            };
            assert_eq!(n.kind.as_str(), kind);
            assert!(!matches!(n.kind, NotificationKind::Other(_)), "{kind}");
            assert_eq!(n.detail, None);
        }
        // A later kind is still shown; a later version is ignored.
        let later = br#"{"type":"notification","v":1,"event_id":"evt_2","kind":"job.queued","title":"Queued"}"#;
        assert!(matches!(
            parse_line(later).unwrap(),
            ServerLine::Notification(Notification { kind: NotificationKind::Other(k), .. }) if k == "job.queued"
        ));
        let v2 =
            br#"{"type":"notification","v":2,"event_id":"evt_3","kind":"job.started","title":"x"}"#;
        assert!(matches!(parse_line(v2).unwrap(), ServerLine::Unknown(_)));
        // Without the fields it needs: unreadable, never shown.
        for bad in [
            &br#"{"type":"notification","v":1,"kind":"job.started","title":"x"}"#[..],
            br#"{"type":"notification","v":1,"event_id":"evt_4","kind":"job.started"}"#,
            br#"{"type":"notification","v":1,"event_id":"evt_4","kind":"job.started","title":" "}"#,
            br#"{"type":"notification","event_id":"evt_4","kind":"job.started","title":"x"}"#,
        ] {
            assert!(matches!(
                parse_line(bad).unwrap_err(),
                ChannelError::Malformed(_)
            ));
        }
    }

    #[test]
    fn a_notification_never_shows_a_secret() {
        let line = serde_json::to_vec(&json!({
            "type": "notification", "v": 1, "event_id": "evt_5", "kind": "settings.changed",
            "title": format!("Token {CRED}"),
            "detail": "key sk-ant-api03-abcdef and refab://pair?c=XYZ\u{7} here",
        }))
        .unwrap();
        let ServerLine::Notification(n) = parse_line(&line).unwrap() else {
            panic!()
        };
        assert_eq!(n.title, "Token <redacted>");
        let detail = n.detail.unwrap();
        assert!(!detail.contains("sk-ant-api03"), "{detail}");
        assert!(!detail.contains("XYZ"), "{detail}");
        assert!(!detail.chars().any(char::is_control), "{detail}");
        // Long text is cut.
        let long = serde_json::to_vec(&json!({
            "type": "notification", "v": 1, "event_id": "evt_6", "kind": "job.failed",
            "title": "x".repeat(1000), "detail": "y".repeat(5000),
        }))
        .unwrap();
        let ServerLine::Notification(n) = parse_line(&long).unwrap() else {
            panic!()
        };
        assert_eq!(n.title.chars().count(), MAX_TITLE_CHARS);
        assert_eq!(n.detail.unwrap().chars().count(), MAX_DETAIL_CHARS);
    }

    #[test]
    fn writes_one_line_per_request() {
        let request = pairing_code_request("3");
        assert_eq!(request.last(), Some(&b'\n'));
        assert_eq!(request.iter().filter(|b| **b == b'\n').count(), 1);
        let value: Value = serde_json::from_slice(&request).unwrap();
        assert_eq!(value, json!({"type": "bridge_pairing_code", "id": "3"}));
        let stop: Value = serde_json::from_slice(&shutdown_request()).unwrap();
        assert_eq!(stop, json!({"type": "shutdown"}));
    }
}
