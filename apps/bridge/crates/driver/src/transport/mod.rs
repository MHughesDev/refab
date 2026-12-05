//! Transports (spec: printer-driver-interface › Transport; ADR-0020).
//!
//! Drivers never own sockets or ports. They talk to a transport they are
//! given. A transport only one brand uses lives in that driver's crate
//! (serialport in `marlin_usb`); the HTTP and WebSocket transports several
//! drivers share are in [`net`], compiled only with the `net` feature.
//! Simulators plug in the in-memory versions from [`memory`]. Without the
//! feature there is no network code here, and there is never serial code.
//! [`address`] (always compiled, pure) is the rule for which printer
//! addresses the bridge may connect to.
//!
//! - [`StreamTransport`]: a byte stream (USB serial). Used by `marlin_usb`.
//! - [`RequestTransport`]: request/response (HTTP). Used by `moonraker` (M2).
//! - [`MessageTransport`]: a message socket (WebSocket JSON-RPC, later MQTT).

pub mod address;
pub mod memory;
#[cfg(feature = "net")]
pub mod net;

use std::fmt;
use std::path::PathBuf;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, watch};

use crate::error::TransportError;

// ---------------------------------------------------------------------------
// Disconnect signal
// ---------------------------------------------------------------------------

/// Fires when the transport knows the device or host is gone (cable pulled,
/// port vanished, socket closed). Cloneable; every clone sees the same signal.
///
/// A serial port can also fail silently, so drivers additionally watch for
/// read EOF, write errors and their own timeouts.
#[derive(Clone, Debug)]
pub struct DisconnectSignal(watch::Receiver<bool>);

/// The sending side of a [`DisconnectSignal`], kept by the transport.
#[derive(Debug)]
pub struct DisconnectTrigger(watch::Sender<bool>);

/// A new, not yet fired, signal and its trigger.
pub fn disconnect_signal() -> (DisconnectTrigger, DisconnectSignal) {
    let (tx, rx) = watch::channel(false);
    (DisconnectTrigger(tx), DisconnectSignal(rx))
}

impl DisconnectTrigger {
    /// Marks the connection as gone. Idempotent.
    pub fn fire(&self) {
        self.0.send_replace(true);
    }
}

impl DisconnectSignal {
    /// A signal that never fires (for transports with no way to tell).
    pub fn never() -> Self {
        let (_trigger, signal) = disconnect_signal();
        signal
    }

    pub fn is_disconnected(&self) -> bool {
        *self.0.borrow()
    }

    /// Resolves once the signal has fired. If the trigger is dropped without
    /// firing, this never resolves: a transport going away is not by itself
    /// a disconnect.
    pub async fn wait(&mut self) {
        if self.0.wait_for(|gone| *gone).await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

// ---------------------------------------------------------------------------
// Byte stream (serial)
// ---------------------------------------------------------------------------

/// A bidirectional byte stream.
pub trait ByteStream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin + ?Sized> ByteStream for T {}

/// An open byte-stream connection.
pub struct StreamConnection {
    pub stream: Box<dyn ByteStream>,
    pub disconnected: DisconnectSignal,
}

impl fmt::Debug for StreamConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StreamConnection")
            .field("disconnected", &self.disconnected.is_disconnected())
            .finish_non_exhaustive()
    }
}

/// A byte-stream transport (USB serial).
#[async_trait]
pub trait StreamTransport: Send + Sync {
    /// Opens the port. Opening again replaces (and closes) the previous
    /// connection. Fails with `Unavailable` if the device is not there.
    async fn open(&mut self) -> Result<StreamConnection, TransportError>;
    /// Releases the port. Idempotent.
    async fn close(&mut self) -> Result<(), TransportError>;
}

// ---------------------------------------------------------------------------
// Request/response (HTTP)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Delete,
}

/// A request body.
#[derive(Clone, PartialEq, Eq)]
pub enum Body {
    Empty,
    Bytes(Vec<u8>),
    /// A file sent as a multipart file upload (G-code to a Wi-Fi printer).
    FileUpload {
        file_name: String,
        path: PathBuf,
    },
}

impl fmt::Debug for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Body::Empty => f.write_str("Empty"),
            Body::Bytes(b) => write!(f, "Bytes({} bytes)", b.len()),
            Body::FileUpload { file_name, path } => f
                .debug_struct("FileUpload")
                .field("file_name", file_name)
                .field("path", path)
                .finish(),
        }
    }
}

