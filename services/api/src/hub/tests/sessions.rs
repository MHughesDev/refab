//! Device auth, sessions, presence, heartbeat and the loopback rule.

use std::net::SocketAddr;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use futures_util::{SinkExt, StreamExt};
use refab_protocol::events::{Ping, PrinterState, PrinterStateChanged};
use refab_protocol::pairing::Challenge;
use refab_protocol::{BridgeBody, CommandBody, HubMessage};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

use super::{FakeBridge, H, LAN, LOOPBACK, call, snapshot_of};
use crate::activity;
use crate::hub::routes::is_loopback_peer;
use crate::hub::{DispatchError, routes};
use crate::principal::{Person, PersonVia};

async fn challenge(h: &H, bridge: &FakeBridge) -> Challenge {
    let (status, body) = h
        .post("/devices/challenge", json!({"device_id": bridge.device_id}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    Challenge::parse(body["challenge"].as_str().unwrap()).unwrap()
}

async fn session(h: &H, device: &FakeBridge, c: &Challenge, sig: String) -> (StatusCode, Value) {
    h.post(
        "/devices/session",
        json!({"device_id": device.device_id, "challenge": c, "signature": sig}),
    )
    .await
}

#[tokio::test]
async fn connect_requires_valid_challenge_signature() {
    let h = H::new().await;
    let a = h.pair().await;
    let b = h.pair().await;

    // Signed with another key: bad_signature, and the challenge is used up.
    let c = challenge(&h, &a).await;
    let impostor = FakeBridge {
        key: FakeBridge::new_key(),
        device_id: a.device_id.clone(),
    };
    let (status, body) = session(&h, &a, &c, impostor.sign(&c)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({"error": "bad_signature"}));
    let (status, body) = session(&h, &a, &c, a.sign(&c)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({"error": "challenge_invalid"}));

    // A's challenge is not B's, and naming B does not use it up.
    let c = challenge(&h, &a).await;
    let (status, body) = session(&h, &b, &c, b.sign(&c)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({"error": "challenge_invalid"}));
    let (status, _) = session(&h, &a, &c, a.sign(&c)).await;
    assert_eq!(status, StatusCode::OK);

    // A challenge is valid 60 s.
    let c = challenge(&h, &a).await;
    h.clock.advance(60);
    let (status, body) = session(&h, &a, &c, a.sign(&c)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body, json!({"error": "challenge_invalid"}));

    // An unknown device gets `revoked`.
    let stranger = FakeBridge {
        key: FakeBridge::new_key(),
        device_id: crate::ids::device(),
    };
    let (status, body) = h
        .post(
            "/devices/challenge",
            json!({"device_id": stranger.device_id}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, json!({"error": "revoked"}));

    // A session token is single use and valid 60 s.
    let token = h.session_token(&a).await;
    assert_eq!(token.len(), 64);
    assert!(h.hub.accept_session_token(&token).await.is_some());
    assert!(h.hub.accept_session_token(&token).await.is_none());
    let token = h.session_token(&a).await;
    h.clock.advance(60);
    assert!(h.hub.accept_session_token(&token).await.is_none());
    assert!(h.hub.accept_session_token("nonsense").await.is_none());

    // Over a real loopback socket: no token, a bad or used token are 401;
    // a fresh one upgrades and the session is live.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = routes(h.hub.clone());
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap();
    });
    async fn upgrade(
        addr: SocketAddr,
        token: Option<&str>,
    ) -> Result<tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>, u16> {
        let mut req = format!("ws://{addr}/hub").into_client_request().unwrap();
        if let Some(t) = token {
            req.headers_mut().insert(
                "authorization",
                HeaderValue::from_str(&format!("Bearer {t}")).unwrap(),
            );
        }
        let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        match tokio_tungstenite::client_async(req, tcp).await {
            Ok((ws, _)) => Ok(ws),
            Err(tokio_tungstenite::tungstenite::Error::Http(res)) => Err(res.status().as_u16()),
            Err(e) => panic!("{e}"),
        }
    }
    assert_eq!(upgrade(addr, None).await.err(), Some(401));
    assert_eq!(upgrade(addr, Some("nonsense")).await.err(), Some(401));
    let token = h.session_token(&a).await;
    let mut ws = upgrade(addr, Some(&token)).await.expect("upgraded");
    assert_eq!(upgrade(addr, Some(&token)).await.err(), Some(401));
    let hello = refab_protocol::BridgeMessage::new(
        super::evt_id(),
        super::t0(),
        None,
        BridgeBody::Hello(refab_protocol::events::Hello {
            bridge_version: "0.0.0".into(),
            os: "test".into(),
            capabilities: vec![],
        }),
    )
    .unwrap();
    ws.send(Message::text(serde_json::to_string(&hello).unwrap()))
        .await
        .unwrap();
    let ping = refab_protocol::BridgeMessage::new(
        super::evt_id(),
        super::t0(),
        None,
        BridgeBody::Ping(Ping {}),
    )
    .unwrap();
    ws.send(Message::text(serde_json::to_string(&ping).unwrap()))
        .await
        .unwrap();
    let pong = loop {
        match ws.next().await.unwrap().unwrap() {
            Message::Text(t) => break serde_json::from_str::<HubMessage>(t.as_str()).unwrap(),
            _ => continue,
        }
    };
    assert!(matches!(pong, HubMessage::Pong(_)));
    assert!(h.hub.is_online(&a.device_id));
}

#[tokio::test]
async fn revoked_device_closed_and_refused() {
    let h = H::new().await;
    let a = h.pair().await;
    let mut client = h.online(&a, &[]).await;
    let early_challenge = challenge(&h, &a).await;
    let early_token = h.session_token(&a).await;

    // Tray-only: a phone cannot remove it.
    let phone = Person::new(
        PersonVia::Phone("pho_1".into()),
        h.install.person_id.clone(),
    );
    let err = h.hub.remove_device(&phone, &a.device_id).await.unwrap_err();
    assert_eq!(err.code(), "tray_only");
    assert!(h.hub.is_online(&a.device_id));

    let tray = Person::new(PersonVia::Tray, h.install.person_id.clone());
    h.hub.remove_device(&tray, &a.device_id).await.unwrap();
    assert!(client.closed().await, "the session is closed");
    assert!(!h.hub.is_online(&a.device_id));
    assert!(!h.db_online(&a.device_id).await);
    assert!(matches!(
        h.hub
            .dispatch(
                &a.device_id,
                None,
                CommandBody::DiscoveryScan(Default::default()),
                None
            )
            .await,
        Err(DispatchError::NotConnected)
    ));

    // Refused from now on: a new challenge, an earlier challenge, an earlier
    // session token.
    let (status, body) = h
        .post("/devices/challenge", json!({"device_id": a.device_id}))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, json!({"error": "revoked"}));
    let (status, body) = session(&h, &a, &early_challenge, a.sign(&early_challenge)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body, json!({"error": "revoked"}));
    assert!(h.hub.accept_session_token(&early_token).await.is_none());

    // Recorded; a second removal finds nothing.
    let mut tx = h.db.read().await.unwrap();
    let entries = activity::recent(&mut tx, 50).await.unwrap();
    tx.rollback().await.unwrap();
    let entry = serde_json::to_value(&entries).unwrap();
    assert!(
        entry
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["action"] == "bridge.removed" && e["subject"] == a.device_id.as_str()),
        "{entry}"
    );
    assert_eq!(
        h.hub
            .remove_device(&tray, &a.device_id)
            .await
            .unwrap_err()
            .code(),
        "not_found"
    );
}

