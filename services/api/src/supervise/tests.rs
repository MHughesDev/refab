//! The supervision channel (`docs/specs/supervision-channel.md`).

use refab_protocol::token::KeyAlgorithm;
use refab_protocol::{KeyId, TokenKey};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex};

use super::stubs::{FixedCode, NoHubYet};
use super::*;
use crate::auth::test_logs;

fn keys() -> TokenKeySet {
    TokenKeySet {
        keys: vec![TokenKey {
            kid: KeyId::parse("k1").unwrap(),
            alg: KeyAlgorithm::Ed25519,
            public_key: serde_json::from_value(json!("11".repeat(32))).unwrap(),
        }],
    }
}

#[test]
fn ready_message() {
    let ready = Ready {
        loopback: "127.0.0.1:47100".parse().unwrap(),
        lan: Some("192.168.1.20:47101".parse().unwrap()),
        cert_fingerprint: "ab".repeat(32),
        tray_credential: Secret::new("rft.x"),
        token_keys: keys(),
    };
    let m = ready.message();
    assert_eq!(m["type"], "ready");
    assert_eq!(m["v"], 1);
    assert_eq!(m["loopback"]["addr"], "127.0.0.1:47100");
    assert_eq!(m["lan"]["addr"], "192.168.1.20:47101");
    assert_eq!(m["cert_fingerprint"], "ab".repeat(32));
    assert_eq!(m["tray_credential"], "rft.x");
    assert_eq!(m["token_keys"]["keys"][0]["kid"], "k1");
    let no_lan = Ready { lan: None, ..ready };
    assert_eq!(no_lan.message()["lan"], Value::Null);
}

