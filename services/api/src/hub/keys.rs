//! The server's approval-token signing key (ADR-0015, ADR-0028).
//!
//! One Ed25519 key, created at first start and kept in the [`SecretStore`]
//! (DPAPI on Windows) under [`SecretName::APPROVAL_TOKEN_SIGNING_KEY`] as its
//! 32-byte seed in hex. Its public half is the key set the bridge pins at
//! pairing, and the set the tray reads over its supervision channel
//! ([`TokenKeySource`]). The hub never mints a token: M1-10 signs with
//! [`ApprovalKey::signer`].
//!
//! The `kid` is derived from the public key (`srv-` and the first 16 hex
//! characters of its SHA-256), so it never changes for a key and needs no
//! storage of its own.

use refab_protocol::token::{TokenKeySet, TokenSigner};
use refab_protocol::{KeyId, Secret};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::secrets::{SecretName, SecretStore};

/// Where the approval-token public key set comes from: what the hub hands a
/// bridge at pairing, and what the tray reads to check it (spec
/// "Authentication and pairing", steps 1–2).
pub trait TokenKeySource: Send + Sync + 'static {
    /// The public key set (never a private key).
    fn token_keys(&self) -> TokenKeySet;
}

/// Why the signing key could not be loaded or created. Never holds key
/// material.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyError(pub String);

impl std::fmt::Display for KeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "approval-token signing key: {}", self.0)
    }
}

impl std::error::Error for KeyError {}

/// The approval-token signing key. `Debug` never shows the private key.
#[derive(Debug)]
pub struct ApprovalKey {
    signer: TokenSigner,
    keys: TokenKeySet,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn parse_seed(s: &str) -> Option<Zeroizing<[u8; 32]>> {
    let b = s.trim().as_bytes();
    if b.len() != 64 {
        return None;
    }
    let mut out = Zeroizing::new([0u8; 32]);
    for (i, pair) in b.chunks_exact(2).enumerate() {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out[i] = (hi << 4 | lo) as u8;
    }
    Some(out)
}

impl ApprovalKey {
    /// The key from its 32-byte seed.
    pub fn from_seed(seed: &[u8; 32]) -> Self {
        // The kid needs the public key, which needs a signer; build it with a
        // placeholder kid first, then again with the real one.
        let probe =
            TokenSigner::from_secret_bytes(KeyId::parse("probe").expect("a valid key id"), seed);
        let public = probe.public_key().public_key.to_bytes();
        let digest = Sha256::digest(public);
        let kid = KeyId::parse(&format!("srv-{}", &hex(&digest)[..16])).expect("a valid key id");
        let signer = TokenSigner::from_secret_bytes(kid, seed);
        let keys = TokenKeySet {
            keys: vec![signer.public_key()],
        };
        ApprovalKey { signer, keys }
    }

    /// Load the key from `secrets`, or create and store a new one on first
    /// start. A stored value that is not a key stops the server rather than
    /// silently replacing the key every paired bridge has pinned.
    pub async fn load_or_create(secrets: &dyn SecretStore) -> Result<Self, KeyError> {
        let name = SecretName::new(SecretName::APPROVAL_TOKEN_SIGNING_KEY)
            .map_err(|e| KeyError(e.to_string()))?;
        if let Some(stored) = secrets
            .get(&name)
            .await
            .map_err(|e| KeyError(e.to_string()))?
        {
            let seed = parse_seed(stored.expose())
                .ok_or_else(|| KeyError("the stored key is not 32 bytes of hex".into()))?;
            return Ok(ApprovalKey::from_seed(&seed));
        }
        let mut seed = Zeroizing::new([0u8; 32]);
        getrandom::fill(seed.as_mut())
            .map_err(|_| KeyError("the OS random generator failed".into()))?;
        let value = Secret::new(hex(seed.as_ref()));
        secrets
            .put(&name, &value)
            .await
            .map_err(|e| KeyError(e.to_string()))?;
        let key = ApprovalKey::from_seed(&seed);
        tracing::info!(kid = %key.kid(), "approval-token signing key created");
        Ok(key)
    }

    /// The key's ID, as tokens carry it.
    pub fn kid(&self) -> &KeyId {
        &self.keys.keys[0].kid
    }

    /// The signer, for minting approval tokens (M1-10). Never log it.
    pub fn signer(&self) -> &TokenSigner {
        &self.signer
    }
}

impl TokenKeySource for ApprovalKey {
    fn token_keys(&self) -> TokenKeySet {
        self.keys.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemorySecretStore;

    #[tokio::test]
    async fn created_once_then_loaded() {
        let store = MemorySecretStore::default();
        let first = ApprovalKey::load_or_create(&store).await.unwrap();
        let again = ApprovalKey::load_or_create(&store).await.unwrap();
        assert_eq!(first.token_keys(), again.token_keys());
        assert_eq!(first.token_keys().keys.len(), 1);
        assert!(first.kid().as_str().starts_with("srv-"));
        assert!(first.token_keys().verifier().is_ok());
        // The stored value is the seed, never shown by Debug.
        let name = SecretName::new(SecretName::APPROVAL_TOKEN_SIGNING_KEY).unwrap();
        let stored = store.get(&name).await.unwrap().unwrap();
        assert!(!format!("{first:?}").contains(stored.expose()));
        // Another store gets another key.
        let other = ApprovalKey::load_or_create(&MemorySecretStore::default())
            .await
            .unwrap();
        assert_ne!(other.token_keys(), first.token_keys());
    }

    #[tokio::test]
    async fn a_damaged_key_stops_the_server() {
        let store = MemorySecretStore::default();
        let name = SecretName::new(SecretName::APPROVAL_TOKEN_SIGNING_KEY).unwrap();
        store.put(&name, &Secret::new("not hex")).await.unwrap();
        assert!(ApprovalKey::load_or_create(&store).await.is_err());
        // Still there: never silently replaced.
        assert_eq!(store.get(&name).await.unwrap().unwrap().expose(), "not hex");
    }
}
