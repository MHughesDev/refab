//! Pairing codes, pairing, and secrets kept out of the logs.

use std::io::Write;
use std::sync::{Arc, Mutex, OnceLock};

use axum::http::StatusCode;
use refab_protocol::commands::{Connection, PrinterAdd};
use refab_protocol::pairing::{DevicePublicKey, PairResponse};
use refab_protocol::{CommandBody, DriverName, Secret};
use serde_json::{Value, json};

use super::{FakeBridge, H};
use crate::hub::codes::{CODE_LIFETIME_SECS, MAX_FAILED_ATTEMPTS};
use crate::hub::{ApprovalKey, BridgePairingCodes, TokenKeySource};

const CROCKFORD: &str = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn pair_body(code: &str) -> Value {
    let key = FakeBridge::new_key();
    json!({
        "code": code,
        "public_key": DevicePublicKey::from_bytes(key.verifying_key().to_bytes()).to_string(),
    })
}

#[tokio::test]
async fn pairing_code_8_chars_valid_10_min() {
    let h = H::new().await;
    let issued = h.hub.issue().unwrap();
    let code = issued.code.expose().to_owned();
    assert_eq!(code.len(), 8);
    assert!(code.chars().all(|c| CROCKFORD.contains(c)), "{code}");
    assert_eq!(
        issued.expires_at,
        super::t0().checked_add_seconds(600).unwrap()
    );
    assert_eq!(CODE_LIFETIME_SECS, 600);
    // Codes differ.
    let other = h.hub.issue().unwrap();
    assert_ne!(other.code.expose(), code);

    // Valid until the last second of its 10 minutes.
    h.clock.advance(599);
    let (status, body) = h.post("/devices/pair", pair_body(&code)).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // At 10 minutes it is gone.
    h.clock.advance(1);
    let (status, body) = h
        .post("/devices/pair", pair_body(other.code.expose()))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, json!({"error": "invalid_code"}));
}

