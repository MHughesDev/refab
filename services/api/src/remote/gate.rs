//! The knock gate (`remote-link.md`, "Stealth: the knock" and "Security
//! requirements"): which source addresses QUIC may hear.
//!
//! A datagram knock is checked in the spec's order, and **nothing is kept,
//! allocated, sent or logged per sender before its MAC checks**: the only
//! state touched before that is the global count of knocks this second
//! whose tag names a phone (at most 200 are MAC-checked; a datagram whose
//! tag names no phone is dropped without counting, so junk cannot spend
//! the budget, R-04) and lookups in maps that hold only senders that
//! already passed a knock. Each phone's tags for the current and the
//! previous slot are computed once per slot, not per packet.
//!
//! On success the knock's source address and port may send QUIC for 60 s.
//! While packets keep coming from it (an open connection, with the phone's
//! keep-alives), each one renews that for 60 s more; otherwise it lapses.
//!
//! Handshakes: at most 10 new ones a second; a source address (IP) whose
//! handshakes fail 5 times in a minute is ignored, knocks included, for
//! 10 minutes.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard};

use refab_remote_link::{Derived, Direction, ReplayWindow, knock_tag, slot, tag, verify_knock};

/// Whether two tags are equal, in time that does not depend on where they
/// differ.
fn same_tag(a: &[u8; 8], b: &[u8; 8]) -> bool {
    let diff = a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y));
    std::hint::black_box(diff) == 0
}

/// Unix milliseconds now.
pub type GateClock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// The system clock in unix milliseconds.
pub fn system_clock() -> GateClock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64)
    })
}

/// How long a knock opens its source address, and how long a packet from
/// it keeps it open (ms).
pub const ALLOW_MS: u64 = 60_000;
/// Knocks whose tag names a phone, MAC-checked per second, in all.
pub const MAX_KNOCKS_PER_S: u32 = 200;
/// New QUIC handshakes per second, in all.
pub const MAX_HANDSHAKES_PER_S: u32 = 10;
/// Failed handshakes from one address in a minute before it is ignored.
pub const MAX_FAILURES: usize = 5;
/// How long an address is ignored (ms).
pub const BAN_MS: u64 = 10 * 60_000;
/// The most open addresses at once (only phones' own, after a knock).
pub const MAX_ALLOWED: usize = 256;

/// A phone the gate knows: its ID and keys.
pub struct GatePhone {
    /// Its ID.
    pub phone_id: String,
    /// Its derived keys.
    pub derived: Derived,
}

struct Known {
    phone_id: String,
    derived: Derived,
    tags: [[u8; 8]; 2],
}

struct Open {
    until: u64,
    phone_id: String,
}

#[derive(Default)]
struct Inner {
    phones: Vec<Known>,
    tag_slot: Option<u64>,
    replay: ReplayWindow,
    knocks: (u64, u32),
    handshakes: (u64, u32),
    allowed: HashMap<SocketAddr, Open>,
    failures: HashMap<IpAddr, VecDeque<u64>>,
    banned: HashMap<IpAddr, u64>,
}

/// The gate. Cheap to share.
pub struct Gate {
    inner: Mutex<Inner>,
    clock: GateClock,
}

/// What the gate holds, for tests: nothing of it grows for a sender whose
/// knock did not check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GateSizes {
    /// Open addresses.
    pub allowed: usize,
    /// Remembered nonces.
    pub replay: usize,
    /// Addresses with failed handshakes.
    pub failures: usize,
    /// Ignored addresses.
    pub banned: usize,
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

/// Count one more in this second's budget; false if it is spent.
fn budget(window: &mut (u64, u32), now_ms: u64, max: u32) -> bool {
    let second = now_ms / 1000;
    if window.0 != second {
        *window = (second, 0);
    }
    if window.1 >= max {
        return false;
    }
    window.1 += 1;
    true
}