#[tokio::test]
async fn session_bound_to_device() {
    let h = H::new().await;
    let a = h.pair().await;
    let b = h.pair().await;
    let pa = h.add_printer(&a.device_id).await;
    let pb = h.add_printer(&b.device_id).await;

    // A's token proves A, bound to this install.
    let token = h.session_token(&a).await;
    let grant = h.hub.accept_session_token(&token).await.unwrap();
    assert_eq!(grant.device_id(), &a.device_id);
    assert_eq!(grant.account_id(), &h.install.install_id);

    let mut ca = h.online(&a, std::slice::from_ref(&pa)).await;
    let sessions = h.hub.sessions();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].device_id, a.device_id);
    assert_eq!(sessions[0].account_id, h.install.install_id);

    // A cannot report about B's printer, in a snapshot or a state change.
    ca.send(
        None,
        BridgeBody::StateSnapshot(snapshot_of(
            &[pa.clone(), pb.clone()],
            PrinterState::Printing,
        )),
    )
    .await;
    ca.send(
        Some(pb.clone()),
        BridgeBody::PrinterState(PrinterStateChanged {
            state: PrinterState::Busy,
            job_id: None,
        }),
    )
    .await;
    // A later message about A's own printer: once it is in, so is the above.
    ca.send(
        Some(pa.clone()),
        BridgeBody::PrinterState(PrinterStateChanged {
            state: PrinterState::Busy,
            job_id: None,
        }),
    )
    .await;
    h.until(async || h.shadow_kind(&pa).await.as_deref() == Some("busy"))
        .await;
    assert_eq!(h.shadow_kind(&pb).await, None);

    // A command for B never goes down A's session; A cannot ack B's command.
    assert!(matches!(
        h.hub
            .dispatch(
                &b.device_id,
                Some(&pb),
                CommandBody::JobPause(job_ref()),
                None
            )
            .await,
        Err(DispatchError::NotConnected)
    ));
    let mut cb = h.online(&b, std::slice::from_ref(&pb)).await;
    let sent = h
        .hub
        .dispatch(
            &b.device_id,
            Some(&pb),
            CommandBody::JobPause(job_ref()),
            None,
        )
        .await
        .unwrap();
    let cmd = cb.command().await;
    assert_eq!(cmd.id(), &sent.command_id);
    assert!(ca.quiet_for(100).await, "A's session saw B's command");
    ca.ack(&cmd, refab_protocol::AckStatus::Accepted).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        h.command_status(&sent.command_id).await.as_deref(),
        Some("sent")
    );
    cb.ack(&cmd, refab_protocol::AckStatus::Accepted).await;
    h.until(async || h.command_status(&sent.command_id).await.as_deref() == Some("accepted"))
        .await;
}

