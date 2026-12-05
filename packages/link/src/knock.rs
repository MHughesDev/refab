//! The 44-byte datagram knock and the shared socket's packet classifier.
//!
//! `magic` (4) ‖ `tag(m)` (8) ‖ `at` (8, unix seconds, big-endian) ‖
//! `nonce` (16) ‖ `HMAC(K_mac, all previous bytes)[0..8]`. The phone sends
//! `RFK1`, the PC `RFP1`. Parsing reads fixed offsets of a datagram whose
//! length is exactly [`KNOCK_LEN`]; nothing is allocated.

use subtle::ConstantTimeEq;

use crate::keys::{Derived, hmac, tag};
use crate::{KNOCK_WINDOW_S, slot};

/// The length of a datagram knock.
pub const KNOCK_LEN: usize = 44;

const PHONE_MAGIC: &[u8; 4] = b"RFK1";
const PC_MAGIC: &[u8; 4] = b"RFP1";
const STUN_COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];

/// Who sent a knock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// The phone knocking at the PC (`RFK1`).
    PhoneToPc,
    /// The PC opening the phone's NAT (`RFP1`).
    PcToPhone,
}

impl Direction {
    fn magic(self) -> &'static [u8; 4] {
        match self {
            Direction::PhoneToPc => PHONE_MAGIC,
            Direction::PcToPhone => PC_MAGIC,
        }
    }
}

/// Why a knock was refused. The receiver drops it silently whatever the
/// reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KnockError {
    /// Not 44 bytes.
    Length,
    /// Not the magic of the expected direction.
    Magic,
    /// The tag is not this phone's for the current or the previous slot.
    Tag,
    /// `at` is more than 60 s from the receiver's clock.
    Clock,
    /// The MAC does not match.
    Mac,
}

/// Build a knock for `slot`, sent at `at`, with a fresh `nonce`.
pub fn encode_knock(
    d: &Derived,
    dir: Direction,
    slot: u64,
    at: u64,
    nonce: [u8; 16],
) -> [u8; KNOCK_LEN] {
    let mut out = [0u8; KNOCK_LEN];
    out[0..4].copy_from_slice(dir.magic());
    out[4..12].copy_from_slice(&tag(d, slot));
    out[12..20].copy_from_slice(&at.to_be_bytes());
    out[20..36].copy_from_slice(&nonce);
    let mac = hmac(&d.k_mac, &[&out[..36]]);
    out[36..44].copy_from_slice(&mac[..8]);
    out
}

/// A knock's direction and tag, if `datagram` has a knock's length and
/// magic. Nothing else is checked.
pub fn knock_tag(datagram: &[u8]) -> Option<(Direction, [u8; 8])> {
    let d: &[u8; KNOCK_LEN] = datagram.try_into().ok()?;
    let dir = if &d[0..4] == PHONE_MAGIC {
        Direction::PhoneToPc
    } else if &d[0..4] == PC_MAGIC {
        Direction::PcToPhone
    } else {
        return None;
    };
    let mut t = [0u8; 8];
    t.copy_from_slice(&d[4..12]);
    Some((dir, t))
}

/// Check a knock from `dir` with the keys `d` at `now`, in the spec's
/// order: length and magic; the tag for slot `m` or `m-1`; `|now − at| ≤
/// 60`; the MAC, in constant time. Returns its nonce; the caller checks it
/// against a [`crate::ReplayWindow`].
pub fn verify_knock(
    d: &Derived,
    dir: Direction,
    datagram: &[u8],
    now: u64,
) -> Result<[u8; 16], KnockError> {
    let k: &[u8; KNOCK_LEN] = datagram.try_into().map_err(|_| KnockError::Length)?;
    if &k[0..4] != dir.magic() {
        return Err(KnockError::Magic);
    }
    let m = slot(now);
    let presented = &k[4..12];
    let current: bool = tag(d, m).ct_eq(presented).into();
    let previous: bool = m
        .checked_sub(1)
        .is_some_and(|p| tag(d, p).ct_eq(presented).into());
    if !(current || previous) {
        return Err(KnockError::Tag);
    }
    let mut at = [0u8; 8];
    at.copy_from_slice(&k[12..20]);
    if u64::from_be_bytes(at).abs_diff(now) > KNOCK_WINDOW_S {
        return Err(KnockError::Clock);
    }
    let mac = hmac(&d.k_mac, &[&k[..36]]);
    if !bool::from(mac[..8].ct_eq(&k[36..44])) {
        return Err(KnockError::Mac);
    }
    let mut nonce = [0u8; 16];
    nonce.copy_from_slice(&k[20..36]);
    Ok(nonce)
}

/// What arrived on the shared UDP socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PacketKind {
    /// A STUN message: first two bits `00` and the magic cookie at bytes 4–7.
    Stun,
    /// Starts with `RFK1` or `RFP1`.
    Knock,
    /// Anything else.
    Quic,
}

/// Classify a datagram by its first bytes only.
pub fn classify(packet: &[u8]) -> PacketKind {
    if packet.len() >= 20 && packet[0] & 0xc0 == 0 && packet[4..8] == STUN_COOKIE {
        PacketKind::Stun
    } else if packet.len() >= 4 && (&packet[0..4] == PHONE_MAGIC || &packet[0..4] == PC_MAGIC) {
        PacketKind::Knock
    } else {
        PacketKind::Quic
    }
}
