//! The remote link's formats (ADR-0055, `docs/specs/remote-link.md`): the
//! keys derived from a phone's link secret `S`, the DHT records (the PC's
//! addresses and the phone's knock), the 44-byte datagram knock, the replay
//! window and the packet classifier of the shared UDP socket.
//!
//! Pure: no I/O, no clock reads and no randomness. Times (unix seconds) and
//! nonces are passed in by the caller. Shared, unchanged, by the server's
//! `remote` module and the phone's native library.
//!
//! Every parser here reads fixed sizes or rejects input longer than a fixed
//! bound before decoding it, and none of them panics on any input (the
//! `fuzz` targets and the `parsers_never_panic` property tests).

mod addr;
mod keys;
mod knock;
mod record;
mod replay;

pub use addr::is_global;
pub use keys::{Derived, LinkSecret, hour, knock_record_seed, pc_record_seed, slot, tag};
pub use knock::{
    Direction, KNOCK_LEN, KnockError, PacketKind, classify, encode_knock, knock_tag, verify_knock,
};
pub use record::{
    KnockRecord, MAX_ADDRS, MAX_BODY, MAX_TXT, PcRecord, RecordError, RecordKind, open_knock,
    open_knock_with, open_pc, open_pc_with, seal_knock, seal_pc,
};
pub use replay::ReplayWindow;

/// The UDP port the PC listens on by default (`remote_link.port`).
pub const DEFAULT_PORT: u16 = 47102;

/// The QUIC ALPN of the link.
pub const ALPN: &[u8] = b"refab-link/1";

/// The DNS name of the TXT record in a pkarr packet.
pub const TXT_NAME: &str = "_refab";

/// Seconds in an hour slot (the PC record's key changes every hour).
pub const HOUR_S: u64 = 3600;

/// Seconds in a knock slot (the knock record's key and the datagram tag
/// change every five minutes).
pub const SLOT_S: u64 = 300;

/// How far a datagram knock's `at` may be from the receiver's clock.
pub const KNOCK_WINDOW_S: u64 = 60;

/// How long a datagram knock's nonce is remembered.
pub const REPLAY_WINDOW_S: u64 = 120;

/// How old a PC record may be.
pub const PC_RECORD_MAX_AGE_S: u64 = 2 * 3600;

/// How old a knock record may be.
pub const KNOCK_RECORD_MAX_AGE_S: u64 = 120;

/// Lower-case hex.
pub fn to_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(char::from(DIGITS[usize::from(b >> 4)]));
        out.push(char::from(DIGITS[usize::from(b & 0xf)]));
    }
    out
}

/// Exactly `N` bytes from `2N` lower-case hex characters.
pub fn from_hex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let bytes = s.as_bytes();
    if bytes.len() != N * 2 {
        return None;
    }
    let nibble = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let mut out = [0u8; N];
    for (i, pair) in bytes.chunks_exact(2).enumerate() {
        out[i] = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Some(out)
}

#[cfg(test)]
mod tests;
