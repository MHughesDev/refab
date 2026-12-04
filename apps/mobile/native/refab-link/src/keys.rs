//! The phone's Ed25519 link key: made here (from the system's random
//! source), its seed kept by the app in the Android Keystore-backed secure
//! storage, never logged. Also the two DER wrappers rustls needs: the seed
//! as PKCS#8 (RFC 8410) and a public key as SubjectPublicKeyInfo (the raw
//! public key of RFC 7250).

use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{Ed25519KeyPair, KeyPair};
use zeroize::{Zeroize, Zeroizing};

/// An Ed25519 private key's 32-byte seed. Zeroized on drop; its `Debug`
/// never shows the bytes.
#[derive(Clone)]
pub struct LinkKey(Zeroizing<[u8; 32]>);

impl std::fmt::Debug for LinkKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LinkKey(..)")
    }
}

impl LinkKey {
    /// A new key from the system's random source.
    pub fn generate() -> Self {
        LinkKey(Zeroizing::new(random_bytes()))
    }

    /// Wrap a seed.
    pub fn from_seed(seed: [u8; 32]) -> Self {
        LinkKey(Zeroizing::new(seed))
    }

    /// The seed (for the app's secure storage only).
    pub fn seed(&self) -> &[u8; 32] {
        &self.0
    }

    /// The public key.
    pub fn public(&self) -> [u8; 32] {
        let pair = Ed25519KeyPair::from_seed_unchecked(self.0.as_slice())
            .expect("any 32 bytes are an Ed25519 seed");
        let mut out = [0u8; 32];
        out.copy_from_slice(pair.public_key().as_ref());
        out
    }

    /// The key as PKCS#8 v1 DER (RFC 8410), what rustls' `ring` provider
    /// loads. Zeroized when dropped.
    pub fn pkcs8(&self) -> Zeroizing<Vec<u8>> {
        let mut der = Zeroizing::new(Vec::with_capacity(PKCS8_PREFIX.len() + 32));
        der.extend_from_slice(&PKCS8_PREFIX);
        der.extend_from_slice(self.0.as_slice());
        der
    }
}

/// `SEQUENCE { INTEGER 0, SEQUENCE { OID 1.3.101.112 }, OCTET STRING {
/// OCTET STRING (32) } }`, the seed follows.
const PKCS8_PREFIX: [u8; 16] = [
    0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20,
];

/// `SEQUENCE { SEQUENCE { OID 1.3.101.112 }, BIT STRING (0 unused bits) }`,
/// the 32-byte public key follows.
const SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

/// An Ed25519 public key as SubjectPublicKeyInfo DER: the "certificate" a
/// raw-public-key handshake carries.
pub fn spki(public: &[u8; 32]) -> Vec<u8> {
    let mut der = Vec::with_capacity(SPKI_PREFIX.len() + 32);
    der.extend_from_slice(&SPKI_PREFIX);
    der.extend_from_slice(public);
    der
}

/// `N` bytes from the system's random source.
pub(crate) fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    SystemRandom::new()
        .fill(&mut out)
        .expect("the system's random source works");
    out
}

/// Zero a buffer that held a secret.
pub(crate) fn wipe(bytes: &mut [u8]) {
    bytes.zeroize();
}