impl Gate {
    /// A gate with no phones.
    pub fn new(clock: GateClock) -> Self {
        Gate {
            inner: Mutex::new(Inner::default()),
            clock,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Unix milliseconds now, by the gate's clock.
    pub fn now_ms(&self) -> u64 {
        (self.clock)()
    }

    /// The phones with remote access now. Open addresses of phones no
    /// longer among them close.
    pub fn set_phones(&self, phones: Vec<GatePhone>) {
        let mut g = self.lock();
        g.phones = phones
            .into_iter()
            .map(|p| Known {
                phone_id: p.phone_id,
                derived: p.derived,
                tags: [[0; 8]; 2],
            })
            .collect();
        g.tag_slot = None;
        let ids: Vec<String> = g.phones.iter().map(|p| p.phone_id.clone()).collect();
        g.allowed.retain(|_, o| ids.contains(&o.phone_id));
    }

    /// Forget one phone at once (removed, or its remote access turned off).
    pub fn cut_phone(&self, phone_id: &str) {
        let mut g = self.lock();
        g.phones.retain(|p| p.phone_id != phone_id);
        g.allowed.retain(|_, o| o.phone_id != phone_id);
    }

    /// Forget every phone, so no knock opens anything, but keep the open
    /// addresses (the link is closing: answers already on their way still
    /// get through until it closes).
    pub fn forget_phones(&self) {
        let mut g = self.lock();
        g.phones.clear();
        g.tag_slot = None;
    }

    /// Forget everything (the link was turned off).
    pub fn clear(&self) {
        *self.lock() = Inner::default();
    }

    /// A datagram that starts like a knock arrived from `src`. Returns the
    /// phone it opened the gate for, or `None` (dropped silently).
    pub fn on_knock(&self, src: SocketAddr, datagram: &[u8]) -> Option<String> {
        let src = canonical(src);
        let now_ms = self.now_ms();
        let now = now_ms / 1000;
        let (dir, presented) = knock_tag(datagram)?;
        if dir != Direction::PhoneToPc {
            return None;
        }
        let mut g = self.lock();
        if g.banned.get(&src.ip()).is_some_and(|&until| until > now_ms) {
            return None;
        }
        let m = slot(now);
        if g.tag_slot != Some(m) {
            for p in &mut g.phones {
                p.tags = [tag(&p.derived, m), tag(&p.derived, m.saturating_sub(1))];
            }
            g.tag_slot = Some(m);
        }
        // Constant time per phone, and every phone compared, so how long
        // this takes says nothing about which tag bytes matched.
        let mut found = None;
        for (i, p) in g.phones.iter().enumerate() {
            let hit = same_tag(&p.tags[0], &presented) | same_tag(&p.tags[1], &presented);
            if hit && found.is_none() {
                found = Some(i);
            }
        }
        let i = found?;
        // Only a knock whose tag names a phone spends the budget (R-04):
        // junk cannot shut the phones out.
        if !budget(&mut g.knocks, now_ms, MAX_KNOCKS_PER_S) {
            return None;
        }
        let nonce = verify_knock(&g.phones[i].derived, Direction::PhoneToPc, datagram, now).ok()?;
        // The MAC checked: only now is anything kept.
        if !g.replay.check(nonce, now) {
            return None;
        }
        if g.allowed.len() >= MAX_ALLOWED && !g.allowed.contains_key(&src) {
            g.allowed.retain(|_, o| o.until > now_ms);
            if g.allowed.len() >= MAX_ALLOWED {
                return None;
            }
        }
        let phone_id = g.phones[i].phone_id.clone();
        g.allowed.insert(
            src,
            Open {
                until: now_ms + ALLOW_MS,
                phone_id: phone_id.clone(),
            },
        );
        Some(phone_id)
    }

    /// May a QUIC packet from `src` reach QUIC? Only from an address a
    /// knock opened in the last 60 s, or that sent a packet since; this
    /// packet keeps it open for 60 s more.
    pub fn quic_allowed(&self, src: SocketAddr) -> bool {
        let src = canonical(src);
        let now_ms = self.now_ms();
        let mut g = self.lock();
        if g.banned.get(&src.ip()).is_some_and(|&until| until > now_ms) {
            return false;
        }
        match g.allowed.get_mut(&src) {
            Some(o) if o.until > now_ms => {
                o.until = now_ms + ALLOW_MS;
                true
            }
            Some(_) => {
                g.allowed.remove(&src);
                false
            }
            None => false,
        }
    }

    /// The phone whose knock opened `src`, if it is open.
    pub fn phone_at(&self, src: SocketAddr) -> Option<String> {
        let src = canonical(src);
        let now_ms = self.now_ms();
        self.lock()
            .allowed
            .get(&src)
            .filter(|o| o.until > now_ms)
            .map(|o| o.phone_id.clone())
    }

    /// May a new handshake from `src` start? At most 10 a second, never
    /// from an ignored address.
    pub fn admit_handshake(&self, src: SocketAddr) -> bool {
        let src = canonical(src);
        let now_ms = self.now_ms();
        let mut g = self.lock();
        if g.banned.get(&src.ip()).is_some_and(|&until| until > now_ms) {
            return false;
        }
        budget(&mut g.handshakes, now_ms, MAX_HANDSHAKES_PER_S)
    }

    /// A handshake from `src` failed. The fifth in a minute ignores its
    /// address for 10 minutes and closes it.
    pub fn handshake_failed(&self, src: SocketAddr) {
        let src = canonical(src);
        let now_ms = self.now_ms();
        let mut g = self.lock();
        if g.failures.len() >= MAX_ALLOWED && !g.failures.contains_key(&src.ip()) {
            g.failures
                .retain(|_, f| f.back().is_some_and(|&t| now_ms - t < 60_000));
        }
        let times = g.failures.entry(src.ip()).or_default();
        times.push_back(now_ms);
        while times.front().is_some_and(|&t| now_ms - t >= 60_000) {
            times.pop_front();
        }
        if times.len() >= MAX_FAILURES {
            g.failures.remove(&src.ip());
            g.banned.retain(|_, &mut until| until > now_ms);
            g.banned.insert(src.ip(), now_ms + BAN_MS);
            g.allowed.retain(|a, _| a.ip() != src.ip());
        }
    }

    /// How much the gate holds.
    pub fn sizes(&self) -> GateSizes {
        let g = self.lock();
        GateSizes {
            allowed: g.allowed.len(),
            replay: g.replay.len(),
            failures: g.failures.len(),
            banned: g.banned.len(),
        }
    }
}