/// Requests in, answers out, one JSON object per line; `shutdown` and a
/// closed input end it.
#[tokio::test]
async fn answers_requests_line_by_line() {
    let capture = test_logs::capture();
    let code = PairingCode::parse("K7QX2M9P").unwrap();
    let expires = Timestamp::from_unix_seconds(1_790_000_600).unwrap();
    let codes: Arc<dyn BridgePairingCodes> = Arc::new(FixedCode(code.clone(), expires));

    let (mut tray_in, server_in) = duplex(1 << 20);
    let (server_out, tray_out) = duplex(1 << 20);
    let channel = Arc::new(Channel::new(server_out));
    let task = tokio::spawn(serve(BufReader::new(server_in), channel, codes));
    let mut lines = BufReader::new(tray_out).lines();

    let mut ask = async |line: &str| -> Value {
        tray_in.write_all(line.as_bytes()).await.unwrap();
        tray_in.write_all(b"\n").await.unwrap();
        let answer = lines.next_line().await.unwrap().unwrap();
        serde_json::from_str(&answer).unwrap()
    };
    let a = ask(r#"{"type":"bridge_pairing_code","id":"7"}"#).await;
    assert_eq!(
        a,
        json!({"type": "bridge_pairing_code", "id": "7", "code": "K7QX2M9P", "expires_at": expires})
    );
    let a = ask(r#"{"type":"bridge_pairing_code"}"#).await;
    assert_eq!(a["id"], Value::Null);
    let a = ask(r#"{"type":"open_the_pod_bay_doors","id":"8"}"#).await;
    assert_eq!(
        (a["error"].clone(), a["id"].clone()),
        (json!("unknown_type"), json!("8"))
    );
    for bad in [
        "not json",
        "[1,2]",
        r#"{"id":"9"}"#,
        r#"{"type":"bridge_pairing_code","id":5}"#,
    ] {
        let a = ask(bad).await;
        assert_eq!(a["type"], "error", "{bad}");
        assert_eq!(a["error"], "malformed", "{bad}");
    }
    let long = format!(
        r#"{{"type":"bridge_pairing_code","id":"{}"}}"#,
        "x".repeat(MAX_LINE)
    );
    let a = ask(&long).await;
    assert_eq!(a["error"], "malformed");
    // Still answering after a long line.
    let a = ask(r#"{"type":"bridge_pairing_code","id":"10"}"#).await;
    assert_eq!(a["code"], "K7QX2M9P");

    tray_in
        .write_all(b"{\"type\":\"shutdown\"}\n")
        .await
        .unwrap();
    assert_eq!(task.await.unwrap(), End::Shutdown);
    capture.assert_none(&["K7QX2M9P"]);

    // A closed input ends it too.
    let (tray_in, server_in) = duplex(64);
    let (server_out, _tray_out) = duplex(64);
    drop(tray_in);
    let end = serve(
        BufReader::new(server_in),
        Arc::new(Channel::new(server_out)),
        Arc::new(NoHubYet),
    )
    .await;
    assert_eq!(end, End::Closed);
}

/// Without the hub, a bridge pairing code is `unavailable`.
#[tokio::test]
async fn no_hub_yet() {
    let (mut tray_in, server_in) = duplex(4096);
    let (server_out, tray_out) = duplex(4096);
    tokio::spawn(serve(
        BufReader::new(server_in),
        Arc::new(Channel::new(server_out)),
        Arc::new(NoHubYet),
    ));
    tray_in
        .write_all(b"{\"type\":\"bridge_pairing_code\",\"id\":\"1\"}\n")
        .await
        .unwrap();
    let line = BufReader::new(tray_out)
        .lines()
        .next_line()
        .await
        .unwrap()
        .unwrap();
    let a: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(
        (a["error"].clone(), a["id"].clone()),
        (json!("unavailable"), json!("1"))
    );
    assert!(NoHubYet.token_keys().await.unwrap().keys.is_empty());
}

/// Codes with the server's Windows notifications, without a hub.
struct CodesWithNotifications(Arc<crate::notifications::Notifier>);

#[async_trait]
impl BridgePairingCodes for CodesWithNotifications {
    async fn new_code(&self) -> Result<(PairingCode, Timestamp), String> {
        Err("none".into())
    }

    fn tray_notifications(
        &self,
    ) -> Option<tokio::sync::broadcast::Receiver<crate::notifications::TrayNotification>> {
        Some(self.0.subscribe_tray())
    }
}

/// The server's Windows notifications reach the tray as `notification`
/// messages while the channel is open.
#[tokio::test]
async fn forwards_notifications_to_the_tray() {
    let notifier = Arc::new(crate::notifications::Notifier::default());
    let codes: Arc<dyn BridgePairingCodes> = Arc::new(CodesWithNotifications(notifier.clone()));
    let (mut tray_in, server_in) = duplex(1 << 20);
    let (server_out, tray_out) = duplex(1 << 20);
    let channel = Arc::new(Channel::new(server_out));
    let task = tokio::spawn(serve(BufReader::new(server_in), channel, codes));
    let mut lines = BufReader::new(tray_out).lines();
    // One request and its answer: the channel is being served.
    tray_in
        .write_all(b"{\"type\":\"bridge_pairing_code\",\"id\":\"1\"}\n")
        .await
        .unwrap();
    let answer: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(answer["error"], "unavailable");

    notifier.publish_tray(crate::notifications::TrayNotification {
        event_id: "evt_1".into(),
        title: "Bracket paused on Ender 3: the filament ran out".into(),
        detail: Some("Resuming needs a person".into()),
        kind: refab_config::NotifyEvent::NeedsAttention.into(),
    });
    let m: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
    assert_eq!(
        m,
        json!({
            "type": "notification",
            "v": 1,
            "event_id": "evt_1",
            "title": "Bracket paused on Ender 3: the filament ran out",
            "detail": "Resuming needs a person",
            "kind": "needs_attention",
        })
    );
    tray_in
        .write_all(b"{\"type\":\"shutdown\"}\n")
        .await
        .unwrap();
    assert!(matches!(task.await.unwrap(), End::Shutdown));
}