#[tokio::test]
async fn one_session_per_bridge() {
    let h = H::new().await;
    let a = h.pair().await;
    let mut first = h.online(&a, &[]).await;
    let first_id = h.hub.sessions()[0].session_id;
    let _second = h.online(&a, &[]).await;
    assert!(first.closed().await, "the earlier session is closed");
    let sessions = h.hub.sessions();
    assert_eq!(sessions.len(), 1);
    assert_ne!(sessions[0].session_id, first_id);
    // The earlier session ending does not take the device offline.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(h.hub.is_online(&a.device_id));
    assert!(h.db_online(&a.device_id).await);
}

fn job_ref() -> refab_protocol::commands::JobRef {
    refab_protocol::commands::JobRef {
        job_id: refab_protocol::JobId::parse(&crate::ids::new_id("job")).unwrap(),
    }
}

#[tokio::test]
async fn hello_must_come_first() {
    let h = H::new().await;
    let a = h.pair().await;
    let mut client = h.connect(&a).await;
    client.send(None, BridgeBody::Ping(Ping {})).await;
    assert!(client.closed().await);
    h.until(async || !h.hub.is_online(&a.device_id)).await;
}

#[tokio::test]
async fn pong_carries_server_time() {
    let h = H::new().await;
    let a = h.pair().await;
    let mut client = h.online(&a, &[]).await;
    h.clock.advance(5);
    let ping = client.send(None, BridgeBody::Ping(Ping {})).await;
    let Some(HubMessage::Pong(pong)) = client.next().await else {
        panic!("expected a pong");
    };
    let refab_protocol::envelope::PongBody::Pong(body) = pong.body;
    assert_eq!(
        body.server_time,
        super::t0().checked_add_seconds(5).unwrap()
    );
    assert_eq!(&body.ping_id, ping.id());
    assert!(pong.id.as_str().starts_with("hub_"), "{}", pong.id);
    assert_eq!(pong.ts, body.server_time);
}

