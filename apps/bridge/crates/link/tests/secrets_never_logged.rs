//! No secret reaches a log (CLAUDE.md rule 5): the device key, the pairing
//! code, the session token and a printer access code relayed in a command.
//! Every event of every crate is captured at TRACE level, `log` records
//! included, through a whole pair → connect → command → reconnect run.

mod support;

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use refab_link::{Cloud, Link, LinkConfig, LinkExit, MemoryKeyStore};
use refab_protocol::events::{Hello, StateSnapshot};
use refab_protocol::pairing::PairingCode;
use serde_json::json;
use support::*;

/// Collects everything the subscriber writes.
#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Capture {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

const ACCESS_CODE: &str = "acc3ss-c0de-31337";

#[tokio::test(flavor = "current_thread")]
async fn device_key_never_logged() {
    let capture = Capture::default();
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    // Everything on this thread (the whole runtime) is captured.
    let _guard = tracing::subscriber::set_default(subscriber);
    tracing_log::LogTracer::init().unwrap();

    let mut hub = FakeHub::start().await;
    let cloud = Cloud::new(hub.api()).unwrap();
    let store = Arc::new(MemoryKeyStore::new());
    let code = PairingCode::from_user_input(PAIRING_CODE).unwrap();
    tracing::info!(?code, "pairing with");
    let identity = cloud
        .pair(
            code,
            Some("Workshop PC".into()),
            &test_key_set(),
            store.as_ref(),
        )
        .await
        .unwrap();
    let secret = identity.key.to_secret_bytes();
    // Even logged on purpose, the identity shows no key.
    tracing::info!(?identity, key = %identity.key, key_debug = ?identity.key, "identity");

    let mut config = LinkConfig::new(Hello {
        bridge_version: "0.1.0-test".into(),
        os: "test".into(),
        capabilities: vec![],
    });
    config.ping_interval = Duration::from_millis(20);
    config.backoff_min = Duration::from_millis(10);
    config.backoff_max = Duration::from_millis(20);
    let handler = Arc::new(TestHandler::accepting());
    let (link, handle) = Link::new(
        cloud,
        store,
        handler.clone(),
        Arc::new(FixedSnapshot(StateSnapshot { printers: vec![] })),
        config,
    );
    let task = tokio::spawn(link.run());

    let mut conn = hub.next_conn().await;
    // A printer.add relays an access code once; a malformed one too.
    let now = now_secs();
    let add = json!({
        "v": 0, "type": "printer.add", "id": cmd_id(1), "ts": ts(now),
        "expires_at": ts(now + 60), "printer_id": PRINTER,
        "payload": {
            "name": "Ender 3", "driver": "marlin_usb",
            "connection": {"kind": "usb", "port": "COM3"},
            "access_code": ACCESS_CODE,
        },
    });
    let mut bad = add.clone();
    bad["id"] = json!(cmd_id(2));
    bad["payload"]["driver"] = json!("Not A Driver");
    conn.send(add);
    conn.send(bad);
    let mut acks = 0;
    while acks < 2 {
        if conn.recv().await["type"] == "ack" {
            acks += 1;
        }
    }
    assert_eq!(handler.seen(), [cmd_id(1)]);
    // A reconnect: a second challenge and session token.
    conn.drop_tcp();
    let mut conn = hub.next_conn().await;
    conn.recv_no_ping().await;
    handle.stop();
    assert_eq!(task.await.unwrap(), LinkExit::Stopped);

    let logs = capture.text();
    assert!(logs.contains("paired"), "the capture works:\n{logs}");
    assert!(logs.contains("connected to the hub"), "{logs}");
    assert!(logs.contains("DeviceKey(<redacted>)"), "{logs}");
    // `log` records (tungstenite) reach the capture too.
    assert!(logs.contains("Client handshake done"), "{logs}");
    let tokens = hub.state().issued_tokens.clone();
    assert_eq!(tokens.len(), 2);

    let secret_hex = hex(secret.as_ref());
    let mut forbidden = vec![
        secret_hex.clone(),
        secret_hex.to_uppercase(),
        format!("{:?}", secret.as_ref()),
        PAIRING_CODE.to_owned(),
        ACCESS_CODE.to_owned(),
    ];
    forbidden.extend(tokens);
    // The message names the index only, so a failure does not print it.
    for (i, secret) in forbidden.iter().enumerate() {
        assert!(!logs.contains(secret.as_str()), "secret #{i} was logged");
    }
}
