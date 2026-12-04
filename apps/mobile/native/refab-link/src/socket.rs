//! The one UDP socket, shared by QUIC, STUN and knocks (remote-link.md,
//! "The PC's addresses", "Stealth"), with the PC's packet classification.
//! QUIC sees a datagram only if the filter admits it; everything else is
//! handled by the filter (STUN answers) or dropped unread.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::{self, IoSliceMut};
use std::net::{IpAddr, Ipv6Addr, SocketAddr, SocketAddrV6, UdpSocket};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};

use quinn::udp::{RecvMeta, Transmit};
use quinn::{AsyncUdpSocket, Runtime, UdpPoller};
use refab_remote_link::{PacketKind, classify};
use socket2::{Domain, Protocol, Socket, Type};
use tokio::sync::Notify;

use crate::stun;

/// Decides what reaches QUIC.
pub trait Filter: Send + Sync + 'static {
    /// True to hand the datagram to QUIC; false drops it (after the filter
    /// took what it wanted from it).
    fn admit(&self, from: SocketAddr, datagram: &[u8]) -> bool;
}

/// An address as the other side sees it: an IPv4-mapped IPv6 address (from
/// the dual-stack socket) as plain IPv4.
pub fn canonical(addr: SocketAddr) -> SocketAddr {
    match addr {
        SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
            Some(v4) => SocketAddr::new(IpAddr::V4(v4), v6.port()),
            None => SocketAddr::V6(SocketAddrV6::new(*v6.ip(), v6.port(), 0, 0)),
        },
        v4 => v4,
    }
}

/// A STUN transaction: the server asked and, once it answered, the address it saw.
type StunAsked = (SocketAddr, Option<SocketAddr>);

/// The phone's filter: QUIC only from the PC addresses this attempt tried;
/// STUN answers only from the servers asked, for a transaction asked;
/// knocks (`RFP1`, the PC opening our NAT) and everything else dropped.
#[derive(Default)]
pub struct PhoneFilter {
    tried: Mutex<HashSet<SocketAddr>>,
    stun: Mutex<HashMap<[u8; 12], StunAsked>>,
    /// Woken when a STUN answer arrives.
    pub stun_answered: Notify,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl PhoneFilter {
    /// The PC addresses QUIC may hear from, replacing any earlier set.
    pub fn set_tried(&self, addrs: &[SocketAddr]) {
        let mut tried = lock(&self.tried);
        tried.clear();
        tried.extend(addrs.iter().copied().map(canonical));
    }

    /// The PC addresses of the last attempt.
    pub fn tried(&self) -> Vec<SocketAddr> {
        lock(&self.tried).iter().copied().collect()
    }

    /// Whether QUIC may hear from `addr`.
    pub fn is_tried(&self, addr: SocketAddr) -> bool {
        lock(&self.tried).contains(&canonical(addr))
    }

    /// Expect an answer to `txid` from `server`.
    pub fn expect_stun(&self, txid: [u8; 12], server: SocketAddr) {
        lock(&self.stun).insert(txid, (canonical(server), None));
    }

    /// Forget every STUN transaction and return the addresses learnt.
    pub fn take_stun(&self) -> Vec<SocketAddr> {
        let mut map = lock(&self.stun);
        let found = map.values().filter_map(|(_, a)| *a).collect();
        map.clear();
        found
    }

    /// How many STUN transactions are still unanswered.
    pub fn stun_pending(&self) -> usize {
        lock(&self.stun)
            .values()
            .filter(|(_, a)| a.is_none())
            .count()
    }

    fn on_stun(&self, from: SocketAddr, datagram: &[u8]) {
        let Some(id) = stun::txid(datagram) else {
            return;
        };
        let mut map = lock(&self.stun);
        let Some(entry) = map.get_mut(&id) else {
            return;
        };
        if entry.0 != canonical(from) || entry.1.is_some() {
            return;
        }
        if let Some(mapped) = stun::mapped_address(datagram, &id) {
            entry.1 = Some(canonical(mapped));
            drop(map);
            self.stun_answered.notify_waiters();
        }
    }
}

impl Filter for PhoneFilter {
    fn admit(&self, from: SocketAddr, datagram: &[u8]) -> bool {
        match classify(datagram) {
            PacketKind::Stun => {
                self.on_stun(from, datagram);
                false
            }
            PacketKind::Knock => false,
            PacketKind::Quic => self.is_tried(from),
        }
    }
}

/// A UDP socket bound to every interface on a random port: dual-stack
/// `[::]:0` where the phone has IPv6, else `0.0.0.0:0`.
pub fn bind_any() -> io::Result<UdpSocket> {
    let dual = || -> io::Result<UdpSocket> {
        let s = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
        s.set_only_v6(false)?;
        s.bind(&SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0).into())?;
        Ok(s.into())
    };
    dual().or_else(|_| UdpSocket::bind("0.0.0.0:0"))
}

/// The socket QUIC runs on, filtered.
pub struct FilteredSocket<F: Filter> {
    inner: Arc<dyn AsyncUdpSocket>,
    filter: Arc<F>,
    ipv6: bool,
}

impl<F: Filter> fmt::Debug for FilteredSocket<F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("FilteredSocket")
    }
}

