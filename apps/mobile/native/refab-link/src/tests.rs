//! The link against an in-process fake PC on loopback: a quinn server
//! behind a knock gate (QUIC only from a source address that sent a valid
//! `RFK1` knock), raw-key TLS, and the in-memory rendezvous in place of the
//! DHT. Bytes written to the local port come back through a QUIC stream.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use quinn::{Endpoint, EndpointConfig, TokioRuntime};
use refab_remote_link::{
    Derived, Direction, LinkSecret, PacketKind, PcRecord, ReplayWindow, classify, hour,
    knock_record_seed, open_knock_with, pc_record_seed, seal_pc, slot, verify_knock,
};
use tokio::runtime::Runtime;

use super::*;

fn any_address(_: IpAddr) -> bool {
    true
}

fn options(rendezvous: Arc<dyn Rendezvous>) -> Options {
    Options {
        accept_address: any_address,
        stun_wait: Duration::from_millis(200),
        lookup_wait: Duration::from_secs(2),
        attempt_for: Duration::from_secs(5),
        ..Options::new(rendezvous)
    }
}

/// The fake PC's gate, as remote-link.md "Stealth" says: QUIC only from a
/// source address that sent a valid knock in the last 60 s.
struct PcGate {
    derived: Derived,
    replay: Mutex<ReplayWindow>,
    allowed: Mutex<HashMap<SocketAddr, Instant>>,
    knocks: AtomicUsize,
    dropped_quic: AtomicUsize,
}

impl Filter for PcGate {
    fn admit(&self, from: SocketAddr, datagram: &[u8]) -> bool {
        let from = canonical(from);
        match classify(datagram) {
            PacketKind::Knock => {
                let now = unix_now();
                if let Ok(nonce) = verify_knock(&self.derived, Direction::PhoneToPc, datagram, now)
                    && self.replay.lock().unwrap().check(nonce, now)
                {
                    self.knocks.fetch_add(1, Ordering::SeqCst);
                    self.allowed.lock().unwrap().insert(from, Instant::now());
                }
                false
            }
            PacketKind::Stun => false,
            PacketKind::Quic => {
                let ok = self
                    .allowed
                    .lock()
                    .unwrap()
                    .get(&from)
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(60));
                if !ok {
                    self.dropped_quic.fetch_add(1, Ordering::SeqCst);
                }
                ok
            }
        }
    }
}

struct FakePc {
    _rt: Runtime,
    gate: Arc<PcGate>,
    connections: Arc<AtomicUsize>,
    streams: Arc<AtomicUsize>,
}

/// A PC on 127.0.0.1 that echoes every stream, its record published.
fn fake_pc(
    pc: &LinkKey,
    phone_public: [u8; 32],
    secret: &LinkSecret,
    rendezvous: &MemoryRendezvous,
) -> FakePc {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let derived = secret.derive();
    let gate = Arc::new(PcGate {
        derived: secret.derive(),
        replay: Mutex::new(ReplayWindow::default()),
        allowed: Mutex::new(HashMap::new()),
        knocks: AtomicUsize::new(0),
        dropped_quic: AtomicUsize::new(0),
    });
    let connections = Arc::new(AtomicUsize::new(0));
    let streams = Arc::new(AtomicUsize::new(0));
    let tls = server_config(pc, &[phone_public]).unwrap();
    let addr = rt.block_on(async {
        let socket = FilteredSocket::new(
            std::net::UdpSocket::bind("127.0.0.1:0").unwrap(),
            gate.clone(),
            &TokioRuntime,
        )
        .unwrap();
        let crypto = quinn::crypto::rustls::QuicServerConfig::try_from(tls).unwrap();
        let config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
        let endpoint = Endpoint::new_with_abstract_socket(
            EndpointConfig::default(),
            Some(config),
            socket,
            Arc::new(TokioRuntime),
        )
        .unwrap();
        let addr = endpoint.local_addr().unwrap();
        let count = connections.clone();
        let opened = streams.clone();
        tokio::spawn(async move {
            while let Some(incoming) = endpoint.accept().await {
                let count = count.clone();
                let opened = opened.clone();
                tokio::spawn(async move {
                    let Ok(conn) = incoming.await else { return };
                    count.fetch_add(1, Ordering::SeqCst);
                    while let Ok((mut send, mut recv)) = conn.accept_bi().await {
                        opened.fetch_add(1, Ordering::SeqCst);
                        tokio::spawn(async move {
                            let _ = tokio::io::copy(&mut recv, &mut send).await;
                            let _ = send.finish();
                        });
                    }
                });
            }
        });
        addr
    });
    let now = unix_now();
    let record = PcRecord {
        addrs: vec![addr],
        at: now,
    };
    rendezvous.put(
        pc_record_seed(secret, hour(now)),
        seal_pc(&derived, &record, [3; 12]),
    );
    FakePc {
        _rt: rt,
        gate,
        connections,
        streams,
    }
}

