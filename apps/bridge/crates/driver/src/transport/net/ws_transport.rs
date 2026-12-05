//! [`WsTransport`]: a plain WebSocket to one printer.
//!
//! The upgrade is done over a TCP connection this module opened to the
//! checked address (`client_async`), so tungstenite never resolves or
//! redirects anything: an answer other than `101` fails the open. A pump
//! task moves messages between the socket and the connection's channels,
//! pings on the clock and closes the connection (firing its disconnect
//! signal) when the printer goes quiet.

use std::fmt;

use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use super::{Endpoint, NetConfig, SecretHeaders, connect_checked};
use crate::clock::{ClockExt, SharedClock};
use crate::error::TransportError;
use crate::transport::{
    DisconnectTrigger, Message, MessageConnection, MessageTransport, disconnect_signal,
};

/// Messages buffered in each direction.
const CHANNEL_CAPACITY: usize = 256;
/// Largest message accepted from the printer.
const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

/// A [`MessageTransport`] over a plain WebSocket to one printer.
pub struct WsTransport {
    endpoint: Endpoint,
    path: String,
    clock: SharedClock,
    config: NetConfig,
    secret_headers: SecretHeaders,
    current: Option<(DisconnectTrigger, JoinHandle<()>)>,
}

impl fmt::Debug for WsTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WsTransport")
            .field("endpoint", &self.endpoint)
            .field("path", &self.path)
            .field("secret_headers", &self.secret_headers)
            .field("open", &self.current.is_some())
            .finish_non_exhaustive()
    }
}

impl WsTransport {
    /// A WebSocket to `ws://<endpoint><path>`. `path` starts with `/`.
    pub fn new(endpoint: Endpoint, path: impl Into<String>, clock: SharedClock) -> Self {
        WsTransport {
            endpoint,
            path: path.into(),
            clock,
            config: NetConfig::default(),
            secret_headers: SecretHeaders::default(),
            current: None,
        }
    }

    pub fn with_config(mut self, config: NetConfig) -> Self {
        self.config = config;
        self
    }

    /// A header sent on the upgrade request whose value is a secret (an API
    /// key). It never appears in `Debug` output or logs.
    pub fn with_secret_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.secret_headers.push(name.into(), value.into());
        self
    }

    fn end_current(&mut self) {
        if let Some((trigger, task)) = self.current.take() {
            trigger.fire();
            task.abort();
        }
    }

    fn upgrade_request(&self) -> Result<tungstenite::handshake::client::Request, TransportError> {
        let path_ok = self.path.starts_with('/')
            && !self.path.starts_with("//")
            && self.path.bytes().all(|b| b.is_ascii_graphic());
        if !path_ok {
            return Err(TransportError::Protocol(format!(
                "not a WebSocket path: {:?}",
                self.path
            )));
        }
        let url = format!("ws://{}{}", self.endpoint.authority(), self.path);
        let mut req = url
            .into_client_request()
            .map_err(|e| TransportError::Protocol(format!("bad WebSocket address: {e}")))?;
        for (name, value) in self.secret_headers.iter() {
            let name = tungstenite::http::HeaderName::from_bytes(name.as_bytes())
                .map_err(|_| TransportError::Protocol(format!("bad header name {name:?}")))?;
            let mut value = tungstenite::http::HeaderValue::from_str(value)
                .map_err(|_| TransportError::Protocol(format!("bad value for header {name}")))?;
            value.set_sensitive(true);
            req.headers_mut().insert(name, value);
        }
        Ok(req)
    }
}

impl Drop for WsTransport {
    fn drop(&mut self) {
        self.end_current();
    }
}

