//! A key bound to the origin it was entered for (ADR-0038; safety-policy.md,
//! "Keys bound to their origin"): `openai-compatible-api-key`.
//!
//! The origin (scheme, host, port) is stored **inside** the encrypted secret,
//! with the key, so the two are written and removed together: there is no
//! moment when an old key stands bound to a new origin. The server sends
//! the key only when the saved address's origin equals the stored one.

use refab_protocol::Secret;
use serde::{Deserialize, Serialize};

use super::{SecretError, SecretName, SecretStore};

/// A key and the origin it may go to.
pub struct BoundKey {
    /// `scheme://host:port`, lower-case host, the default port explicit.
    pub origin: String,
    /// The key.
    pub key: Secret,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    origin: String,
    key: String,
}

fn name() -> Result<SecretName, SecretError> {
    SecretName::new(SecretName::OPENAI_COMPATIBLE_API_KEY)
}

/// Store `key` for `origin`, replacing any key stored before.
pub async fn put(store: &dyn SecretStore, origin: &str, key: &Secret) -> Result<(), SecretError> {
    let stored = Stored {
        origin: origin.to_owned(),
        key: key.expose().to_owned(),
    };
    let value = serde_json::to_string(&stored)
        .map_err(|_| SecretError("the key could not be encoded".into()))?;
    store.put(&name()?, &Secret::new(value)).await
}

/// The stored key and its origin, if any. A value that does not read as a
/// bound key (written some other way) is no key: it is never sent.
pub async fn get(store: &dyn SecretStore) -> Result<Option<BoundKey>, SecretError> {
    let Some(secret) = store.get(&name()?).await? else {
        return Ok(None);
    };
    Ok(serde_json::from_str::<Stored>(secret.expose())
        .ok()
        .map(|s| BoundKey {
            origin: s.origin,
            key: Secret::new(s.key),
        }))
}

impl BoundKey {
    /// The key, only if `origin` is the one it was entered for.
    pub fn for_origin(&self, origin: Option<&str>) -> Option<&Secret> {
        (origin == Some(self.origin.as_str())).then_some(&self.key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemorySecretStore;

    #[tokio::test]
    async fn key_goes_only_to_its_origin() {
        let store = MemorySecretStore::default();
        assert!(get(&store).await.unwrap().is_none());
        put(&store, "http://127.0.0.1:11434", &Secret::new("sk-local"))
            .await
            .unwrap();
        let bound = get(&store).await.unwrap().unwrap();
        assert_eq!(bound.origin, "http://127.0.0.1:11434");
        assert_eq!(
            bound
                .for_origin(Some("http://127.0.0.1:11434"))
                .map(Secret::expose),
            Some("sk-local")
        );
        assert!(bound.for_origin(Some("http://127.0.0.1:1234")).is_none());
        assert!(bound.for_origin(Some("https://127.0.0.1:11434")).is_none());
        assert!(bound.for_origin(None).is_none());

        // A value that is not a bound key is never sent anywhere.
        store
            .put(&name().unwrap(), &Secret::new("sk-plain"))
            .await
            .unwrap();
        assert!(get(&store).await.unwrap().is_none());
    }
}
