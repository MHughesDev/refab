//! Pairing and device authentication against an in-process fake hub (plain
//! HTTP and ws on 127.0.0.1). Spec: `docs/specs/bridge-hub-protocol.md`,
//! "Authentication and pairing".

mod support;

use std::time::Duration;

use refab_link::cloud::ConnectError;
use refab_link::{Cloud, DeviceIdentity, DeviceKey, DeviceKeyStore, MemoryKeyStore, PairError};
use refab_protocol::pairing::PairingCode;
use refab_protocol::token::{Approval, ApprovalClaims, ApprovalToken, TokenKeySet, TokenSigner};
use refab_protocol::{AccountId, JobId, KeyId, PrinterId, Sha256Hex, Timestamp, TokenId, UserId};
use support::*;

#[tokio::test]
async fn pairs_with_code_and_pins_token_keys() {
    let hub = FakeHub::start().await;
    let cloud = Cloud::new(hub.api()).unwrap();
    let store = MemoryKeyStore::new();

    // A wrong code: refused, nothing stored.
    let wrong = PairingCode::parse("AAAAAAAA").unwrap();
    let err = cloud
        .pair(wrong, None, &test_key_set(), &store)
        .await
        .unwrap_err();
    assert!(matches!(err, PairError::InvalidCode), "{err}");
    assert!(store.load().unwrap().is_none());

    // The code as typed (lower case, hyphen) pairs.
    let code = PairingCode::from_user_input("7k3m-9qxz").unwrap();
    let identity = cloud
        .pair(code, Some("Workshop PC".into()), &test_key_set(), &store)
        .await
        .unwrap();
    assert_eq!(identity.device_id.as_str(), DEVICE_ID);
    // The hub got this device's public key; the private key never left.
    assert_eq!(hub.state().paired_key, Some(identity.key.public_key()));
    assert_eq!(hub.state().pair_names, [Some("Workshop PC".to_owned())]);
    // The key set is pinned, in the store too.
    assert_eq!(identity.token_keys, test_key_set());
    let stored = store.load().unwrap().unwrap();
    assert_eq!(stored.device_id, identity.device_id);
    assert_eq!(stored.token_keys, test_key_set());
    assert_eq!(stored.key.public_key(), identity.key.public_key());

    // The pinned keys verify a token the cloud signs, and refuse another signer's.
    let verifier = stored.token_verifier().unwrap();
    let now = now_secs();
    let claims = ApprovalClaims {
        token_id: TokenId::parse("tok_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap(),
        account_id: AccountId::parse("acc_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap(),
        device_id: identity.device_id.clone(),
        printer_id: PrinterId::parse(PRINTER).unwrap(),
        job_id: JobId::parse(JOB).unwrap(),
        gcode_sha256: Sha256Hex::parse(&"ab".repeat(32)).unwrap(),
        approval: Approval::Human {
            by_user: UserId::parse("usr_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap(),
            at: Timestamp::from_unix_seconds(now).unwrap(),
        },
        bed_clear: None,
        issued_at: Timestamp::from_unix_seconds(now).unwrap(),
        expires_at: Timestamp::from_unix_seconds(now + 60).unwrap(),
    };
    let token = ApprovalToken::mint(claims.clone(), &test_only_signer()).unwrap();
    assert!(token.verify(&verifier).is_ok());
    let other = TokenSigner::from_secret_bytes(KeyId::parse("test-only-1").unwrap(), &[7; 32]);
    let forged = ApprovalToken::mint(claims, &other).unwrap();
    assert!(forged.verify(&verifier).is_err());

    // A key set the bridge will not pin: an error, and the store keeps the
    // earlier identity.
    for bad in [
        TokenKeySet { keys: vec![] },
        TokenKeySet {
            keys: vec![
                test_only_signer().public_key(),
                test_only_signer().public_key(),
            ],
        },
    ] {
        hub.state().key_set = bad;
        let code = PairingCode::parse(PAIRING_CODE).unwrap();
        let err = cloud
            .pair(code, None, &test_key_set(), &store)
            .await
            .unwrap_err();
        assert!(
            matches!(err, PairError::EmptyKeySet | PairError::BadKeySet(_)),
            "{err}"
        );
        let kept = store.load().unwrap().unwrap();
        assert_eq!(kept.key.public_key(), identity.key.public_key());
    }

    // A PC name over 64 characters is refused before anything is sent.
    let requests = hub.state().requests.len();
    let code = PairingCode::parse(PAIRING_CODE).unwrap();
    let err = cloud
        .pair(code, Some("x".repeat(65)), &test_key_set(), &store)
        .await
        .unwrap_err();
    assert!(matches!(err, PairError::BadName), "{err}");
    assert_eq!(hub.state().requests.len(), requests);
}

/// Spec "Authentication and pairing", step 2: the bridge pins the key set
/// from `/devices/pair` only if it equals the set the tray read from the
/// server over the supervision channel; otherwise it stores nothing.
#[tokio::test]
async fn pairing_refuses_keys_the_tray_did_not_read() {
    let hub = FakeHub::start().await;
    let cloud = Cloud::new(hub.api()).unwrap();
    let store = MemoryKeyStore::new();
    let other = TokenSigner::from_secret_bytes(KeyId::parse("test-only-2").unwrap(), &[9; 32]);

    // The tray read another set, a smaller one, a larger one, or none: refused,
    // nothing stored.
    for expected in [
        TokenKeySet {
            keys: vec![other.public_key()],
        },
        TokenKeySet { keys: vec![] },
        TokenKeySet {
            keys: vec![test_only_signer().public_key(), other.public_key()],
        },
    ] {
        let code = PairingCode::parse(PAIRING_CODE).unwrap();
        let err = cloud.pair(code, None, &expected, &store).await.unwrap_err();
        assert!(matches!(err, PairError::KeysDiffer), "{err}");
        assert!(store.load().unwrap().is_none());
    }

    // The hub answers with two keys; the tray read the same two in another
    // order: the same set, pinned.
    let both = vec![test_only_signer().public_key(), other.public_key()];
    hub.state().key_set = TokenKeySet { keys: both.clone() };
    let reversed = TokenKeySet {
        keys: both.iter().rev().cloned().collect(),
    };
    let code = PairingCode::parse(PAIRING_CODE).unwrap();
    let identity = cloud.pair(code, None, &reversed, &store).await.unwrap();
    assert_eq!(identity.token_keys.keys, both);
    assert_eq!(store.load().unwrap().unwrap().token_keys.keys, both);
}

#[tokio::test]
async fn connect_signs_challenge() {
    let mut hub = FakeHub::start().await;
    let (cloud, _store, identity) = paired(&hub).await;
    hub.state().requests.clear();

    // challenge → signed → session token → upgrade with the token.
    let socket = cloud.connect(&identity).await.unwrap();
    let _conn = hub.next_conn().await;
    assert_eq!(hub.state().verified_signatures, 1);
    assert_eq!(
        hub.state().requests,
        [
            "POST /devices/challenge",
            "POST /devices/session",
            "GET /hub"
        ]
    );
    // The token was single use and is spent.
    assert!(hub.state().sessions.is_empty());
    drop(socket);

    // Each connection signs a fresh challenge.
    let _socket = cloud.connect(&identity).await.unwrap();
    let _conn = hub.next_conn().await;
    assert_eq!(hub.state().verified_signatures, 2);

    // Another key claiming the same device ID: the signature fails, no socket.
    let impostor = DeviceIdentity {
        device_id: identity.device_id.clone(),
        key: DeviceKey::generate().unwrap(),
        token_keys: identity.token_keys.clone(),
    };
    let err = cloud.connect(&impostor).await.unwrap_err();
    assert!(matches!(err, ConnectError::Retry(_)), "{err}");
    assert_eq!(hub.state().bad_signatures, 1);
    assert!(hub.maybe_conn(Duration::from_millis(100)).await.is_none());

    // The hub refuses an upgrade without a session token.
    let url = cloud.api().hub_url();
    let refused = tokio_tungstenite::connect_async(url.as_str()).await;
    assert!(refused.is_err());
    assert_eq!(hub.state().refused_upgrades, 1);

    // A revoked device: the link must stop, not retry.
    hub.state().revoked = true;
    let err = cloud.connect(&identity).await.unwrap_err();
    assert!(matches!(err, ConnectError::Revoked), "{err}");
}