#[async_trait]
impl MessageTransport for WsTransport {
    async fn open(&mut self) -> Result<MessageConnection, TransportError> {
        self.end_current();
        let request = self.upgrade_request()?;
        let stream = connect_checked(&self.endpoint, &self.clock, &self.config).await?;
        let mut ws_config = WebSocketConfig::default();
        ws_config.max_message_size = Some(MAX_MESSAGE_BYTES);
        ws_config.max_frame_size = Some(MAX_MESSAGE_BYTES);
        let endpoint = self.endpoint.clone();
        let (ws, _response) = self
            .clock
            .timeout(
                self.config.request_timeout,
                tokio_tungstenite::client_async_with_config(request, stream, Some(ws_config)),
            )
            .await
            .map_err(|_| {
                TransportError::Unavailable(format!("WebSocket upgrade to {endpoint} timed out"))
            })?
            .map_err(|e| match e {
                // Never followed, never shown in full (headers may echo secrets).
                tungstenite::Error::Http(resp) => TransportError::Protocol(format!(
                    "WebSocket upgrade refused with HTTP status {}",
                    resp.status().as_u16()
                )),
                tungstenite::Error::Io(e) => TransportError::Io(e),
                other => TransportError::Protocol(format!("WebSocket upgrade failed: {other}")),
            })?;

        let (trigger, signal) = disconnect_signal();
        let (out_tx, out_rx) = tokio::sync::mpsc::channel(CHANNEL_CAPACITY);
        let (in_tx, in_rx) = tokio::sync::mpsc::channel(CHANNEL_CAPACITY);
        let pump = Pump {
            clock: self.clock.clone(),
            config: self.config.clone(),
            out_rx,
            in_tx,
            closed: signal.clone(),
        };
        let task_trigger = DisconnectTrigger(trigger.0.clone());
        let task = tokio::spawn(async move {
            pump.run(ws).await;
            task_trigger.fire();
        });
        self.current = Some((trigger, task));
        Ok(MessageConnection {
            outgoing: out_tx,
            incoming: in_rx,
            disconnected: signal,
        })
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.end_current();
        Ok(())
    }
}

struct Pump {
    clock: SharedClock,
    config: NetConfig,
    out_rx: tokio::sync::mpsc::Receiver<Message>,
    in_tx: tokio::sync::mpsc::Sender<Message>,
    closed: crate::transport::DisconnectSignal,
}

