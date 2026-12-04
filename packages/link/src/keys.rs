//! The link secret `S` and everything derived from it (HKDF-SHA256, salt
//! empty, IKM `S`; integers appended to `info` as 8 bytes big-endian).

use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use zeroize::{Zeroize, ZeroizeOnDrop};

use crate::{HOUR_S, SLOT_S};

/// A phone's link secret `S`: 32 random bytes made by the server at the
/// claim. Zeroized on drop; its `Debug` never shows the bytes.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct LinkSecret([u8; 32]);

impl std::fmt::Debug for LinkSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LinkSecret(..)")
    }
}

impl PartialEq for LinkSecret {
    fn eq(&self, other: &Self) -> bool {
        use subtle::ConstantTimeEq;
        self.0.ct_eq(&other.0).into()
    }
}

impl Eq for LinkSecret {}

/// The keys derived from `S`. Zeroized on drop; its `Debug` never shows them.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct Derived {
    /// The AEAD key for DHT records (ChaCha20-Poly1305).
    pub k_rec: [u8; 32],
    /// The knock MAC key (HMAC-SHA256).
    pub k_mac: [u8; 32],
}

impl std::fmt::Debug for Derived {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Derived(..)")
    }
}

fn hkdf32(s: &[u8; 32], info: &[u8]) -> [u8; 32] {
    let hk = Hkdf::<Sha256>::new(None, s);
    let mut out = [0u8; 32];
    hk.expand(info, &mut out)
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    out
}

fn hkdf32_n(s: &[u8; 32], label: &[u8], n: u64) -> [u8; 32] {
    let mut info = Vec::with_capacity(label.len() + 8);
    info.extend_from_slice(label);
    info.extend_from_slice(&n.to_be_bytes());
    hkdf32(s, &info)
}

impl LinkSecret {
    /// Wrap 32 bytes.
    pub fn new(bytes: [u8; 32]) -> Self {
        LinkSecret(bytes)
    }

    /// From 64 lower-case hex characters (the claim's `link_secret`).
    pub fn from_hex(hex: &str) -> Option<Self> {
        crate::from_hex::<32>(hex).map(LinkSecret)
    }

    /// As 64 lower-case hex characters (only for the claim response and the
    /// PC's DPAPI store; never logged).
    pub fn to_hex(&self) -> String {
        crate::to_hex(&self.0)
    }

    /// The bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// `K_rec` and `K_mac`.
    pub fn derive(&self) -> Derived {
        Derived {
            k_rec: hkdf32(&self.0, b"refab-link record key v1"),
            k_mac: hkdf32(&self.0, b"refab-link knock mac v1"),
        }
    }
}

/// The hour slot `floor(unix / 3600)`.
pub fn hour(unix: u64) -> u64 {
    unix / HOUR_S
}

/// The five-minute slot `floor(unix / 300)`.
pub fn slot(unix: u64) -> u64 {
    unix / SLOT_S
}

/// `seed_pc(h)`: the Ed25519 seed of the DHT key the PC publishes its
/// record under in hour `h`.
pub fn pc_record_seed(s: &LinkSecret, hour: u64) -> [u8; 32] {
    hkdf32_n(&s.0, b"refab-link pc record v1", hour)
}

/// `seed_knock(m)`: the Ed25519 seed of the DHT key the phone publishes its
/// knock under in slot `m`.
pub fn knock_record_seed(s: &LinkSecret, slot: u64) -> [u8; 32] {
    hkdf32_n(&s.0, b"refab-link knock record v1", slot)
}

pub(crate) fn hmac(key: &[u8; 32], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(key).expect("HMAC takes a key of any length");
    for p in parts {
        mac.update(p);
    }
    mac.finalize().into_bytes().into()
}

/// `tag(m) = HMAC(K_mac, "tag" ‖ m)[0..8]`: names the phone in a datagram
/// knock without saying who it is.
pub fn tag(d: &Derived, slot: u64) -> [u8; 8] {
    let full = hmac(&d.k_mac, &[b"tag", &slot.to_be_bytes()]);
    let mut out = [0u8; 8];
    out.copy_from_slice(&full[..8]);
    out
}
