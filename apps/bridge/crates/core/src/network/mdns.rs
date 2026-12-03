//! One-shot mDNS queries (RFC 6762 §5.1; ADR-0045; bridge-hub protocol,
//! "Network printers (M2)").
//!
//! The bridge never listens: a query goes out from a UDP socket bound to an
//! ephemeral port (never 5353) on one private interface address, and only
//! the unicast answers responders send back to that port (§6.7) are read,
//! for the scan's window, after which the socket is closed. The socket
//! joins no multicast group, so no query from anyone else ever reaches it,
//! and nothing is ever sent but the bridge's own questions: it never
//! answers and never advertises. Every record is a hint: a service found
//! here is reported only after the driver's read-only identification.
//!
//! Brand-free: the service types come from [`crate::drivers`].

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::time::Duration;

use tokio::net::UdpSocket;

/// The mDNS port. The bridge never binds it.
pub const MDNS_PORT: u16 = 5353;
/// The IPv4 mDNS group the questions are sent to.
pub const MDNS_GROUP_V4: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
/// The longest a scan's socket stays open.
pub const SCAN_WINDOW: Duration = Duration::from_millis(2500);

const TYPE_A: u16 = 1;
const TYPE_PTR: u16 = 12;
const TYPE_TXT: u16 = 16;
const TYPE_AAAA: u16 = 28;
const TYPE_SRV: u16 = 33;
const CLASS_IN: u16 = 1;
/// "Unicast response requested" (§5.4), on the class of a question.
const CLASS_QU: u16 = 0x8000;
const MAX_PACKET: usize = 9000;

/// One service instance an answer named.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceInstance {
    /// The service type asked for, e.g. `_example._tcp.local`.
    pub service: String,
    /// The instance's label (the part before the service type).
    pub instance: String,
    /// The SRV target, when one came.
    pub target: Option<String>,
    /// The SRV port; `None` until an SRV record came.
    pub port: Option<u16>,
    /// The addresses of the target (A/AAAA), and the answer's own source.
    pub addrs: Vec<IpAddr>,
}

/// A DNS query asking `names` for `qtype`, with the QU bit set.
pub fn query(names: &[(String, u16)]) -> Vec<u8> {
    let mut out = vec![0u8; 12];
    out[4..6].copy_from_slice(&(names.len() as u16).to_be_bytes());
    for (name, qtype) in names {
        write_name(&mut out, name);
        out.extend_from_slice(&qtype.to_be_bytes());
        out.extend_from_slice(&(CLASS_IN | CLASS_QU).to_be_bytes());
    }
    out
}

fn write_name(out: &mut Vec<u8>, name: &str) {
    for label in name.trim_end_matches('.').split('.') {
        let bytes = &label.as_bytes()[..label.len().min(63)];
        out.push(bytes.len() as u8);
        out.extend_from_slice(bytes);
    }
    out.push(0);
}

/// Whether a packet is a DNS query (QR bit clear).
pub fn is_query(packet: &[u8]) -> bool {
    packet.len() >= 12 && packet[2] & 0x80 == 0
}

/// A resource record of an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Record {
    /// `name` points to `target` (service type → instance).
    Ptr { name: String, target: String },
    /// `name` (an instance) is served by `target` on `port`.
    Srv {
        name: String,
        target: String,
        port: u16,
    },
    /// An address of `name`.
    Addr { name: String, ip: IpAddr },
    /// Anything else (TXT included: hints only, never read).
    Other,
}

fn read_name(packet: &[u8], mut pos: usize) -> Option<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    let mut end = None;
    let mut jumps = 0;
    loop {
        let len = *packet.get(pos)? as usize;
        if len == 0 {
            pos += 1;
            break;
        }
        if len & 0xc0 == 0xc0 {
            let ptr = ((len & 0x3f) << 8) | *packet.get(pos + 1)? as usize;
            if end.is_none() {
                end = Some(pos + 2);
            }
            jumps += 1;
            if jumps > 16 || ptr >= packet.len() {
                return None;
            }
            pos = ptr;
            continue;
        }
        if len > 63 {
            return None;
        }
        let label = packet.get(pos + 1..pos + 1 + len)?;
        labels.push(String::from_utf8_lossy(label).into_owned());
        pos += 1 + len;
        if labels.len() > 64 {
            return None;
        }
    }
    Some((labels.join(".").to_ascii_lowercase(), end.unwrap_or(pos)))
}

fn u16_at(packet: &[u8], pos: usize) -> Option<u16> {
    Some(u16::from_be_bytes([
        *packet.get(pos)?,
        *packet.get(pos + 1)?,
    ]))
}

