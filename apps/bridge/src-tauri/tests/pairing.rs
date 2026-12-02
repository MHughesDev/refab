//! Bridge pairing without typing (`bridge-hub-protocol.md`, "Authentication
//! and pairing", steps 1–2): the tray asks the server it started for a code
//! over the supervision channel and the link pairs over 127.0.0.1, pinning
//! only the key set the tray read in `ready`. Captured logs never hold the
//! code or the tray credential (CLAUDE.md rule 5).

mod support;

use std::io::Write;
use std::sync::{Arc, Mutex};

use refab_bridge::pairing::{BridgePairError, pair_bridge};
use refab_bridge::supervisor::{CodeError, Supervisor};
use refab_bridge_core::link::{DeviceKeyStore, MemoryKeyStore, PairError};
use support::*;

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn write_config(dir: &std::path::Path, json: &str) {
    std::fs::write(dir.join("fake-config.json"), json).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn bridge_pairs_with_local_server_on_loopback() {
    // Every level of every crate, for the whole test.
    let captured = Captured::default();
    let writer = captured.clone();
    tracing::subscriber::set_global_default(
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish(),
    )
    .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let sup = Supervisor::start(config(dir.path()), fast(), idle());
    let session = generation(&sup, 1).await;
    // The tray read the key set in `ready`.
    assert!(!session.ready.token_keys.keys.is_empty());
    assert!(session.ready.loopback.ip().is_loopback());

    let store = MemoryKeyStore::new();
    let identity = pair_bridge(&sup, &session, &store, Some("Workshop PC".into()))
        .await
        .unwrap();
    assert_eq!(
        identity.device_id.as_str(),
        "dev_01JD7X8K3M5N6P7Q8R9S0T1V2W"
    );
    // The key set pinned is the one the tray read from the server.
    assert_eq!(identity.token_keys, session.ready.token_keys);
    let stored = store.load().unwrap().unwrap();
    assert_eq!(stored.token_keys, session.ready.token_keys);
    assert_eq!(log(dir.path()).iter().filter(|l| *l == "paired").count(), 1);

    // Pairing again takes a new code: a code is single use.
    pair_bridge(&sup, &session, &store, None).await.unwrap();
    let codes = std::fs::read_to_string(dir.path().join("fake-codes.log")).unwrap();
    let codes: Vec<&str> = codes.lines().collect();
    assert_eq!(codes.len(), 2);
    assert_ne!(codes[0], codes[1]);
    sup.shutdown().await;

    // A server that answers pairing with a key set other than the one in
    // `ready`: refused, nothing stored.
    let other = tempfile::tempdir().unwrap();
    write_config(other.path(), r#"{"pair_keys": "other"}"#);
    let sup2 = Supervisor::start(config(other.path()), fast(), idle());
    let session2 = generation(&sup2, 1).await;
    let empty = MemoryKeyStore::new();
    let err = pair_bridge(&sup2, &session2, &empty, None)
        .await
        .unwrap_err();
    assert!(
        matches!(err, BridgePairError::Pair(PairError::KeysDiffer)),
        "{err}"
    );
    assert!(empty.load().unwrap().is_none());
    sup2.shutdown().await;

    // A server without bridge pairing codes yet (refab-api before M1-08).
    let none = tempfile::tempdir().unwrap();
    write_config(none.path(), r#"{"codes": "unavailable"}"#);
    let sup3 = Supervisor::start(config(none.path()), fast(), idle());
    let session3 = generation(&sup3, 1).await;
    let err = pair_bridge(&sup3, &session3, &empty, None)
        .await
        .unwrap_err();
    assert!(
        matches!(&err, BridgePairError::Code(CodeError::Refused(e)) if e == "unavailable"),
        "{err}"
    );
    sup3.shutdown().await;

    // Nothing secret reached a log: not the codes, not a tray credential.
    let text = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    assert!(text.contains("paired"), "the capture works: {text}");
    for code in codes {
        assert!(!text.contains(code), "a pairing code was logged");
    }
    for s in [&session, &session2, &session3] {
        assert!(
            !text.contains(s.ready.tray_credential.expose()),
            "the tray credential was logged"
        );
    }
}
