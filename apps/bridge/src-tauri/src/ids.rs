//! Fresh IDs for the commands the tray makes itself (Stop Printer).

use std::time::{SystemTime, UNIX_EPOCH};

use refab_bridge_core::protocol::MessageId;

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A ULID: 48 bits of milliseconds since the epoch, 80 random bits, as 26
/// Crockford base-32 characters.
pub fn ulid() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let mut random = [0u8; 10];
    // Without randomness the ID could repeat, and a repeat is refused as a
    // duplicate by the gate: fail loudly rather than reuse.
    getrandom::fill(&mut random).expect("the OS random generator works");
    let mut bits: u128 = (ms & ((1 << 48) - 1)) << 80;
    for (i, b) in random.iter().enumerate() {
        bits |= u128::from(*b) << (8 * (9 - i));
    }
    (0..26)
        .rev()
        .map(|i| CROCKFORD[((bits >> (i * 5)) & 31) as usize] as char)
        .collect()
}

/// A fresh command ID, `cmd_<ULID>`.
pub fn command_id() -> MessageId {
    MessageId::parse(&format!("cmd_{}", ulid())).expect("a fresh ULID is a valid message ID")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_ids_are_valid_and_fresh() {
        let a = command_id();
        let b = command_id();
        assert!(a.as_str().starts_with("cmd_"));
        assert_eq!(a.as_str().len(), 30);
        assert_ne!(a, b);
    }
}