/// A request to the printer's HTTP API. `path` is relative to the printer's
/// base URL, which the production transport holds.
///
/// `Debug` redacts header values: API keys travel in headers and secrets are
/// never logged (CLAUDE.md rule 5).
#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub method: Method,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Body,
}

impl Request {
    pub fn new(method: Method, path: impl Into<String>) -> Self {
        Request {
            method,
            path: path.into(),
            headers: Vec::new(),
            body: Body::Empty,
        }
    }

    pub fn get(path: impl Into<String>) -> Self {
        Request::new(Method::Get, path)
    }

    pub fn post(path: impl Into<String>) -> Self {
        Request::new(Method::Post, path)
    }

    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn body(mut self, body: Body) -> Self {
        self.body = body;
        self
    }

    /// The first header with this name (case-insensitive).
    pub fn header_value(&self, name: &str) -> Option<&str> {
        header_value(&self.headers, name)
    }
}

struct RedactedHeaders<'a>(&'a [(String, String)]);

impl fmt::Debug for RedactedHeaders<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entries(self.0.iter().map(|(k, _)| (k, "<redacted>")))
            .finish()
    }
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("method", &self.method)
            .field("path", &self.path)
            .field("headers", &RedactedHeaders(&self.headers))
            .field("body", &self.body)
            .finish()
    }
}

/// A response from the printer's HTTP API.
#[derive(Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Response {
            status,
            headers: Vec::new(),
            body: body.into(),
        }
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn header_value(&self, name: &str) -> Option<&str> {
        header_value(&self.headers, name)
    }
}

impl fmt::Debug for Response {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Response")
            .field("status", &self.status)
            .field("headers", &RedactedHeaders(&self.headers))
            .field("body_len", &self.body.len())
            .finish()
    }
}

fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// A request/response transport (HTTP).
#[async_trait]
pub trait RequestTransport: Send + Sync {
    /// Sends one request. Fails with `Unavailable` if the host cannot be reached.
    async fn send(&self, request: Request) -> Result<Response, TransportError>;
}

// ---------------------------------------------------------------------------
// Message socket (WebSocket, later MQTT)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    Text(String),
    Binary(Vec<u8>),
}

/// An open message connection. `incoming` ends (`None`) when the connection
/// closes; sending on `outgoing` fails once it has closed.
#[derive(Debug)]
pub struct MessageConnection {
    pub outgoing: mpsc::Sender<Message>,
    pub incoming: mpsc::Receiver<Message>,
    pub disconnected: DisconnectSignal,
}

/// A message-socket transport (WebSocket JSON-RPC, later MQTT).
#[async_trait]
pub trait MessageTransport: Send + Sync {
    /// Opens the socket. Opening again replaces (and closes) the previous
    /// connection. Fails with `Unavailable` if the host cannot be reached.
    async fn open(&mut self) -> Result<MessageConnection, TransportError>;
    /// Closes the socket. Idempotent.
    async fn close(&mut self) -> Result<(), TransportError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_debug_redacts_header_values() {
        let secret = "sk-very-secret-api-key";
        let req = Request::post("/server/files/upload")
            .header("X-Api-Key", secret)
            .body(Body::Bytes(b"G28\n".to_vec()));
        let shown = format!("{req:?}");
        assert!(!shown.contains(secret), "secret leaked: {shown}");
        assert!(shown.contains("X-Api-Key"));
        assert!(shown.contains("<redacted>"));
        // The value is still there for the transport to send.
        assert_eq!(req.header_value("x-api-key"), Some(secret));
    }

    #[test]
    fn response_debug_redacts_header_values() {
        let mut resp = Response::new(200, b"{}".to_vec());
        resp.headers
            .push(("Set-Cookie".into(), "session=abc123".into()));
        let shown = format!("{resp:?}");
        assert!(!shown.contains("abc123"), "secret leaked: {shown}");
        assert!(resp.is_success());
    }

    #[tokio::test]
    async fn disconnect_signal_fires_for_every_clone() {
        let (trigger, mut signal) = disconnect_signal();
        let mut other = signal.clone();
        assert!(!signal.is_disconnected());
        trigger.fire();
        signal.wait().await;
        other.wait().await;
        assert!(other.is_disconnected());
    }

    #[tokio::test(start_paused = true)]
    async fn dropped_trigger_is_not_a_disconnect() {
        let mut signal = DisconnectSignal::never();
        let waited = tokio::time::timeout(std::time::Duration::from_secs(60), signal.wait()).await;
        assert!(waited.is_err());
        assert!(!signal.is_disconnected());
    }
}