impl<F: Filter> FilteredSocket<F> {
    /// Wrap `socket` (made non-blocking by the runtime). Call inside the runtime.
    pub fn new(socket: UdpSocket, filter: Arc<F>, runtime: &dyn Runtime) -> io::Result<Arc<Self>> {
        let ipv6 = socket.local_addr()?.is_ipv6();
        let inner = runtime.wrap_udp_socket(socket)?;
        Ok(Arc::new(FilteredSocket {
            inner,
            filter,
            ipv6,
        }))
    }

    /// The destination as this socket must name it (IPv4 as IPv4-mapped on
    /// a dual-stack socket); `None` for IPv6 on an IPv4-only socket.
    pub fn destination(&self, to: SocketAddr) -> Option<SocketAddr> {
        match (to, self.ipv6) {
            (SocketAddr::V4(v4), true) => Some(SocketAddr::V6(SocketAddrV6::new(
                v4.ip().to_ipv6_mapped(),
                v4.port(),
                0,
                0,
            ))),
            (SocketAddr::V6(_), false) => None,
            (other, _) => Some(other),
        }
    }

    /// Send one datagram outside QUIC (a STUN request, a knock). Best effort:
    /// a full send buffer drops it, as UDP would.
    pub fn send_raw(&self, to: SocketAddr, contents: &[u8]) {
        let Some(destination) = self.destination(to) else {
            return;
        };
        let _ = self.inner.try_send(&Transmit {
            destination,
            ecn: None,
            contents,
            segment_size: None,
            src_ip: None,
        });
    }
}

impl<F: Filter> AsyncUdpSocket for FilteredSocket<F> {
    fn create_io_poller(self: Arc<Self>) -> Pin<Box<dyn UdpPoller>> {
        self.inner.clone().create_io_poller()
    }

    fn try_send(&self, transmit: &Transmit) -> io::Result<()> {
        self.inner.try_send(transmit)
    }

    fn poll_recv(
        &self,
        cx: &mut Context,
        bufs: &mut [IoSliceMut<'_>],
        meta: &mut [RecvMeta],
    ) -> Poll<io::Result<usize>> {
        // One datagram (or one GRO batch, all from one sender) at a time, so a
        // dropped one never has to be moved out of the caller's buffers.
        let (Some(buf), Some(m)) = (bufs.first_mut(), meta.first_mut()) else {
            return Poll::Ready(Ok(0));
        };
        loop {
            match self
                .inner
                .poll_recv(cx, std::slice::from_mut(buf), std::slice::from_mut(m))
            {
                Poll::Ready(Ok(0)) => return Poll::Ready(Ok(0)),
                Poll::Ready(Ok(_)) => {
                    let first = m.len.min(m.stride.max(1)).min(buf.len());
                    if self.filter.admit(m.addr, &buf[..first]) {
                        return Poll::Ready(Ok(1));
                    }
                }
                other => return other,
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    fn max_transmit_segments(&self) -> usize {
        self.inner.max_transmit_segments()
    }

    fn max_receive_segments(&self) -> usize {
        self.inner.max_receive_segments()
    }

    fn may_fragment(&self) -> bool {
        self.inner.may_fragment()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datagrams_from_addresses_not_tried_are_ignored() {
        let f = PhoneFilter::default();
        let quic = [0xc0u8; 64];
        let pc: SocketAddr = "203.0.113.5:47102".parse().unwrap();
        assert!(!f.admit(pc, &quic), "nothing is admitted before an attempt");
        f.set_tried(&[pc]);
        assert!(f.admit(pc, &quic));
        assert!(
            f.admit("[::ffff:203.0.113.5]:47102".parse().unwrap(), &quic),
            "the dual-stack form is the same address"
        );
        assert!(
            !f.admit("203.0.113.5:47103".parse().unwrap(), &quic),
            "another port"
        );
        assert!(
            !f.admit("198.51.100.7:47102".parse().unwrap(), &quic),
            "another host"
        );
    }

    #[test]
    fn knocks_and_unasked_stun_never_reach_quic() {
        let f = PhoneFilter::default();
        let pc: SocketAddr = "203.0.113.5:47102".parse().unwrap();
        f.set_tried(&[pc]);
        let mut knock = [0u8; 44];
        knock[..4].copy_from_slice(b"RFP1");
        assert!(!f.admit(pc, &knock));
        let stun_req = stun::request([1; 12]);
        assert!(!f.admit(pc, &stun_req));
        assert_eq!(f.take_stun(), Vec::<SocketAddr>::new());
    }

    #[test]
    fn stun_answer_counts_only_from_the_server_asked() {
        let f = PhoneFilter::default();
        let server: SocketAddr = "192.0.2.10:3478".parse().unwrap();
        let txid = [9u8; 12];
        f.expect_stun(txid, server);
        // A success response with XOR-MAPPED-ADDRESS 192.0.2.1:32853.
        let mut answer = vec![0x01, 0x01, 0x00, 0x0c, 0x21, 0x12, 0xa4, 0x42];
        answer.extend_from_slice(&txid);
        answer.extend_from_slice(&[
            0x00, 0x20, 0x00, 0x08, 0x00, 0x01, 0xa1, 0x47, 0xe1, 0x12, 0xa6, 0x43,
        ]);
        assert!(!f.admit("192.0.2.11:3478".parse().unwrap(), &answer));
        assert_eq!(
            f.stun_pending(),
            1,
            "an answer from another address is ignored"
        );
        assert!(!f.admit(server, &answer));
        assert_eq!(f.stun_pending(), 0);
        assert_eq!(
            f.take_stun(),
            vec!["192.0.2.1:32853".parse::<SocketAddr>().unwrap()]
        );
    }
}
