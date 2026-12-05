//! Open connections on the local-network listener, so removing a phone
//! closes its connections at once (safety policy, "Pairing a phone").
//!
//! Each accepted connection is registered under its peer address (one TCP
//! connection each). When a phone's credential is accepted on a connection,
//! the phone's ID is noted on it; [`Connections::close_phone`] then closes
//! every connection that carried it. A closed connection fails its next read
//! or write, and an idle one is woken to fail at once.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::watch;

struct Conn {
    close: watch::Sender<bool>,
    phones: HashSet<String>,
}

/// The open local-network connections.
#[derive(Default)]
pub struct Connections {
    open: Mutex<HashMap<SocketAddr, Conn>>,
}

impl Connections {
    fn lock(&self) -> MutexGuard<'_, HashMap<SocketAddr, Conn>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Register a new connection from `peer`.
    pub fn open(self: &Arc<Self>, peer: SocketAddr) -> Registration {
        let (tx, rx) = watch::channel(false);
        self.lock().insert(
            peer,
            Conn {
                close: tx,
                phones: HashSet::new(),
            },
        );
        Registration {
            peer,
            closed: rx,
            registry: Arc::downgrade(self),
        }
    }

    /// Note that `phone_id`'s credential was accepted on `peer`'s connection.
    pub fn tag(&self, peer: SocketAddr, phone_id: &str) {
        if let Some(conn) = self.lock().get_mut(&peer) {
            conn.phones.insert(phone_id.to_owned());
        }
    }

    /// Close every connection that carried `phone_id`; returns how many.
    pub fn close_phone(&self, phone_id: &str) -> usize {
        let open = self.lock();
        let mut closed = 0;
        for conn in open.values().filter(|c| c.phones.contains(phone_id)) {
            let _ = conn.close.send(true);
            closed += 1;
        }
        closed
    }

    /// How many connections are open.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// No connection is open.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A connection's place in [`Connections`]; dropping it unregisters.
pub struct Registration {
    peer: SocketAddr,
    closed: watch::Receiver<bool>,
    registry: Weak<Connections>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        if let Some(registry) = self.registry.upgrade() {
            registry.lock().remove(&self.peer);
        }
    }
}

type Closed = Pin<Box<dyn Future<Output = ()> + Send>>;

/// A stream that fails once its connection is closed.
pub struct Closable<S> {
    inner: S,
    closed: Closed,
    _registration: Registration,
}

impl<S> Closable<S> {
    /// Wrap `inner`, registered as `registration`.
    pub fn new(inner: S, registration: Registration) -> Self {
        let mut rx = registration.closed.clone();
        let closed = Box::pin(async move {
            let _ = rx.wait_for(|closed| *closed).await;
        });
        Closable {
            inner,
            closed,
            _registration: registration,
        }
    }

    fn check(&mut self, cx: &mut Context<'_>) -> io::Result<()> {
        match self.closed.as_mut().poll(cx) {
            Poll::Ready(()) => Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "the connection was closed",
            )),
            Poll::Pending => Ok(()),
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Closable<S> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        this.check(cx)?;
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Closable<S> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        this.check(cx)?;
        Pin::new(&mut this.inner).poll_write(cx, data)
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        this.check(cx)?;
        Pin::new(&mut this.inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}