struct Pair {
    pc: FakePc,
    link: Link,
    rendezvous: Arc<MemoryRendezvous>,
    secret: LinkSecret,
}

fn pair(pc_key_for_phone: Option<[u8; 32]>, publish: bool) -> Pair {
    let pc_key = LinkKey::generate();
    let phone_key = LinkKey::generate();
    let secret = LinkSecret::new(random_bytes());
    let rendezvous = Arc::new(MemoryRendezvous::default());
    let shared_rz = Arc::new(MemoryRendezvous::default());
    let pc = fake_pc(
        &pc_key,
        phone_key.public(),
        &secret,
        if publish { &rendezvous } else { &shared_rz },
    );
    let config = LinkConfig {
        pc_link_key: pc_key_for_phone.unwrap_or_else(|| pc_key.public()),
        phone_key,
        secret: secret.clone(),
        stun_servers: Vec::new(),
    };
    let link = Link::start(config, options(rendezvous.clone())).unwrap();
    Pair {
        pc,
        link,
        rendezvous,
        secret,
    }
}

/// Send the link token and `payload` to the link's local port, half-close,
/// read everything back.
fn round_trip(link: &Link, payload: &[u8]) -> Vec<u8> {
    let mut first = link.token().bytes().to_vec();
    first.extend_from_slice(payload);
    raw_round_trip(link.port(), &first, Duration::ZERO)
}

/// Write `first`, wait `pause`, half-close, read everything back. The link
/// may already have closed a refused connection, so writing can fail.
fn raw_round_trip(port: u16, first: &[u8], pause: Duration) -> Vec<u8> {
    let mut tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let _ = tcp.write_all(first);
    std::thread::sleep(pause);
    let _ = tcp.shutdown(std::net::Shutdown::Write);
    let mut back = Vec::new();
    let _ = tcp.read_to_end(&mut back);
    back
}

fn settled(s: LinkState) -> bool {
    matches!(s, LinkState::Connected(_) | LinkState::Unreachable)
}

#[test]
fn link_streams_bytes_through_the_local_port() {
    let p = pair(None, true);
    let request = b"GET /healthz HTTP/1.1\r\nHost: refab\r\n\r\n".repeat(200);
    assert_eq!(round_trip(&p.link, &request), request);
    assert_eq!(p.link.status(), LinkState::Connected(PathKind::Ipv4));
    // A second local connection is a second stream on the same QUIC connection.
    assert_eq!(round_trip(&p.link, b"again"), b"again");
    assert_eq!(p.pc.connections.load(Ordering::SeqCst), 1);
}

#[test]
fn link_knocks_before_its_first_quic_packet() {
    let p = pair(None, true);
    assert!(matches!(
        p.link.wait_for(Duration::from_secs(10), settled),
        LinkState::Connected(_)
    ));
    assert!(p.pc.gate.knocks.load(Ordering::SeqCst) >= 1);
    assert_eq!(
        p.pc.gate.dropped_quic.load(Ordering::SeqCst),
        0,
        "no QUIC packet arrived before a knock"
    );
}

#[test]
fn link_publishes_a_knock_record_the_pc_can_open() {
    let p = pair(None, true);
    assert!(matches!(
        p.link.wait_for(Duration::from_secs(10), settled),
        LinkState::Connected(_)
    ));
    let now = unix_now();
    let derived = p.secret.derive();
    let found = [slot(now), slot(now) - 1]
        .into_iter()
        .find_map(|m| p.rendezvous.get(&knock_record_seed(&p.secret, m)))
        .expect("a knock record was published");
    let knock = open_knock_with(&derived, &found, now, any_address).unwrap();
    assert!(knock.at.abs_diff(now) <= 5);
}