impl Pump {
    async fn run<S>(mut self, ws: tokio_tungstenite::WebSocketStream<S>)
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
    {
        let (mut sink, mut stream) = ws.split();
        let mut last_heard = self.clock.now();
        let mut next_ping = last_heard + self.config.ping_interval;
        loop {
            let tick = self.clock.sleep_until(next_ping);
            tokio::select! {
                () = self.closed.wait() => break,
                out = self.out_rx.recv() => match out {
                    Some(m) => {
                        let frame = match m {
                            Message::Text(t) => tungstenite::Message::Text(t.into()),
                            Message::Binary(b) => tungstenite::Message::Binary(b.into()),
                        };
                        if sink.send(frame).await.is_err() {
                            break;
                        }
                    }
                    // The driver dropped its sender: close politely.
                    None => {
                        let _ = sink.close().await;
                        break;
                    }
                },
                frame = stream.next() => {
                    last_heard = self.clock.now();
                    let msg = match frame {
                        Some(Ok(tungstenite::Message::Text(t))) => Message::Text(t.to_string()),
                        Some(Ok(tungstenite::Message::Binary(b))) => Message::Binary(b.to_vec()),
                        Some(Ok(tungstenite::Message::Ping(_) | tungstenite::Message::Pong(_))) => {
                            // tungstenite queues the pong; flush sends it.
                            if sink.flush().await.is_err() {
                                break;
                            }
                            continue;
                        }
                        Some(Ok(tungstenite::Message::Frame(_))) => continue,
                        Some(Ok(tungstenite::Message::Close(_)) | Err(_)) | None => break,
                    };
                    if self.in_tx.send(msg).await.is_err() {
                        let _ = sink.close().await;
                        break;
                    }
                },
                () = tick => {
                    let now = self.clock.now();
                    if now.duration_since(last_heard) >= self.config.idle_timeout {
                        break;
                    }
                    if sink.send(tungstenite::Message::Ping(Vec::new().into())).await.is_err() {
                        break;
                    }
                    next_ping = now + self.config.ping_interval;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::TokioClock;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::handshake::server::{
        ErrorResponse, Request as UpgradeRequest, Response as UpgradeResponse,
    };

    /// A WebSocket echo server that records the upgrade's `X-Api-Key`.
    async fn echo_server() -> (u16, tokio::sync::mpsc::UnboundedReceiver<Option<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let cb = |req: &UpgradeRequest,
                              resp: UpgradeResponse|
                     -> Result<UpgradeResponse, ErrorResponse> {
                        let key = req
                            .headers()
                            .get("x-api-key")
                            .map(|v| v.to_str().unwrap().to_owned());
                        let _ = tx.send(key);
                        Ok(resp)
                    };
                    let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(sock, cb).await else {
                        return;
                    };
                    while let Some(Ok(m)) = ws.next().await {
                        if (m.is_text() || m.is_binary()) && ws.send(m).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        (port, rx)
    }

    fn transport(port: u16) -> WsTransport {
        WsTransport::new(
            Endpoint::new("127.0.0.1", port).unwrap(),
            "/websocket",
            TokioClock::shared(),
        )
        .with_config(NetConfig::loopback_for_tests())
    }

    #[tokio::test]
    async fn round_trip_with_the_api_key_on_the_upgrade() {
        let (port, mut keys) = echo_server().await;
        let mut t = transport(port).with_secret_header("X-Api-Key", "ws-s3cret");
        assert!(!format!("{t:?}").contains("ws-s3cret"));
        let mut conn = t.open().await.unwrap();
        assert_eq!(keys.recv().await.unwrap().as_deref(), Some("ws-s3cret"));
        conn.outgoing
            .send(Message::Text("{\"id\":1}".into()))
            .await
            .unwrap();
        assert_eq!(
            conn.incoming.recv().await,
            Some(Message::Text("{\"id\":1}".into()))
        );
        t.close().await.unwrap();
        conn.disconnected.wait().await;
        assert!(conn.disconnected.is_disconnected());
    }

    #[tokio::test]
    async fn server_going_away_fires_the_signal_and_ends_incoming() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let ws = tokio_tungstenite::accept_async(sock).await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
            drop(ws);
        });
        let mut t = transport(port);
        let mut conn = t.open().await.unwrap();
        assert_eq!(conn.incoming.recv().await, None);
        conn.disconnected.wait().await;
    }

    #[tokio::test]
    async fn never_follows_a_redirect_on_the_upgrade() {
        let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_port = target.local_addr().unwrap().port();
        let (hit_tx, mut hit_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        tokio::spawn(async move {
            while target.accept().await.is_ok() {
                let _ = hit_tx.send(());
            }
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let reply = format!(
                    "HTTP/1.1 302 Found\r\nLocation: ws://127.0.0.1:{target_port}/websocket\r\nContent-Length: 0\r\n\r\n"
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            }
        });
        let err = transport(port)
            .with_secret_header("X-Api-Key", "k")
            .open()
            .await
            .unwrap_err();
        assert!(
            matches!(&err, TransportError::Protocol(m) if m.contains("302")),
            "{err}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(hit_rx.try_recv().is_err(), "the redirect was followed");
    }

    #[tokio::test]
    async fn refuses_a_public_address() {
        let err = WsTransport::new(
            Endpoint::new("8.8.8.8", 7125).unwrap(),
            "/websocket",
            TokioClock::shared(),
        )
        .open()
        .await
        .unwrap_err();
        assert!(matches!(err, TransportError::Unavailable(m) if m.contains("public")));
    }

    #[tokio::test]
    async fn closes_when_the_peer_goes_quiet() {
        // Upgrades, then never reads or writes again (not even pongs).
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let ws = tokio_tungstenite::accept_async(sock).await.unwrap();
            tokio::time::sleep(Duration::from_secs(30)).await;
            drop(ws);
        });
        let mut t = transport(port).with_config(NetConfig {
            ping_interval: Duration::from_millis(50),
            idle_timeout: Duration::from_millis(200),
            ..NetConfig::loopback_for_tests()
        });
        let mut conn = t.open().await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), conn.disconnected.wait())
            .await
            .expect("closed for silence");
        assert_eq!(conn.incoming.recv().await, None);
    }
}
