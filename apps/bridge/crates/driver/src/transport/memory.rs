//! In-memory transports for simulators (ADR-0020).
//!
//! Each one comes with a [`PlugHandle`] that simulates pulling the cable or
//! the host going away (`unplug`) and coming back (`replug`). While unplugged,
//! `open`/`send` fail with [`TransportError::Unavailable`].

use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use futures::future::BoxFuture;
use tokio::io::DuplexStream;
use tokio::sync::mpsc;

use super::{
    DisconnectSignal, DisconnectTrigger, Message, MessageConnection, MessageTransport, Request,
    RequestTransport, Response, StreamConnection, StreamTransport, disconnect_signal,
};
use crate::error::TransportError;

/// Buffer size of the in-memory byte stream, in bytes.
pub const DEFAULT_STREAM_BUFFER: usize = 64 * 1024;

#[derive(Debug)]
struct PlugState {
    plugged: bool,
    current: Option<DisconnectTrigger>,
}

/// Simulates the cable: shared by a memory transport and the test or
/// simulator that drives it.
#[derive(Clone, Debug)]
pub struct PlugHandle(Arc<Mutex<PlugState>>);

impl PlugHandle {
    fn new() -> Self {
        PlugHandle(Arc::new(Mutex::new(PlugState {
            plugged: true,
            current: None,
        })))
    }

    fn lock(&self) -> MutexGuard<'_, PlugState> {
        // A panic elsewhere must not stop a simulated unplug.
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Pulls the cable: the open connection's disconnect signal fires and
    /// the transport refuses to open until `replug`.
    pub fn unplug(&self) {
        let mut st = self.lock();
        st.plugged = false;
        if let Some(t) = st.current.take() {
            t.fire();
        }
    }

    /// Plugs the cable back in. Nothing reconnects by itself: the driver has
    /// to `open` again.
    pub fn replug(&self) {
        self.lock().plugged = true;
    }

    pub fn is_plugged(&self) -> bool {
        self.lock().plugged
    }

    /// Starts a new connection: closes the previous one and returns the new
    /// connection's signal, or `Unavailable` while unplugged.
    fn begin_connection(&self) -> Result<DisconnectSignal, TransportError> {
        let mut st = self.lock();
        if !st.plugged {
            return Err(TransportError::Unavailable("unplugged".into()));
        }
        if let Some(old) = st.current.take() {
            old.fire();
        }
        let (trigger, signal) = disconnect_signal();
        st.current = Some(trigger);
        Ok(signal)
    }

    fn end_connection(&self) {
        if let Some(t) = self.lock().current.take() {
            t.fire();
        }
    }
}

// ---------------------------------------------------------------------------
// Byte stream
// ---------------------------------------------------------------------------

/// The simulated device's end of one connection. The device must stop
/// serving (drop `stream`) once `closed` fires.
#[derive(Debug)]
pub struct DeviceConnection {
    pub stream: DuplexStream,
    pub closed: DisconnectSignal,
}

/// Where the simulated device accepts connections.
#[derive(Debug)]
pub struct DevicePort {
    rx: mpsc::UnboundedReceiver<DeviceConnection>,
}

impl DevicePort {
    /// The next connection the driver opens; `None` once the transport is
    /// dropped.
    pub async fn accept(&mut self) -> Option<DeviceConnection> {
        self.rx.recv().await
    }
}

/// An in-memory [`StreamTransport`].
#[derive(Debug)]
pub struct MemoryStreamTransport {
    plug: PlugHandle,
    tx: mpsc::UnboundedSender<DeviceConnection>,
    buffer: usize,
}

/// A byte-stream link: the transport for the driver, the port for the
/// simulated device, and the cable.
pub fn stream_link() -> (MemoryStreamTransport, DevicePort, PlugHandle) {
    stream_link_with_buffer(DEFAULT_STREAM_BUFFER)
}

/// [`stream_link`] with a chosen buffer size (small buffers simulate a slow
/// serial line filling up).
pub fn stream_link_with_buffer(buffer: usize) -> (MemoryStreamTransport, DevicePort, PlugHandle) {
    let (tx, rx) = mpsc::unbounded_channel();
    let plug = PlugHandle::new();
    (
        MemoryStreamTransport {
            plug: plug.clone(),
            tx,
            buffer,
        },
        DevicePort { rx },
        plug,
    )
}

