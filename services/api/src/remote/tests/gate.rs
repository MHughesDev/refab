//! The knock gate, with a hand-turned clock: QUIC dropped before a knock,
//! allowed for 60 s after and only from that address, replay dropped, the
//! rate limits, nothing kept before the MAC checks, and the handshake
//! limits.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use refab_remote_link::{Direction, LinkSecret, encode_knock, slot};

use crate::remote::gate::{
    ALLOW_MS, BAN_MS, Gate, GatePhone, GateSizes, MAX_HANDSHAKES_PER_S, MAX_KNOCKS_PER_S,
};

const T0_MS: u64 = 1_790_000_000_000;

struct Clock(Arc<AtomicU64>);

impl Clock {
    fn advance(&self, ms: u64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
    fn s(&self) -> u64 {
        self.0.load(Ordering::SeqCst) / 1000
    }
}

fn secret(b: u8) -> LinkSecret {
    LinkSecret::new([b; 32])
}

fn gate() -> (Gate, Clock) {
    let t = Arc::new(AtomicU64::new(T0_MS));
    let read = t.clone();
    let g = Gate::new(Arc::new(move || read.load(Ordering::SeqCst)));
    g.set_phones(vec![GatePhone {
        phone_id: "pho_a".into(),
        derived: secret(1).derive(),
    }]);
    (g, Clock(t))
}

fn knock(s: &LinkSecret, at: u64, nonce: u8) -> [u8; 44] {
    encode_knock(&s.derive(), Direction::PhoneToPc, slot(at), at, [nonce; 16])
}

fn addr(s: &str) -> SocketAddr {
    s.parse().unwrap()
}

const EMPTY: GateSizes = GateSizes {
    allowed: 0,
    replay: 0,
    failures: 0,
    banned: 0,
};

#[test]
fn quic_is_dropped_before_a_knock() {
    let (g, _) = gate();
    assert!(!g.quic_allowed(addr("198.51.100.7:4000")));
    assert_eq!(g.sizes(), EMPTY);
}

#[test]
fn a_knock_opens_only_its_address_for_60_s() {
    let (g, c) = gate();
    let from = addr("198.51.100.7:4000");
    assert_eq!(
        g.on_knock(from, &knock(&secret(1), c.s(), 1)),
        Some("pho_a".into())
    );
    assert!(g.quic_allowed(from));
    // Another port, or another address, stays closed.
    assert!(!g.quic_allowed(addr("198.51.100.7:4001")));
    assert!(!g.quic_allowed(addr("198.51.100.8:4000")));
    // IPv4-mapped is the same address.
    assert!(g.quic_allowed(addr("[::ffff:198.51.100.7]:4000")));
    // Quiet for 60 s: closed again.
    c.advance(ALLOW_MS + 1);
    assert!(!g.quic_allowed(from));
}

#[test]
fn packets_keep_an_open_address_open() {
    let (g, c) = gate();
    let from = addr("198.51.100.7:4000");
    g.on_knock(from, &knock(&secret(1), c.s(), 1)).unwrap();
    for _ in 0..5 {
        c.advance(ALLOW_MS - 1000);
        assert!(g.quic_allowed(from), "a packet within 60 s keeps it open");
    }
}

#[test]
fn a_replayed_knock_is_dropped() {
    let (g, c) = gate();
    let k = knock(&secret(1), c.s(), 1);
    assert!(g.on_knock(addr("198.51.100.7:4000"), &k).is_some());
    // The same knock, from anywhere, opens nothing more.
    assert!(g.on_knock(addr("198.51.100.9:5000"), &k).is_none());
    assert!(!g.quic_allowed(addr("198.51.100.9:5000")));
}

#[test]
fn a_stale_or_foreign_knock_is_dropped() {
    let (g, c) = gate();
    let from = addr("198.51.100.7:4000");
    assert!(
        g.on_knock(from, &knock(&secret(1), c.s() - 61, 1))
            .is_none()
    );
    assert!(g.on_knock(from, &knock(&secret(2), c.s(), 2)).is_none());
    let pc = encode_knock(
        &secret(1).derive(),
        Direction::PcToPhone,
        slot(c.s()),
        c.s(),
        [3; 16],
    );
    assert!(g.on_knock(from, &pc).is_none(), "only RFK1 opens the PC");
    assert!(!g.quic_allowed(from));
}

/// Before a knock's MAC checks, nothing is kept per sender: a flood of bad
/// knocks (wrong length, wrong tag, right tag but a forged MAC) leaves the
/// gate exactly as it was.
#[test]
fn nothing_is_kept_before_the_mac_checks() {
    let (g, c) = gate();
    let good = knock(&secret(1), c.s(), 1);
    // 3 x 60 = 180 knocks: all checked, inside the 200/s budget.
    for i in 0..60u16 {
        let from = SocketAddr::new([203, 0, 113, (i % 250) as u8].into(), 1000 + i);
        let mut forged = good;
        forged[43] ^= 1;
        forged[20] = i as u8;
        assert!(g.on_knock(from, &forged).is_none());
        assert!(g.on_knock(from, &good[..43]).is_none());
        assert!(
            g.on_knock(from, &knock(&secret(9), c.s(), i as u8))
                .is_none()
        );
        assert!(!g.quic_allowed(from));
    }
    assert_eq!(g.sizes(), EMPTY);
}

/// At most 200 knocks whose tag names a phone are MAC-checked a second:
/// forgeries carrying a phone's tag (seen on the path) spend the budget.
#[test]
fn at_most_200_knocks_are_checked_a_second() {
    let (g, c) = gate();
    let good = knock(&secret(1), c.s(), 1);
    for i in 0..MAX_KNOCKS_PER_S {
        let mut forged = good;
        forged[43] ^= 1;
        forged[20] = i as u8;
        forged[21] = (i >> 8) as u8;
        g.on_knock(addr(&format!("203.0.113.1:{}", 1000 + i)), &forged);
    }
    // The budget is spent: even a valid knock is dropped unread.
    let from = addr("198.51.100.7:4000");
    assert!(g.on_knock(from, &knock(&secret(1), c.s(), 2)).is_none());
    c.advance(1000);
    assert!(g.on_knock(from, &knock(&secret(1), c.s(), 3)).is_some());
}

/// R-04: datagrams that start like a knock but name no phone (any tag but
/// a paired phone's) do not spend the budget, so anyone who knows the
/// port cannot shut paired phones out with 200 junk packets a second.
#[test]
fn junk_knocks_do_not_spend_the_budget() {
    let (g, c) = gate();
    let mut junk = [0u8; 44];
    junk[..4].copy_from_slice(b"RFK1");
    for i in 0..(MAX_KNOCKS_PER_S * 5) {
        junk[4] = i as u8;
        junk[5] = (i >> 8) as u8;
        g.on_knock(addr(&format!("203.0.113.1:{}", 1000 + i)), &junk);
    }
    let from = addr("198.51.100.7:4000");
    assert!(g.on_knock(from, &knock(&secret(1), c.s(), 1)).is_some());
    assert_eq!(g.sizes().allowed, 1);
}

#[test]
fn a_cut_phone_is_closed_at_once() {
    let (g, c) = gate();
    let from = addr("198.51.100.7:4000");
    g.on_knock(from, &knock(&secret(1), c.s(), 1)).unwrap();
    g.cut_phone("pho_a");
    assert!(!g.quic_allowed(from));
    assert!(g.on_knock(from, &knock(&secret(1), c.s(), 2)).is_none());
}

#[test]
fn at_most_10_handshakes_a_second() {
    let (g, c) = gate();
    let from = addr("198.51.100.7:4000");
    for _ in 0..MAX_HANDSHAKES_PER_S {
        assert!(g.admit_handshake(from));
    }
    assert!(!g.admit_handshake(from));
    c.advance(1000);
    assert!(g.admit_handshake(from));
}

#[test]
fn five_failed_handshakes_ignore_the_address_for_10_minutes() {
    let (g, c) = gate();
    let from = addr("198.51.100.7:4000");
    g.on_knock(from, &knock(&secret(1), c.s(), 1)).unwrap();
    for _ in 0..4 {
        g.handshake_failed(from);
    }
    assert!(g.quic_allowed(from), "four failures are not enough");
    g.handshake_failed(from);
    assert!(!g.quic_allowed(from));
    assert!(!g.admit_handshake(from));
    // Even a fresh valid knock opens nothing while it is ignored.
    assert!(
        g.on_knock(addr("198.51.100.7:4001"), &knock(&secret(1), c.s(), 2))
            .is_none()
    );
    c.advance(BAN_MS + 1000);
    assert!(g.admit_handshake(from));
    assert!(g.on_knock(from, &knock(&secret(1), c.s(), 3)).is_some());
}

#[test]
fn failures_older_than_a_minute_do_not_count() {
    let (g, c) = gate();
    let from = addr("198.51.100.7:4000");
    for _ in 0..4 {
        g.handshake_failed(from);
    }
    c.advance(61_000);
    g.handshake_failed(from);
    assert!(g.admit_handshake(from));
}