#[tokio::test]
async fn pairing_code_single_use() {
    let h = H::new().await;
    let code = h.hub.issue().unwrap().code.expose().to_owned();

    // A bad public key is refused before the code is used up.
    let mut weak = [0u8; 32];
    weak[0] = 1;
    let (status, body) = h
        .post(
            "/devices/pair",
            json!({"code": code, "public_key": DevicePublicKey::from_bytes(weak).to_string()}),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, json!({"error": "malformed"}));

    let (status, _) = h.post("/devices/pair", pair_body(&code)).await;
    assert_eq!(status, StatusCode::OK);

    // Used, unknown and expired codes get the same answer.
    let (used_status, used) = h.post("/devices/pair", pair_body(&code)).await;
    let unknown_code = if code == "7K3M9QXZ" {
        "7K3M9QXY"
    } else {
        "7K3M9QXZ"
    };
    let (unknown_status, unknown) = h.post("/devices/pair", pair_body(unknown_code)).await;
    let expiring = h.hub.issue().unwrap();
    h.clock.advance(CODE_LIFETIME_SECS);
    let (expired_status, expired) = h
        .post("/devices/pair", pair_body(expiring.code.expose()))
        .await;
    for (status, body) in [
        (used_status, &used),
        (unknown_status, &unknown),
        (expired_status, &expired),
    ] {
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body, &json!({"error": "invalid_code"}));
    }

    // A body that does not parse is `malformed`.
    let (status, body) = h.post("/devices/pair", json!({"code": "short"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, json!({"error": "malformed"}));
    assert_eq!(h.hub.codes.outstanding(), 0);
}

#[tokio::test]
async fn pair_returns_device_id_and_token_keys() {
    let h = H::new().await;
    let code = h.hub.issue().unwrap();
    let key = FakeBridge::new_key();
    let public = DevicePublicKey::from_bytes(key.verifying_key().to_bytes()).to_string();
    let (status, body) = h
        .post(
            "/devices/pair",
            json!({"code": code.code.expose(), "public_key": public, "name": "Workshop PC"}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let answer: PairResponse = serde_json::from_value(body.clone()).unwrap();
    assert!(answer.device_id.as_str().starts_with("dev_"));

    // The key set: the server's own signing key, the one in the secret store
    // and the one the tray reads (TokenKeySource), and pinnable.
    assert_eq!(answer.token_keys, h.hub.token_keys());
    let stored = ApprovalKey::load_or_create(h.secrets.as_ref())
        .await
        .unwrap();
    assert_eq!(answer.token_keys, stored.token_keys());
    assert_eq!(answer.token_keys.keys.len(), 1);
    assert!(answer.token_keys.verifier().is_ok());
    assert_eq!(answer.token_keys.keys[0].kid, *h.hub.approval_key().kid());
    // Only public keys and the device ID: no shared secret.
    let obj = body.as_object().unwrap();
    assert_eq!(obj.len(), 2, "{body}");

    // The device is stored with its public key and name.
    let (name, stored_key, revoked): (String, String, Option<i64>) =
        sqlx::query_as("SELECT name, public_key, revoked_at FROM devices WHERE device_id = ?")
            .bind(answer.device_id.as_str())
            .fetch_one(h.db.pool())
            .await
            .unwrap();
    assert_eq!(name, "Workshop PC");
    assert_eq!(stored_key, public);
    assert_eq!(revoked, None);
}

#[tokio::test]
async fn pairing_is_rate_limited() {
    let h = H::new().await;
    let good = h.hub.issue().unwrap();
    for _ in 0..MAX_FAILED_ATTEMPTS {
        let (status, _) = h.post("/devices/pair", pair_body("00000000")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let (status, body) = h.post("/devices/pair", pair_body(good.code.expose())).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body, json!({"error": "rate_limited"}));
    // After the minute, the good code still works.
    h.clock.advance(60);
    let (status, _) = h.post("/devices/pair", pair_body(good.code.expose())).await;
    assert_eq!(status, StatusCode::OK);
}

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

/// Every TRACE record of this test binary, unredacted. A process-wide
/// subscriber: a thread-local one misses records whose callsites other
/// tests, running at the same time, registered first.
fn captured_logs() -> Captured {
    static LOGS: OnceLock<Captured> = OnceLock::new();
    LOGS.get_or_init(|| {
        let logs = Captured::default();
        let writer = logs.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::set_global_default(subscriber)
            .expect("no other global subscriber in the unit tests");
        logs
    })
    .clone()
}

/// Every TRACE record, unredacted, while a code is issued and used, a
/// session token is issued and used, and a printer access code is relayed
/// in `printer.add`: none of them is logged, and the access code is not in
/// the hub's records either.
#[tokio::test]
async fn pairing_code_and_session_token_never_logged() {
    let logs = captured_logs();

    let h = H::new().await;
    let issued = h.hub.issue().unwrap();
    let code = issued.code.expose().to_owned();
    tracing::debug!(?issued, "issued (Debug shows no code)");
    let key = FakeBridge::new_key();
    let (status, body) = h
        .post(
            "/devices/pair",
            json!({
                "code": code,
                "public_key": DevicePublicKey::from_bytes(key.verifying_key().to_bytes()).to_string(),
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    // A wrong and a used code are logged as refusals, never as text.
    let _ = h.post("/devices/pair", pair_body(&code)).await;
    let bridge = FakeBridge {
        key,
        device_id: serde_json::from_value(body["device_id"].clone()).unwrap(),
    };
    let token = h.session_token(&bridge).await;
    let mut client = h.connect_with_token(&token).await;
    client.hello().await;
    client.snapshot(&[]).await;
    let _sync = client.command().await;

    // A printer access code relayed in `printer.add`.
    let access_code = "ACCESS-7f3e9c21d4";
    let printer = h.add_printer(&bridge.device_id).await;
    h.hub
        .dispatch(
            &bridge.device_id,
            Some(&printer),
            CommandBody::PrinterAdd(PrinterAdd {
                name: "X1".into(),
                driver: DriverName::parse("bambu_lan").unwrap(),
                connection: Connection::Network {
                    host: "192.168.1.30".into(),
                    port: None,
                },
                access_code: Some(Secret::new(access_code)),
                discovery_key: None,
            }),
            None,
        )
        .await
        .unwrap();
    let relayed = client.command().await;
    let CommandBody::PrinterAdd(add) = relayed.body() else {
        panic!("expected printer.add");
    };
    assert_eq!(add.access_code.as_ref().unwrap().expose(), access_code);
    client
        .ack(&relayed, refab_protocol::AckStatus::Accepted)
        .await;
    let id = relayed.id().clone();
    h.until(async || h.command_status(&id).await.as_deref() == Some("accepted"))
        .await;
    // Every column of every record, as text.
    let rows: Vec<(String,)> = sqlx::query_as(
        "SELECT concat_ws('|', command_id, device_id, printer_id, type, ts, expires_at, status,
                reason, acked_at, not_delivered_at, result, result_code, finished_at)
         FROM hub_commands",
    )
    .fetch_all(h.db.pool())
    .await
    .unwrap();
    assert!(!rows.is_empty());
    assert!(!format!("{rows:?}").contains(access_code));

    let text = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    assert!(!text.contains(access_code), "the access code was logged");
    assert!(text.contains("bridge paired"), "logs were captured: {text}");
    assert!(!text.contains(&code), "the pairing code was logged");
    assert!(!text.contains(&token), "the session token was logged");
}