#[test]
fn link_refuses_a_pc_with_another_key() {
    let p = pair(Some(LinkKey::generate().public()), true);
    assert_eq!(
        p.link.wait_for(Duration::from_secs(10), settled),
        LinkState::Unreachable
    );
    assert_eq!(p.pc.connections.load(Ordering::SeqCst), 0);
    assert_eq!(
        round_trip(&p.link, b"secret request"),
        b"",
        "nothing goes out without the PC's key"
    );
}

#[test]
fn link_without_a_pc_record_is_unreachable() {
    let p = pair(None, false);
    assert_eq!(
        p.link.wait_for(Duration::from_secs(10), settled),
        LinkState::Unreachable
    );
    assert_eq!(
        p.pc.gate.knocks.load(Ordering::SeqCst),
        0,
        "no knock goes anywhere without a record"
    );
}

#[test]
fn link_keeps_its_connection_across_a_network_change() {
    let p = pair(None, true);
    assert_eq!(round_trip(&p.link, b"before"), b"before");
    p.link.network_changed();
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(round_trip(&p.link, b"after"), b"after");
    assert_eq!(
        p.pc.connections.load(Ordering::SeqCst),
        1,
        "the connection migrated, not reconnected"
    );
    assert!(
        p.pc.gate.knocks.load(Ordering::SeqCst) >= 2,
        "the new socket knocked"
    );
}

/// Waits until the link is connected, so a refused connection is refused by
/// the token gate and not by a missing PC.
fn connected(p: &Pair) {
    assert_eq!(round_trip(&p.link, b"warm"), b"warm");
}

#[test]
fn link_carries_a_connection_that_sends_the_token() {
    let p = pair(None, true);
    connected(&p);
    let before = p.pc.streams.load(Ordering::SeqCst);
    let mut first = p.link.token().bytes().to_vec();
    first.extend_from_slice(b"hello");
    assert_eq!(
        raw_round_trip(p.link.port(), &first, Duration::from_millis(300)),
        b"hello"
    );
    assert_eq!(p.pc.streams.load(Ordering::SeqCst), before + 1);
}

#[test]
fn link_ignores_a_connection_without_the_token() {
    let p = pair(None, true);
    connected(&p);
    let before = p.pc.streams.load(Ordering::SeqCst);
    let request = b"GET /healthz HTTP/1.1\r\nHost: refab\r\n\r\n";
    assert!(raw_round_trip(p.link.port(), request, Duration::ZERO).is_empty());
    // Fewer than 32 bytes, then the end: nothing either.
    assert!(raw_round_trip(p.link.port(), b"short", Duration::ZERO).is_empty());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(p.pc.streams.load(Ordering::SeqCst), before);
}

#[test]
fn link_ignores_a_connection_with_a_wrong_token() {
    let p = pair(None, true);
    connected(&p);
    let before = p.pc.streams.load(Ordering::SeqCst);
    let mut wrong = *p.link.token().bytes();
    wrong[31] ^= 1;
    let mut first = wrong.to_vec();
    first.extend_from_slice(b"payload");
    assert!(raw_round_trip(p.link.port(), &first, Duration::ZERO).is_empty());
    // Another start's token is wrong too.
    let other = LinkToken::generate();
    let mut first = other.bytes().to_vec();
    first.extend_from_slice(b"payload");
    assert!(raw_round_trip(p.link.port(), &first, Duration::ZERO).is_empty());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(p.pc.streams.load(Ordering::SeqCst), before);
}