/// The records of a DNS response (answers, authority and additional
/// sections). `None` for a query or a packet that does not parse.
pub fn parse_response(packet: &[u8]) -> Option<Vec<Record>> {
    if packet.len() < 12 || is_query(packet) {
        return None;
    }
    let qd = u16_at(packet, 4)? as usize;
    let rr =
        u16_at(packet, 6)? as usize + u16_at(packet, 8)? as usize + u16_at(packet, 10)? as usize;
    let mut pos = 12;
    for _ in 0..qd {
        let (_, next) = read_name(packet, pos)?;
        pos = next + 4;
    }
    let mut out = Vec::new();
    for _ in 0..rr {
        let (name, next) = read_name(packet, pos)?;
        let rtype = u16_at(packet, next)?;
        let rdlen = u16_at(packet, next + 8)? as usize;
        let rdata = next + 10;
        let rd = packet.get(rdata..rdata + rdlen)?;
        let record = match rtype {
            TYPE_PTR => Record::Ptr {
                name,
                target: read_name(packet, rdata)?.0,
            },
            TYPE_SRV if rdlen >= 7 => Record::Srv {
                name,
                port: u16::from_be_bytes([rd[4], rd[5]]),
                target: read_name(packet, rdata + 6)?.0,
            },
            TYPE_A if rdlen == 4 => Record::Addr {
                name,
                ip: IpAddr::V4(Ipv4Addr::new(rd[0], rd[1], rd[2], rd[3])),
            },
            TYPE_AAAA if rdlen == 16 => {
                let mut b = [0u8; 16];
                b.copy_from_slice(rd);
                Record::Addr {
                    name,
                    ip: IpAddr::from(b),
                }
            }
            TYPE_TXT => Record::Other,
            _ => Record::Other,
        };
        out.push(record);
        pos = rdata + rdlen;
    }
    Some(out)
}

/// What one scan learned, per (service, instance).
#[derive(Default)]
struct Found {
    instances: BTreeMap<(String, String), ServiceInstance>,
    addrs: BTreeMap<String, BTreeSet<IpAddr>>,
}

impl Found {
    fn absorb(&mut self, services: &[String], records: Vec<Record>, from: IpAddr) {
        // PTRs first, so SRVs in the same packet find their instance.
        let mut rest = Vec::new();
        for r in records {
            match r {
                Record::Ptr { name, target } if services.contains(&name) => {
                    let Some(instance) =
                        target.strip_suffix(&format!(".{name}")).map(str::to_owned)
                    else {
                        continue;
                    };
                    self.instances
                        .entry((name.clone(), target.clone()))
                        .or_insert_with(|| ServiceInstance {
                            service: name,
                            instance,
                            target: None,
                            port: None,
                            addrs: Vec::new(),
                        })
                        .addrs
                        .push(from);
                }
                other => rest.push(other),
            }
        }
        for r in rest {
            match r {
                Record::Srv { name, target, port } => {
                    for ((_, full), inst) in self.instances.iter_mut() {
                        if *full == name {
                            inst.target = Some(target.clone());
                            inst.port = Some(port);
                        }
                    }
                }
                Record::Addr { name, ip } => {
                    self.addrs.entry(name).or_default().insert(ip);
                }
                _ => {}
            }
        }
    }

    /// Instances still missing their SRV record.
    fn missing_srv(&self) -> Vec<(String, u16)> {
        self.instances
            .iter()
            .filter(|(_, i)| i.port.is_none())
            .map(|((_, full), _)| (full.clone(), TYPE_SRV))
            .collect()
    }

    fn finish(self) -> Vec<ServiceInstance> {
        let addrs = self.addrs;
        self.instances
            .into_values()
            .map(|mut inst| {
                let mut all: Vec<IpAddr> = inst
                    .target
                    .as_ref()
                    .and_then(|t| addrs.get(t))
                    .map(|s| s.iter().copied().collect())
                    .unwrap_or_default();
                for a in inst.addrs.drain(..) {
                    if !all.contains(&a) {
                        all.push(a);
                    }
                }
                inst.addrs = all;
                inst
            })
            .collect()
    }
}

/// A UDP socket on `bind`'s address and an ephemeral port, never 5353,
/// that sends multicast out of that interface. Joins no group.
pub fn ephemeral_socket(bind: Ipv4Addr) -> io::Result<UdpSocket> {
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )?;
    socket.set_nonblocking(true)?;
    // Port 0: the system picks an ephemeral port. No SO_REUSEADDR, so no
    // other socket's traffic is shared with this one.
    socket.bind(&SocketAddr::V4(SocketAddrV4::new(bind, 0)).into())?;
    if !bind.is_loopback() && !bind.is_unspecified() {
        socket.set_multicast_if_v4(&bind)?;
    }
    socket.set_multicast_ttl_v4(255)?;
    let socket = UdpSocket::from_std(socket.into())?;
    if socket.local_addr()?.port() == MDNS_PORT {
        return Err(io::Error::other("the system gave port 5353; refused"));
    }
    Ok(socket)
}