#[async_trait]
impl StreamTransport for MemoryStreamTransport {
    async fn open(&mut self) -> Result<StreamConnection, TransportError> {
        let signal = self.plug.begin_connection()?;
        let (host, device) = tokio::io::duplex(self.buffer);
        self.tx
            .send(DeviceConnection {
                stream: device,
                closed: signal.clone(),
            })
            .map_err(|_| TransportError::Unavailable("no device on the port".into()))?;
        Ok(StreamConnection {
            stream: Box::new(host),
            disconnected: signal,
        })
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.plug.end_connection();
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Request/response
// ---------------------------------------------------------------------------

type Handler =
    Arc<dyn Fn(Request) -> BoxFuture<'static, Result<Response, TransportError>> + Send + Sync>;

/// An in-memory [`RequestTransport`]: every request is answered by a handler
/// (recorded fixtures or a simulated printer API).
#[derive(Clone)]
pub struct MemoryRequestTransport {
    plug: PlugHandle,
    handler: Handler,
}

impl std::fmt::Debug for MemoryRequestTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryRequestTransport")
            .field("plugged", &self.plug.is_plugged())
            .finish_non_exhaustive()
    }
}

impl MemoryRequestTransport {
    pub fn new<F, Fut>(handler: F) -> (Self, PlugHandle)
    where
        F: Fn(Request) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<Response, TransportError>> + Send + 'static,
    {
        let plug = PlugHandle::new();
        let handler: Handler = Arc::new(move |req| Box::pin(handler(req)));
        (
            MemoryRequestTransport {
                plug: plug.clone(),
                handler,
            },
            plug,
        )
    }
}

#[async_trait]
impl RequestTransport for MemoryRequestTransport {
    async fn send(&self, request: Request) -> Result<Response, TransportError> {
        if !self.plug.is_plugged() {
            return Err(TransportError::Unavailable("host unreachable".into()));
        }
        (self.handler)(request).await
    }
}

// ---------------------------------------------------------------------------
// Message socket
// ---------------------------------------------------------------------------

/// The simulated peer's end of one message connection. The peer must stop
/// serving (drop both channels) once `closed` fires.
#[derive(Debug)]
pub struct PeerConnection {
    /// Messages from the driver.
    pub incoming: mpsc::Receiver<Message>,
    /// Messages to the driver.
    pub outgoing: mpsc::Sender<Message>,
    pub closed: DisconnectSignal,
}

/// Where the simulated peer accepts message connections.
#[derive(Debug)]
pub struct MessagePeer {
    rx: mpsc::UnboundedReceiver<PeerConnection>,
}

impl MessagePeer {
    /// The next connection the driver opens; `None` once the transport is
    /// dropped.
    pub async fn accept(&mut self) -> Option<PeerConnection> {
        self.rx.recv().await
    }
}

/// An in-memory [`MessageTransport`].
#[derive(Debug)]
pub struct MemoryMessageTransport {
    plug: PlugHandle,
    tx: mpsc::UnboundedSender<PeerConnection>,
    capacity: usize,
}

/// A message link: the transport for the driver, the peer for the simulated
/// printer, and the cable. `capacity` bounds each direction's queue.
pub fn message_link(capacity: usize) -> (MemoryMessageTransport, MessagePeer, PlugHandle) {
    let (tx, rx) = mpsc::unbounded_channel();
    let plug = PlugHandle::new();
    (
        MemoryMessageTransport {
            plug: plug.clone(),
            tx,
            capacity: capacity.max(1),
        },
        MessagePeer { rx },
        plug,
    )
}