#[test]
fn link_closes_a_connection_that_is_too_slow_with_the_token() {
    let p = pair(None, true);
    connected(&p);
    let before = p.pc.streams.load(Ordering::SeqCst);
    let token = p.link.token().bytes();
    let mut tcp = TcpStream::connect(("127.0.0.1", p.link.port())).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    tcp.write_all(&token[..16]).unwrap();
    std::thread::sleep(TOKEN_WAIT + Duration::from_millis(500));
    // The rest of the token, late: the link has closed the connection.
    let _ = tcp.write_all(&token[16..]);
    let _ = tcp.write_all(b"late");
    let _ = tcp.shutdown(std::net::Shutdown::Write);
    let mut back = Vec::new();
    let _ = tcp.read_to_end(&mut back);
    assert!(back.is_empty());
    assert_eq!(p.pc.streams.load(Ordering::SeqCst), before);
}

#[test]
fn link_accepts_at_most_16_connections_at_once() {
    let p = pair(None, true);
    connected(&p);
    // 16 connections that hold their slot: each sends the token and stays
    // open (one still waiting for the token would give its slot back after
    // TOKEN_WAIT, which a slow machine can reach before the 17th arrives).
    let held: Vec<TcpStream> = (0..MAX_LOCAL_CONNECTIONS)
        .map(|_| {
            let mut tcp = TcpStream::connect(("127.0.0.1", p.link.port())).unwrap();
            tcp.write_all(p.link.token().bytes()).unwrap();
            tcp
        })
        .collect();
    // Each holds its slot once its bytes come back through the link (a fixed
    // pause is not enough on a slow machine: the 17th could arrive while
    // one of the 16 is still being accepted).
    for mut tcp in &held {
        tcp.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        tcp.write_all(b"held").unwrap();
        let mut back = [0u8; 4];
        tcp.read_exact(&mut back).unwrap();
        assert_eq!(&back, b"held");
    }
    // The 17th is closed at once, even with the token.
    assert!(round_trip(&p.link, b"one too many").is_empty());
    drop(held);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(round_trip(&p.link, b"room again"), b"room again");
}

#[test]
fn link_token_never_in_debug_output() {
    let p = pair(None, true);
    let text = format!("{:?} {:?}", p.link, p.link.token());
    let hex: String = p
        .link
        .token()
        .bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert!(!text.contains(&hex[..8]), "{text}");
}

#[test]
fn link_stop_closes_the_local_port() {
    let p = pair(None, true);
    let port = p.link.port();
    assert_eq!(round_trip(&p.link, b"x"), b"x");
    p.link.stop();
    std::thread::sleep(Duration::from_millis(100));
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
}

#[test]
fn link_secrets_never_in_debug_output() {
    let key = LinkKey::from_seed([0xab; 32]);
    let config = LinkConfig {
        pc_link_key: [1; 32],
        phone_key: key.clone(),
        secret: LinkSecret::new([0xcd; 32]),
        stun_servers: vec![],
    };
    let text = format!("{config:?} {key:?}");
    assert!(
        !text.contains("ab")
            && !text.contains("171")
            && !text.contains("cd")
            && !text.contains("205"),
        "{text}"
    );
}

#[test]
fn link_key_wraps_match_rfc8410() {
    // RFC 8410 §10.3: the example private key and its public key.
    let seed: [u8; 32] = refab_remote_link::from_hex(
        "d4ee72dbf913584ad5b6d8f1f769f8ad3afe7c28cbf1d4fbe097a88f44755842",
    )
    .unwrap();
    let key = LinkKey::from_seed(seed);
    assert_eq!(
        refab_remote_link::to_hex(&key.public()),
        "19bf44096984cdfe8541bac167dc3b96c85086aa30b6b6cb0c5c38ad703166e1"
    );
    assert_eq!(
        refab_remote_link::to_hex(&spki(&key.public())),
        "302a300506032b657003210019bf44096984cdfe8541bac167dc3b96c85086aa30b6b6cb0c5c38ad703166e1"
    );
    assert_eq!(
        refab_remote_link::to_hex(&key.pkcs8()),
        "302e020100300506032b657004220420d4ee72dbf913584ad5b6d8f1f769f8ad3afe7c28cbf1d4fbe097a88f44755842"
    );
}

#[test]
fn link_state_json() {
    assert_eq!(
        LinkState::Connected(PathKind::Ipv6).to_json(),
        r#"{"state":"connected","path":"ipv6"}"#
    );
    assert_eq!(
        LinkState::Unreachable.to_json(),
        r#"{"state":"unreachable"}"#
    );
}