#[tokio::test]
async fn offline_after_60s_silence() {
    let h = H::new().await;
    let a = h.pair().await;
    let mut client = h.online(&a, &[]).await;
    assert!(h.db_online(&a.device_id).await);

    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(59)).await;
    tokio::task::yield_now().await;
    assert!(h.hub.is_online(&a.device_id), "online at 59 s");

    // Traffic restarts the 60 s.
    client.send(None, BridgeBody::Ping(Ping {})).await;
    assert!(matches!(client.next().await, Some(HubMessage::Pong(_))));
    tokio::time::advance(Duration::from_secs(59)).await;
    tokio::task::yield_now().await;
    assert!(h.hub.is_online(&a.device_id), "online 59 s after the ping");

    tokio::time::advance(Duration::from_secs(2)).await;
    for _ in 0..100 {
        if !h.hub.is_online(&a.device_id) {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(
        !h.hub.is_online(&a.device_id),
        "offline after 60 s of silence"
    );
    tokio::time::resume();
    assert!(client.closed().await);
    h.until(async || !h.db_online(&a.device_id).await).await;
}

#[tokio::test]
async fn hub_listens_on_loopback_only() {
    let h = H::new().await;
    let paths = [
        (Method::POST, "/devices/pair"),
        (Method::POST, "/devices/challenge"),
        (Method::POST, "/devices/session"),
        (Method::GET, "/hub"),
    ];
    for peer in [
        LAN,
        "8.8.8.8:443",
        "[fd00::5]:1",
        "10.0.0.2:9",
        "[::ffff:192.168.1.2]:1",
    ] {
        let router = h.router_at(peer);
        for (method, path) in &paths {
            let (status, _) = call(&router, method.clone(), path, Some(json!({}))).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{peer} {path}");
        }
    }
    // No known peer: refused too.
    let bare = routes(h.hub.clone());
    for (method, path) in &paths {
        let (status, _) = call(&bare, method.clone(), path, Some(json!({}))).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "no peer {path}");
    }
    // Loopback reaches the handlers (which then refuse the empty request).
    for peer in [LOOPBACK, "[::1]:5", "[::ffff:127.0.0.1]:5"] {
        let router = h.router_at(peer);
        let (status, body) = call(&router, Method::POST, "/devices/pair", Some(json!({}))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{peer}");
        assert_eq!(body, json!({"error": "malformed"}));
        let (status, _) = call(&router, Method::GET, "/hub", None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{peer}");
    }
    // A browser on the PC (an Origin header) is refused.
    let req = axum::http::Request::builder()
        .method(Method::POST)
        .uri("/devices/pair")
        .header("origin", "http://evil.example")
        .body(axum::body::Body::from("{}"))
        .unwrap();
    let res = tower::ServiceExt::oneshot(h.router_at(LOOPBACK), req)
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    assert!(is_loopback_peer(Some(LOOPBACK.parse().unwrap())));
    assert!(!is_loopback_peer(Some(LAN.parse().unwrap())));
    assert!(!is_loopback_peer(None));
}

/// The server as `main` builds it: the hub is the relay, and the hub's
/// routes are in the server's router, for loopback peers only.
#[tokio::test]
async fn server_wires_the_hub() {
    let dir = super::TempDir::new();
    let config = crate::app_config::AppConfig {
        data_dir: dir.0.clone(),
        listen_addr: "127.0.0.1:0".parse().unwrap(),
    };
    let (state, hub) = crate::build_server(&config).await.unwrap();
    let device = {
        let mut tx = state.db.write().await.unwrap();
        let d = crate::fleet::create_device(&mut tx, "PC", None)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        d
    };
    assert_eq!(
        state
            .relay
            .send(
                &device,
                None,
                CommandBody::DiscoveryScan(Default::default())
            )
            .await,
        Err(crate::fleet::relay::RelayError::NotConnected)
    );
    assert!(
        !crate::hub::TokenKeySource::token_keys(hub.as_ref())
            .keys
            .is_empty()
    );
    let router = crate::router_with_hub(state, hub);
    let at = |peer: &str| {
        router
            .clone()
            .layer(axum::extract::connect_info::MockConnectInfo(
                peer.parse::<SocketAddr>().unwrap(),
            ))
    };
    let (status, body) = call(
        &at(LOOPBACK),
        Method::POST,
        "/devices/pair",
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body, json!({"error": "malformed"}));
    let (status, _) = call(&at(LAN), Method::POST, "/devices/pair", Some(json!({}))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The API's own routes are still there.
    let (status, _) = call(&at(LOOPBACK), Method::GET, "/healthz", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
