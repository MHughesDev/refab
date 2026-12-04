//! The link's one UDP socket, shared by QUIC, STUN and knocks
//! (`remote-link.md`, "The PC's addresses"), as quinn's socket.
//!
//! Every datagram is classified by its first bytes. A STUN message goes
//! to the STUN client, and only if it comes from a STUN server this PC
//! asked; a knock goes to the [`Gate`]; QUIC reaches quinn only from an
//! address the gate has open. Everything else is dropped unread: QUIC never
//! sees it, so the port answers nothing to a scanner.

use std::fmt;
use std::future::Future;
use std::io::{self, IoSliceMut};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, ready};

use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, UdpPoller};
use refab_remote_link::{PacketKind, classify};
use tokio::io::ReadBuf;
use tokio::sync::mpsc;

use super::gate::Gate;

/// How many dropped datagrams one poll reads before it yields.
const BUDGET: usize = 64;

/// Where STUN replies go: only from the servers asked.
#[derive(Default)]
pub struct StunTap {
    servers: Mutex<Vec<SocketAddr>>,
    tx: Mutex<Option<StunSender>>,
}

/// Where a STUN reply goes: its sender and the datagram.
type StunSender = mpsc::Sender<(SocketAddr, Vec<u8>)>;

impl StunTap {
    /// Expect replies from `servers`, delivered on `tx`.
    pub fn expect(&self, servers: Vec<SocketAddr>, tx: mpsc::Sender<(SocketAddr, Vec<u8>)>) {
        *self.servers.lock().unwrap_or_else(|e| e.into_inner()) =
            servers.into_iter().map(canonical).collect();
        *self.tx.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
    }

    fn offer(&self, src: SocketAddr, data: &[u8]) {
        let src = canonical(src);
        if !self
            .servers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&src)
        {
            return;
        }
        if let Some(tx) = &*self.tx.lock().unwrap_or_else(|e| e.into_inner()) {
            let _ = tx.try_send((src, data.to_vec()));
        }
    }
}

fn canonical(addr: SocketAddr) -> SocketAddr {
    match addr {
        SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
            Some(v4) => SocketAddr::new(IpAddr::V4(v4), v6.port()),
            None => addr,
        },
        v4 => v4,
    }
}

/// The link's socket.
pub struct LinkSocket {
    io: tokio::net::UdpSocket,
    v6: bool,
    gate: Arc<Gate>,
    stun: Arc<StunTap>,
}

impl fmt::Debug for LinkSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LinkSocket").finish_non_exhaustive()
    }
}

impl LinkSocket {
    /// Bind `addr` (`[::]:port` dual-stack in production).
    pub fn bind(addr: SocketAddr, gate: Arc<Gate>, stun: Arc<StunTap>) -> io::Result<Self> {
        let domain = if addr.is_ipv6() {
            socket2::Domain::IPV6
        } else {
            socket2::Domain::IPV4
        };
        let socket =
            socket2::Socket::new(domain, socket2::Type::DGRAM, Some(socket2::Protocol::UDP))?;
        if addr.is_ipv6() {
            // Dual stack: IPv4 arrives as IPv4-mapped addresses.
            socket.set_only_v6(false)?;
        }
        socket.set_nonblocking(true)?;
        socket.bind(&addr.into())?;
        let io = tokio::net::UdpSocket::from_std(socket.into())?;
        Ok(LinkSocket {
            io,
            v6: addr.is_ipv6(),
            gate,
            stun,
        })
    }

    /// `addr` in the socket's family (IPv4 as IPv4-mapped on `[::]`).
    fn dest(&self, addr: SocketAddr) -> SocketAddr {
        match addr {
            SocketAddr::V4(v4) if self.v6 => {
                SocketAddr::new(IpAddr::V6(v4.ip().to_ipv6_mapped()), v4.port())
            }
            SocketAddr::V6(v6) if !self.v6 => match v6.ip().to_ipv4_mapped() {
                Some(v4) => SocketAddr::new(IpAddr::V4(v4), v6.port()),
                None => addr,
            },
            a => a,
        }
    }

    /// Send one datagram of our own (a STUN request or a PC knock).
    pub async fn send_raw(&self, to: SocketAddr, data: &[u8]) -> io::Result<()> {
        self.io.send_to(data, self.dest(to)).await.map(|_| ())
    }

    /// The bound address.
    pub fn local(&self) -> io::Result<SocketAddr> {
        self.io.local_addr()
    }
}

type Writable = Pin<Box<dyn Future<Output = io::Result<()>> + Send + Sync>>;

struct Poller {
    socket: Arc<LinkSocket>,
    fut: Option<Writable>,
}

impl fmt::Debug for Poller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Poller").finish_non_exhaustive()
    }
}

impl UdpPoller for Poller {
    fn poll_writable(self: Pin<&mut Self>, cx: &mut Context) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.fut.is_none() {
            let socket = this.socket.clone();
            this.fut = Some(Box::pin(async move { socket.io.writable().await }));
        }
        let result = this
            .fut
            .as_mut()
            .map_or(Poll::Ready(Ok(())), |f| f.as_mut().poll(cx));
        if result.is_ready() {
            this.fut = None;
        }
        result
    }
}

impl AsyncUdpSocket for LinkSocket {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        Box::pin(Poller {
            socket: self,
            fut: None,
        })
    }

    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        self.io
            .try_send_to(transmit.contents, self.dest(transmit.destination))
            .map(|_| ())
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        let Some(buf) = bufs.first_mut() else {
            return Poll::Ready(Ok(0));
        };
        for _ in 0..BUDGET {
            let mut rb = ReadBuf::new(buf);
            let src = match ready!(self.io.poll_recv_from(cx, &mut rb)) {
                Ok(src) => src,
                // Windows reports an ICMP "port unreachable" from an
                // earlier send this way; it is not the socket failing.
                Err(e) if e.kind() == io::ErrorKind::ConnectionReset => continue,
                Err(e) => return Poll::Ready(Err(e)),
            };
            let len = rb.filled().len();
            let data = &buf[..len];
            match classify(data) {
                PacketKind::Quic => {
                    if self.gate.quic_allowed(src) {
                        meta[0] = RecvMeta {
                            addr: src,
                            len,
                            stride: len,
                            ..RecvMeta::default()
                        };
                        return Poll::Ready(Ok(1));
                    }
                }
                PacketKind::Knock => {
                    self.gate.on_knock(src, data);
                }
                PacketKind::Stun => self.stun.offer(src, data),
            }
        }
        // Many dropped datagrams in a row: let other tasks run.
        cx.waker().wake_by_ref();
        Poll::Pending
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.io.local_addr()
    }

    fn may_fragment(&self) -> bool {
        true
    }
}

/// The unspecified IPv6 address, `[::]`.
pub const ANY_V6: IpAddr = IpAddr::V6(Ipv6Addr::UNSPECIFIED);
