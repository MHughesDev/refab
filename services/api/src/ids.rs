//! New entity IDs: a fixed prefix, `_`, and a ULID (bridge-hub protocol,
//! "Common types"). The protocol crate validates IDs; this module makes them.

use std::time::{SystemTime, UNIX_EPOCH};

use refab_protocol::{AccountId, AgentId, DeviceId, PrinterId, UserId};

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A new ULID: 48 bits of milliseconds since the epoch, 80 random bits, as
/// 26 upper-case Crockford base-32 characters (the first is `0`–`7`).
pub fn ulid() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
        & ((1 << 48) - 1);
    let mut random = [0u8; 10];
    getrandom::fill(&mut random).expect("the operating system's random source works");
    let rand = random
        .iter()
        .fold(0u128, |acc, b| (acc << 8) | u128::from(*b));
    let value = (ms << 80) | rand;
    (0..26)
        .rev()
        .map(|i| CROCKFORD[((value >> (i * 5)) & 31) as usize] as char)
        .collect()
}

/// A new ID string with this prefix.
pub fn new_id(prefix: &str) -> String {
    format!("{prefix}_{}", ulid())
}

/// A new account ID.
pub fn account() -> AccountId {
    AccountId::parse(&new_id(AccountId::PREFIX)).expect("a fresh ULID is valid")
}

/// A new user ID.
pub fn user() -> UserId {
    UserId::parse(&new_id(UserId::PREFIX)).expect("a fresh ULID is valid")
}

/// A new agent grant ID.
pub fn agent() -> AgentId {
    AgentId::parse(&new_id(AgentId::PREFIX)).expect("a fresh ULID is valid")
}

/// A new device (bridge) ID.
pub fn device() -> DeviceId {
    DeviceId::parse(&new_id(DeviceId::PREFIX)).expect("a fresh ULID is valid")
}

/// A new printer ID.
pub fn printer() -> PrinterId {
    PrinterId::parse(&new_id(PrinterId::PREFIX)).expect("a fresh ULID is valid")
}

/// Is `s` `<prefix>_<ULID>`?
pub fn is_id(s: &str, prefix: &str) -> bool {
    s.strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix('_'))
        .is_some_and(|u| {
            let b = u.as_bytes();
            b.len() == 26
                && (b'0'..=b'7').contains(&b[0])
                && b.iter().all(|c| CROCKFORD.contains(c))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_ids_parse_and_differ() {
        let a = account();
        let b = account();
        assert_ne!(a, b);
        assert!(PrinterId::parse(printer().as_str()).is_ok());
        assert!(is_id(&new_id("fil"), "fil"));
        assert!(!is_id("fil_x", "fil"));
        assert!(!is_id(&new_id("act"), "fil"));
    }

    #[test]
    fn ulid_starts_with_time() {
        let u = ulid();
        assert_eq!(u.len(), 26);
        assert!(('0'..='7').contains(&u.chars().next().unwrap()));
    }
}
