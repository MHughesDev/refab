//! The bridge's identity (spec "Authentication and pairing"): its Ed25519
//! device key, its device ID and the approval-token key set pinned at pairing.
//!
//! The device key is the long-lived device credential. It never leaves the
//! bridge, never appears in a log (`Debug` and `Display` print `<redacted>`)
//! and is zeroed on drop. It is stored behind [`DeviceKeyStore`]: the DPAPI
//! store is M1-05's; [`MemoryKeyStore`] is for tests.

use std::fmt;
use std::sync::Mutex;

use ed25519_dalek::{Signer, SigningKey};
use refab_protocol::DeviceId;
use refab_protocol::pairing::{Challenge, DevicePublicKey, DeviceSignature, device_auth_message};
use refab_protocol::token::{KeySetError, TokenKeySet, TokenVerifier};
use zeroize::Zeroizing;

/// The device's Ed25519 private key.
#[derive(Clone)]
pub struct DeviceKey(SigningKey);

impl DeviceKey {
    /// A new key from the OS random generator.
    pub fn generate() -> Result<Self, RandomError> {
        let mut seed = Zeroizing::new([0u8; 32]);
        getrandom::fill(seed.as_mut()).map_err(|_| RandomError)?;
        Ok(DeviceKey(SigningKey::from_bytes(&seed)))
    }

    /// From the 32-byte secret (seed), as a store loads it.
    pub fn from_secret_bytes(secret: &[u8; 32]) -> Self {
        DeviceKey(SigningKey::from_bytes(secret))
    }

    /// The 32-byte secret, for a store to encrypt. Zeroed when dropped; never
    /// log it.
    pub fn to_secret_bytes(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(self.0.to_bytes())
    }

    /// The public key the hub knows this device by.
    pub fn public_key(&self) -> DevicePublicKey {
        DevicePublicKey::from_bytes(self.0.verifying_key().to_bytes())
    }

    /// Sign a hub challenge for `device_id`.
    pub fn sign_challenge(&self, device_id: &DeviceId, challenge: &Challenge) -> DeviceSignature {
        let message = device_auth_message(device_id, challenge);
        DeviceSignature::from_bytes(self.0.sign(&message).to_bytes())
    }
}

impl fmt::Debug for DeviceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeviceKey(<redacted>)")
    }
}

impl fmt::Display for DeviceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// The OS random generator failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RandomError;

impl fmt::Display for RandomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the OS random generator failed")
    }
}

impl std::error::Error for RandomError {}

/// Everything pairing gives the bridge.
#[derive(Clone, Debug)]
pub struct DeviceIdentity {
    /// The paired device.
    pub device_id: DeviceId,
    /// The device key (redacted in `Debug`).
    pub key: DeviceKey,
    /// The approval-token key set pinned at pairing (ADR-0015).
    pub token_keys: TokenKeySet,
}

impl DeviceIdentity {
    /// The pinned keys, ready for the gate to verify approval tokens.
    pub fn token_verifier(&self) -> Result<TokenVerifier, KeySetError> {
        self.token_keys.verifier()
    }
}

/// A store failed. The message never holds a secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreError(pub String);

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "device key store: {}", self.0)
    }
}

impl std::error::Error for StoreError {}

/// Where the device identity lives. The Windows implementation encrypts it
/// with DPAPI (M1-05); the key never leaves the store in clear except to sign.
pub trait DeviceKeyStore: Send + Sync + 'static {
    /// The stored identity, or `None` before pairing.
    fn load(&self) -> Result<Option<DeviceIdentity>, StoreError>;
    /// Replace the stored identity (a new pairing).
    fn save(&self, identity: &DeviceIdentity) -> Result<(), StoreError>;
    /// Forget the identity (unpair).
    fn clear(&self) -> Result<(), StoreError>;
}

/// An in-memory store, for tests. Holds the key unencrypted; never use it in
/// the shipped bridge.
#[derive(Debug, Default)]
pub struct MemoryKeyStore {
    identity: Mutex<Option<DeviceIdentity>>,
}

impl MemoryKeyStore {
    /// An empty store (not paired).
    pub fn new() -> Self {
        MemoryKeyStore::default()
    }

    /// A store already holding `identity`.
    pub fn with_identity(identity: DeviceIdentity) -> Self {
        MemoryKeyStore {
            identity: Mutex::new(Some(identity)),
        }
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Option<DeviceIdentity>> {
        self.identity.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl DeviceKeyStore for MemoryKeyStore {
    fn load(&self) -> Result<Option<DeviceIdentity>, StoreError> {
        Ok(self.slot().clone())
    }

    fn save(&self, identity: &DeviceIdentity) -> Result<(), StoreError> {
        *self.slot() = Some(identity.clone());
        Ok(())
    }

    fn clear(&self) -> Result<(), StoreError> {
        *self.slot() = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device() -> DeviceId {
        DeviceId::parse("dev_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap()
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn device_key_is_redacted_and_signs() {
        let key = DeviceKey::generate().unwrap();
        let secret = key.to_secret_bytes();
        let identity = DeviceIdentity {
            device_id: device(),
            key: key.clone(),
            token_keys: TokenKeySet { keys: vec![] },
        };
        for shown in [
            format!("{key:?}"),
            format!("{key:#?}"),
            key.to_string(),
            format!("{identity:?}"),
            format!("{identity:#?}"),
        ] {
            assert!(shown.contains("<redacted>"), "{shown}");
            assert!(
                !shown.to_lowercase().contains(&hex(secret.as_ref())),
                "{shown}"
            );
            assert!(
                !shown.contains(&format!("{:?}", secret.as_ref())),
                "{shown}"
            );
        }

        // Signs the spec's bytes; the protocol check accepts it.
        let challenge = Challenge::from_bytes([5; 32]);
        let sig = key.sign_challenge(&device(), &challenge);
        assert_eq!(
            key.public_key().verify_auth(&device(), &challenge, &sig),
            Ok(())
        );
        // A store round trip keeps the same key.
        let again = DeviceKey::from_secret_bytes(&secret);
        assert_eq!(again.public_key(), key.public_key());
        // Two generated keys differ.
        assert_ne!(
            DeviceKey::generate().unwrap().public_key(),
            key.public_key()
        );
    }

    #[test]
    fn memory_store_round_trip() {
        let store = MemoryKeyStore::new();
        assert!(store.load().unwrap().is_none());
        let identity = DeviceIdentity {
            device_id: device(),
            key: DeviceKey::generate().unwrap(),
            token_keys: TokenKeySet { keys: vec![] },
        };
        store.save(&identity).unwrap();
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded.device_id, identity.device_id);
        assert_eq!(loaded.key.public_key(), identity.key.public_key());
        store.clear().unwrap();
        assert!(store.load().unwrap().is_none());
    }
}
