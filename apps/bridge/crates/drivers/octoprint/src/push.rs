//! The production push socket: a plain WebSocket to OctoPrint's
//! `/sockjs/websocket` (SockJS's raw WebSocket endpoint, without SockJS
//! framing), as a [`MessageTransport`].
//!
//! The host is resolved and checked like the REST API's (loopback or
//! private-network only) and the TCP connection goes to a checked address.
//! An upgrade answered with anything but `101` (a redirect included) fails;
//! nothing is followed.

use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use refab_driver::{
    DisconnectTrigger, Message, MessageConnection, MessageTransport, TransportError, async_trait,
    disconnect_signal,
};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::address::{BaseUrl, resolve_checked};

/// Queue length in each direction.
const QUEUE: usize = 64;
/// Largest message accepted (OctoPrint's `history` message is the largest).
const MAX_MESSAGE: usize = 8 << 20;

/// The push socket of one OctoPrint.
pub struct PushSocketTransport {
    base: BaseUrl,
    connect_timeout: Duration,
    current: Option<(Arc<DisconnectTrigger>, JoinHandle<()>)>,
    refused: Vec<SocketAddr>,
}

impl fmt::Debug for PushSocketTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PushSocketTransport")
            .field("base", &self.base)
            .field("open", &self.current.is_some())
            .finish()
    }
}

impl PushSocketTransport {
    pub fn new(base: BaseUrl, connect_timeout: Duration) -> Self {
        PushSocketTransport {
            base,
            connect_timeout,
            current: None,
            refused: Vec::new(),
        }
    }

    /// Refuses Refab's own listeners in `refused` (ADR-0045).
    pub fn with_refused(mut self, refused: Vec<SocketAddr>) -> Self {
        self.refused = refused;
        self
    }

    fn end_current(&mut self) {
        if let Some((trigger, task)) = self.current.take() {
            trigger.fire();
            task.abort();
        }
    }
}

impl Drop for PushSocketTransport {
    fn drop(&mut self) {
        self.end_current();
    }
}

async fn connect_tcp(
    addrs: &[std::net::SocketAddr],
    timeout: Duration,
) -> Result<TcpStream, TransportError> {
    let mut last = String::from("no address");
    for addr in addrs {
        match tokio::time::timeout(timeout, TcpStream::connect(addr)).await {
            Ok(Ok(s)) => return Ok(s),
            Ok(Err(e)) => last = e.to_string(),
            Err(_) => last = "timed out".into(),
        }
    }
    Err(TransportError::Unavailable(last))
}

#[async_trait]
impl MessageTransport for PushSocketTransport {
    async fn open(&mut self) -> Result<MessageConnection, TransportError> {
        self.end_current();
        let addrs = resolve_checked(&self.base.host(), self.base.port(), &self.refused)
            .await
            .map_err(|e| TransportError::Unavailable(e.to_string()))?;
        let tcp = connect_tcp(&addrs, self.connect_timeout).await?;
        let config = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE));
        let (ws, _resp) = tokio::time::timeout(
            self.connect_timeout,
            tokio_tungstenite::client_async_with_config(self.base.push_url(), tcp, Some(config)),
        )
        .await
        .map_err(|_| TransportError::Unavailable("push socket upgrade timed out".into()))?
        .map_err(|e| TransportError::Protocol(format!("push socket upgrade: {e}")))?;

        let (to_peer_tx, mut to_peer_rx) = mpsc::channel::<Message>(QUEUE);
        let (to_host_tx, to_host_rx) = mpsc::channel::<Message>(QUEUE);
        // Fired when the pump ends (socket closed, driver gone) and by
        // `close`/reopen, which also stop the pump.
        let (trigger, signal) = disconnect_signal();
        let trigger = Arc::new(trigger);
        let pump_end = trigger.clone();
        let task = tokio::spawn(async move {
            let (mut sink, mut stream) = ws.split();
            loop {
                tokio::select! {
                    out = to_peer_rx.recv() => {
                        let frame = match out {
                            Some(Message::Text(t)) => WsMessage::text(t),
                            Some(Message::Binary(b)) => WsMessage::binary(b),
                            None => break,
                        };
                        if sink.send(frame).await.is_err() {
                            break;
                        }
                    }
                    inc = stream.next() => {
                        let msg = match inc {
                            Some(Ok(WsMessage::Text(t))) => Message::Text(t.as_str().to_owned()),
                            Some(Ok(WsMessage::Binary(b))) => Message::Binary(b.to_vec()),
                            Some(Ok(WsMessage::Close(_)) | Err(_)) | None => break,
                            Some(Ok(_)) => continue,
                        };
                        if to_host_tx.send(msg).await.is_err() {
                            break;
                        }
                    }
                }
            }
            let _ = sink.close().await;
            pump_end.fire();
        });
        self.current = Some((trigger, task));
        Ok(MessageConnection {
            outgoing: to_peer_tx,
            incoming: to_host_rx,
            disconnected: signal,
        })
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.end_current();
        Ok(())
    }
}