/// Sends one query for `services` (PTR) from `socket` to `dest`, reads the
/// unicast answers for `window`, asks once more for any SRV record that
/// did not come, then drops the socket (closing it). `dest` is the mDNS
/// group on port 5353 in production; tests point it at a fake responder.
pub async fn one_shot(
    socket: UdpSocket,
    dest: SocketAddr,
    services: &[String],
    window: Duration,
) -> io::Result<Vec<ServiceInstance>> {
    let services: Vec<String> = services.iter().map(|s| s.to_ascii_lowercase()).collect();
    let questions: Vec<(String, u16)> = services.iter().map(|s| (s.clone(), TYPE_PTR)).collect();
    socket.send_to(&query(&questions), dest).await?;
    let mut found = Found::default();
    let mut asked_srv: BTreeSet<String> = BTreeSet::new();
    let deadline = tokio::time::Instant::now() + window;
    let mut buf = vec![0u8; MAX_PACKET];
    loop {
        let received = tokio::time::timeout_at(deadline, socket.recv_from(&mut buf)).await;
        let Ok(received) = received else { break };
        let (n, from) = match received {
            Ok(r) => r,
            // A previous send's ICMP error on some systems: keep reading.
            Err(_) => continue,
        };
        // Answers only; a query (never expected: no group is joined) is
        // ignored and never answered.
        let Some(records) = parse_response(&buf[..n]) else {
            continue;
        };
        found.absorb(&services, records, from.ip());
        let missing: Vec<(String, u16)> = found
            .missing_srv()
            .into_iter()
            .filter(|(name, _)| asked_srv.insert(name.clone()))
            .collect();
        if !missing.is_empty() {
            let _ = socket.send_to(&query(&missing), dest).await;
        }
    }
    drop(socket);
    Ok(found.finish())
}

/// Answers for tests (here and in the bridge core's tests).
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    fn answer(records: &[(&str, u16, Vec<u8>)]) -> Vec<u8> {
        let mut out = vec![0, 0, 0x84, 0, 0, 0, 0, records.len() as u8, 0, 0, 0, 0];
        for (name, rtype, rdata) in records {
            write_name(&mut out, name);
            out.extend_from_slice(&rtype.to_be_bytes());
            out.extend_from_slice(&1u16.to_be_bytes());
            out.extend_from_slice(&10u32.to_be_bytes());
            out.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
            out.extend_from_slice(rdata);
        }
        out
    }

    fn name(n: &str) -> Vec<u8> {
        let mut v = Vec::new();
        write_name(&mut v, n);
        v
    }

    pub(crate) fn srv(port: u16, target: &str) -> Vec<u8> {
        let mut v = vec![0, 0, 0, 0];
        v.extend_from_slice(&port.to_be_bytes());
        v.extend_from_slice(&name(target));
        v
    }

    /// A full answer for one instance of `service` at `ip:port`.
    pub(crate) fn full_answer(service: &str, instance: &str, ip: [u8; 4], port: u16) -> Vec<u8> {
        let full = format!("{instance}.{service}");
        answer(&[
            (service, TYPE_PTR, name(&full)),
            (&full, TYPE_SRV, srv(port, "printer.local")),
            ("printer.local", TYPE_A, ip.to_vec()),
            (&full, TYPE_TXT, b"\x07path=/x".to_vec()),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    #[test]
    fn query_asks_ptr_with_unicast_bit() {
        let q = query(&[("_x._tcp.local".into(), TYPE_PTR)]);
        assert!(is_query(&q));
        assert_eq!(&q[4..6], &[0, 1]);
        assert_eq!(&q[q.len() - 4..], &[0, 12, 0x80, 1]);
    }

    #[test]
    fn parses_and_assembles_an_answer() {
        let records = parse_response(&full_answer(
            "_x._tcp.local",
            "Voron",
            [192, 168, 1, 7],
            7125,
        ))
        .unwrap();
        let mut found = Found::default();
        found.absorb(
            &["_x._tcp.local".into()],
            records,
            "192.168.1.7".parse().unwrap(),
        );
        let all = found.finish();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].instance, "voron");
        assert_eq!(all[0].port, Some(7125));
        assert_eq!(all[0].addrs, vec!["192.168.1.7".parse::<IpAddr>().unwrap()]);
    }

    #[test]
    fn other_services_and_bad_packets_are_ignored() {
        let records = parse_response(&full_answer(
            "_http._tcp.local",
            "Router",
            [10, 0, 0, 1],
            80,
        ))
        .unwrap();
        let mut found = Found::default();
        found.absorb(
            &["_x._tcp.local".into()],
            records,
            "10.0.0.1".parse().unwrap(),
        );
        assert!(found.finish().is_empty());
        assert!(parse_response(&[0xff; 5]).is_none());
        // A pointer loop does not hang.
        let mut looped = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
        looped.extend_from_slice(&[0xc0, 12]);
        assert!(parse_response(&looped).is_none());
        // A query is never read as an answer.
        assert!(parse_response(&query(&[("a.local".into(), TYPE_A)])).is_none());
    }
}
