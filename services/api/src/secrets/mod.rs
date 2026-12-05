//! Server-side secrets behind one trait (CLAUDE.md rule 5, ADR-0028).
//!
//! On the PC, [`DpapiSecretStore`] (Windows only) keeps each secret as a
//! DPAPI-encrypted file in the data folder: the approval-token signing key,
//! the TLS key, the user's model API key, and the phone and agent
//! credentials M1-16 adds. [`MemorySecretStore`] keeps them in memory, for
//! tests and for running the server on a development machine that is not
//! Windows (nothing survives a restart there).
//!
//! Printer access codes are not kept here or anywhere in the server: the
//! bridge stores them (with DPAPI) when `printer.add` relays them.

pub mod bound;
#[cfg(windows)]
pub mod dpapi;

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;
use refab_protocol::Secret;

#[cfg(windows)]
pub use dpapi::DpapiSecretStore;

/// A secret's name: 1 to 64 of `a-z`, `0-9`, `-` and `.`, starting with a
/// letter or digit. It is also the secret's file name, so it can never
/// name a path.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SecretName(String);

impl SecretName {
    /// The key that signs approval tokens (ADR-0015, ADR-0028).
    pub const APPROVAL_TOKEN_SIGNING_KEY: &'static str = "approval-token-signing-key";
    /// The server's TLS key for the LAN listener (M1-16).
    pub const TLS_KEY: &'static str = "tls-key";
    /// The user's own model API key for the Refab Assistant (Anthropic).
    pub const MODEL_API_KEY: &'static str = "model-api-key";
    /// The optional key for an OpenAI-compatible endpoint (ADR-0038), kept
    /// with the origin it was entered for ([`bound`]).
    pub const OPENAI_COMPATIBLE_API_KEY: &'static str = "openai-compatible-api-key";
    /// The install's local grant's token itself, "Claude on this PC"
    /// (ADR-0057, W-08): made by the server with the grant, read only by the
    /// stdio launcher `refab-api mcp --local-grant` as the same Windows user.
    /// Never returned by a route, shown or logged; never person-settable.
    pub const LOCAL_GRANT_TOKEN: &'static str = "local-grant-token";

    /// Names a person may set or clear through the human-only secrets
    /// endpoint. The others are made by the server itself.
    pub const PERSON_SETTABLE: &'static [&'static str] =
        &[Self::MODEL_API_KEY, Self::OPENAI_COMPATIBLE_API_KEY];

    /// A checked name.
    pub fn new(name: &str) -> Result<Self, SecretError> {
        let ok = (1..=64).contains(&name.len())
            && name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'.')
            && name
                .bytes()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        if ok {
            Ok(SecretName(name.to_owned()))
        } else {
            Err(SecretError("invalid secret name".into()))
        }
    }

    /// The name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for SecretName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The secret store failed (the message never holds a secret).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretError(pub String);

impl std::fmt::Display for SecretError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "secret store: {}", self.0)
    }
}

impl std::error::Error for SecretError {}

/// Where server-side secrets live.
#[async_trait]
pub trait SecretStore: Send + Sync + 'static {
    /// A secret, if set.
    async fn get(&self, name: &SecretName) -> Result<Option<Secret>, SecretError>;

    /// Set (or replace) a secret.
    async fn put(&self, name: &SecretName, value: &Secret) -> Result<(), SecretError>;

    /// Remove a secret; true if it existed.
    async fn delete(&self, name: &SecretName) -> Result<bool, SecretError>;
}

/// Secrets in memory: for tests, and for a non-Windows development machine.
#[derive(Debug, Default)]
pub struct MemorySecretStore {
    secrets: Mutex<HashMap<SecretName, Secret>>,
}

impl MemorySecretStore {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, HashMap<SecretName, Secret>>, SecretError> {
        self.secrets
            .lock()
            .map_err(|_| SecretError("lock poisoned".into()))
    }
}

#[async_trait]
impl SecretStore for MemorySecretStore {
    async fn get(&self, name: &SecretName) -> Result<Option<Secret>, SecretError> {
        Ok(self.lock()?.get(name).cloned())
    }

    async fn put(&self, name: &SecretName, value: &Secret) -> Result<(), SecretError> {
        self.lock()?.insert(name.clone(), value.clone());
        Ok(())
    }

    async fn delete(&self, name: &SecretName) -> Result<bool, SecretError> {
        Ok(self.lock()?.remove(name).is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_never_name_a_path() {
        for ok in ["model-api-key", "phone.0123", "a"] {
            assert!(SecretName::new(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "../x",
            "a/b",
            "a\\b",
            ".hidden",
            "-x",
            "UPPER",
            "a b",
            &"a".repeat(65),
        ] {
            assert!(SecretName::new(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn memory_store_roundtrip() {
        let store = MemorySecretStore::default();
        let name = SecretName::new(SecretName::MODEL_API_KEY).unwrap();
        assert_eq!(store.get(&name).await.unwrap(), None);
        store.put(&name, &Secret::new("sk-1")).await.unwrap();
        assert_eq!(store.get(&name).await.unwrap().unwrap().expose(), "sk-1");
        assert!(store.delete(&name).await.unwrap());
        assert!(!store.delete(&name).await.unwrap());
    }
}