#[async_trait]
impl MessageTransport for MemoryMessageTransport {
    async fn open(&mut self) -> Result<MessageConnection, TransportError> {
        let signal = self.plug.begin_connection()?;
        let (to_peer_tx, to_peer_rx) = mpsc::channel(self.capacity);
        let (to_host_tx, to_host_rx) = mpsc::channel(self.capacity);
        self.tx
            .send(PeerConnection {
                incoming: to_peer_rx,
                outgoing: to_host_tx,
                closed: signal.clone(),
            })
            .map_err(|_| TransportError::Unavailable("no peer".into()))?;
        Ok(MessageConnection {
            outgoing: to_peer_tx,
            incoming: to_host_rx,
            disconnected: signal,
        })
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.plug.end_connection();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::Body;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    #[tokio::test]
    async fn stream_link_round_trip() {
        let (mut transport, mut port, _plug) = stream_link();
        let device = tokio::spawn(async move {
            let conn = port.accept().await.expect("connection");
            let (r, mut w) = tokio::io::split(conn.stream);
            let mut line = String::new();
            BufReader::new(r).read_line(&mut line).await.unwrap();
            w.write_all(format!("echo {line}").as_bytes())
                .await
                .unwrap();
        });
        let mut conn = transport.open().await.unwrap();
        conn.stream.write_all(b"M115\n").await.unwrap();
        let mut reply = String::new();
        BufReader::new(&mut conn.stream)
            .read_line(&mut reply)
            .await
            .unwrap();
        assert_eq!(reply, "echo M115\n");
        device.await.unwrap();
    }

    #[tokio::test]
    async fn unplugged_stream_refuses_open_until_replugged() {
        let (mut transport, _port, plug) = stream_link();
        plug.unplug();
        assert!(matches!(
            transport.open().await,
            Err(TransportError::Unavailable(_))
        ));
        plug.replug();
        assert!(transport.open().await.is_ok());
    }

    #[tokio::test]
    async fn unplug_fires_signal_on_both_ends_and_device_hangs_up() {
        let (mut transport, mut port, plug) = stream_link();
        let mut conn = transport.open().await.unwrap();
        let mut dev = port.accept().await.unwrap();
        let device = tokio::spawn(async move {
            // A well-behaved simulated device stops when the cable goes.
            dev.closed.wait().await;
            drop(dev.stream);
        });
        plug.unplug();
        conn.disconnected.wait().await;
        assert!(conn.disconnected.is_disconnected());
        device.await.unwrap();
        let mut buf = [0u8; 8];
        assert_eq!(conn.stream.read(&mut buf).await.unwrap(), 0, "EOF");
    }

    #[tokio::test]
    async fn reopen_closes_previous_stream_connection() {
        let (mut transport, mut port, _plug) = stream_link();
        let first = transport.open().await.unwrap();
        let _second = transport.open().await.unwrap();
        assert!(first.disconnected.is_disconnected());
        assert!(port.accept().await.unwrap().closed.is_disconnected());
        assert!(!port.accept().await.unwrap().closed.is_disconnected());
    }

    #[tokio::test]
    async fn close_ends_stream_connection() {
        let (mut transport, _port, _plug) = stream_link();
        let conn = transport.open().await.unwrap();
        transport.close().await.unwrap();
        assert!(conn.disconnected.is_disconnected());
        transport.close().await.unwrap();
    }

    #[tokio::test]
    async fn request_transport_answers_and_can_be_unplugged() {
        let (transport, plug) = MemoryRequestTransport::new(|req: Request| async move {
            assert_eq!(req.path, "/printer/info");
            Ok(Response::new(200, b"{\"state\":\"ready\"}".to_vec()))
        });
        let resp = transport
            .send(Request::get("/printer/info").body(Body::Empty))
            .await
            .unwrap();
        assert!(resp.is_success());
        plug.unplug();
        assert!(matches!(
            transport.send(Request::get("/printer/info")).await,
            Err(TransportError::Unavailable(_))
        ));
        plug.replug();
        assert!(transport.send(Request::get("/printer/info")).await.is_ok());
    }

    #[tokio::test]
    async fn message_link_round_trip_and_unplug_closes() {
        let (mut transport, mut peer, plug) = message_link(8);
        let mut conn = transport.open().await.unwrap();
        let mut p = peer.accept().await.unwrap();
        conn.outgoing
            .send(Message::Text("{\"method\":\"server.info\"}".into()))
            .await
            .unwrap();
        assert_eq!(
            p.incoming.recv().await,
            Some(Message::Text("{\"method\":\"server.info\"}".into()))
        );
        p.outgoing.send(Message::Binary(vec![1, 2])).await.unwrap();
        assert_eq!(
            conn.incoming.recv().await,
            Some(Message::Binary(vec![1, 2]))
        );

        plug.unplug();
        conn.disconnected.wait().await;
        p.closed.wait().await;
        drop(p);
        assert_eq!(conn.incoming.recv().await, None);
        assert!(conn.outgoing.send(Message::Text("x".into())).await.is_err());
        assert!(matches!(
            transport.open().await,
            Err(TransportError::Unavailable(_))
        ));
    }
}
