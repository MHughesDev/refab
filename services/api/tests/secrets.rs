//! The secret store (CLAUDE.md rule 5): DPAPI files on Windows, memory
//! elsewhere; both behave the same behind `SecretStore`.

mod common;

use refab_api::secrets::{MemorySecretStore, SecretName, SecretStore};
use refab_protocol::Secret;

/// The behaviour every store shares.
async fn roundtrip(store: &dyn SecretStore) {
    let name = SecretName::new(SecretName::MODEL_API_KEY).unwrap();
    let other = SecretName::new(SecretName::APPROVAL_TOKEN_SIGNING_KEY).unwrap();
    assert!(store.get(&name).await.unwrap().is_none());
    store
        .put(&name, &Secret::new("sk-first-value".to_owned()))
        .await
        .unwrap();
    assert_eq!(
        store.get(&name).await.unwrap().unwrap().expose(),
        "sk-first-value"
    );
    assert!(
        store.get(&other).await.unwrap().is_none(),
        "names are separate"
    );
    store
        .put(&name, &Secret::new("sk-second-value".to_owned()))
        .await
        .unwrap();
    assert_eq!(
        store.get(&name).await.unwrap().unwrap().expose(),
        "sk-second-value"
    );
    assert!(store.delete(&name).await.unwrap());
    assert!(store.get(&name).await.unwrap().is_none());
    assert!(!store.delete(&name).await.unwrap());
}

#[tokio::test]
async fn memory_secret_store_roundtrip() {
    roundtrip(&MemorySecretStore::default()).await;
}

#[cfg(windows)]
#[tokio::test]
async fn dpapi_secret_store_roundtrip() {
    use refab_api::secrets::DpapiSecretStore;

    let data = common::TempDir::new("dpapi");
    let dir = data.0.join("secrets");
    let store = DpapiSecretStore::new(&dir).unwrap();
    roundtrip(&store).await;

    // Kept encrypted on disk, readable by a new store (a restart).
    let name = SecretName::new(SecretName::MODEL_API_KEY).unwrap();
    let plain = "sk-ant-dpapi-plaintext-0123456789";
    store
        .put(&name, &Secret::new(plain.to_owned()))
        .await
        .unwrap();
    let file = store.path(&name);
    assert!(file.starts_with(&dir), "{}", file.display());
    let sealed = std::fs::read(&file).unwrap();
    assert!(!sealed.is_empty());
    assert!(
        !sealed.windows(plain.len()).any(|w| w == plain.as_bytes()),
        "the plaintext is on disk"
    );
    let utf16: Vec<u8> = plain.encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert!(!sealed.windows(utf16.len()).any(|w| w == utf16.as_slice()));
    assert!(!common::any_file_contains(&data.0, plain.as_bytes()));

    let restarted = DpapiSecretStore::new(&dir).unwrap();
    assert_eq!(restarted.get(&name).await.unwrap().unwrap().expose(), plain);

    // Each secret is bound to its name: a file copied under another name
    // does not decrypt.
    let other = SecretName::new(SecretName::TLS_KEY).unwrap();
    std::fs::copy(&file, restarted.path(&other)).unwrap();
    assert!(restarted.get(&other).await.is_err());

    // A damaged file is an error, never a wrong value.
    let mut damaged = sealed.clone();
    let mid = damaged.len() / 2;
    damaged[mid] ^= 0xff;
    std::fs::write(&file, &damaged).unwrap();
    assert!(restarted.get(&name).await.is_err());

    assert!(restarted.delete(&name).await.unwrap());
    assert!(!file.exists());
}
