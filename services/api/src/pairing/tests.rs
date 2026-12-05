//! Phone pairing: the QR code, the one-time code, the rate limit, listing,
//! renaming and removing phones (safety policy, "Pairing a phone").

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use super::*;
use crate::auth::test_logs;
use crate::listen::Side;
use crate::listen::testing::{FINGERPRINT, LAN_ADDR, World, call};
use crate::secrets::SecretStore;

async fn claim(router: &axum::Router, code: &str) -> (StatusCode, Value) {
    call(
        router,
        Method::POST,
        "/v1/pairing/claim",
        None,
        Some(json!({"code": code, "name": "Pixel 8"})),
    )
    .await
}

#[test]
fn payload_encoding() {
    let code = "0123456789abcdef0123456789abcdef";
    let f = "f".repeat(64);
    let p = format!("refab://pair?v=1&a=192.168.1.20:47101&c={code}&f={f}");
    assert_eq!(
        parse_payload(&p),
        Some((
            "192.168.1.20:47101".parse().unwrap(),
            code.into(),
            f.clone()
        ))
    );
    let v6 = format!("refab://pair?v=1&a=[fd12::1]:47101&c={code}&f={f}");
    assert_eq!(
        parse_payload(&v6).unwrap().0,
        "[fd12::1]:47101".parse().unwrap()
    );
    for bad in [
        format!("refab://pair?v=2&a=192.168.1.20:47101&c={code}&f={f}"),
        format!("refab://pair?a=192.168.1.20:47101&v=1&c={code}&f={f}"),
        format!("refab://pair?v=1&a=192.168.1.20:47101&c={code}&f={f}&x=1"),
        format!("refab://pair?v=1&a=192.168.1.20&c={code}&f={f}"),
        format!(
            "refab://pair?v=1&a=192.168.1.20:47101&c={}&f={f}",
            code.to_uppercase()
        ),
        format!(
            "refab://pair?v=1&a=192.168.1.20:47101&c={code}&f={}",
            "f".repeat(63)
        ),
        format!("https://pair?v=1&a=192.168.1.20:47101&c={code}&f={f}"),
    ] {
        assert!(parse_payload(&bad).is_none(), "{bad}");
    }
}

/// The QR code holds the LAN address, a fresh code and the fingerprint. The
/// code works once, for 10 minutes; a new QR code cancels an unused one;
/// used, expired and unknown codes get the same refusal.
#[tokio::test]
async fn qr_code_single_use_and_expires_in_10_min() {
    let w = World::new().await;
    let (status, res) = call(
        &w.loopback,
        Method::POST,
        "/v1/pairing/qr",
        Some(w.tray()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let payload = res["payload"].as_str().unwrap();
    let (addr, code, f) = parse_payload(payload).expect("the documented encoding");
    assert_eq!(addr, LAN_ADDR.parse().unwrap());
    assert_eq!(f, FINGERPRINT);
    assert_eq!(code.len(), 32);
    let now = w.app.clock.now().unix_seconds();
    assert_eq!(
        res["expires_at"],
        json!(from_epoch(now + 600)),
        "valid for 10 minutes"
    );

    // Once.
    let (status, first) = claim(&w.lan, &code).await;
    assert_eq!(status, StatusCode::CREATED, "{first}");
    let (used_status, used) = claim(&w.lan, &code).await;
    assert_eq!(used_status, StatusCode::FORBIDDEN);
    assert_eq!(used["error"]["code"], "invalid_code");

    // Valid until 10 minutes have passed, not after.
    let code = World::code(&w.qr().await);
    w.clock.advance(599);
    let (status, _) = claim(&w.lan, &code).await;
    assert_eq!(status, StatusCode::CREATED);
    let code = World::code(&w.qr().await);
    w.clock.advance(600);
    let (expired_status, expired) = claim(&w.lan, &code).await;

    // Unknown, and well-formed but wrong.
    let (unknown_status, unknown) = claim(&w.lan, "not-a-code").await;
    let _ = w.qr().await;
    let (wrong_status, wrong) = claim(&w.lan, &"0".repeat(32)).await;
    for (status, body) in [
        (expired_status, &expired),
        (unknown_status, &unknown),
        (wrong_status, &wrong),
    ] {
        assert_eq!((status, body), (used_status, &used), "the same refusal");
    }

    // A new QR code cancels the unused one.
    let old = World::code(&w.qr().await);
    let new = World::code(&w.qr().await);
    assert_ne!(old, new);
    let (status, res) = claim(&w.lan, &old).await;
    assert_eq!((status, &res), (used_status, &used));
    let (status, _) = claim(&w.lan, &new).await;
    assert_eq!(status, StatusCode::CREATED);

    // Two phones paired, each with its own credential.
    let (status, list) = call(&w.loopback, Method::GET, "/v1/phones", Some(w.tray()), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["phones"].as_array().unwrap().len(), 3);
}

/// Pairing happens only on the local-network listener.
#[tokio::test]
async fn claim_only_on_the_lan_listener() {
    let w = World::new().await;
    let code = World::code(&w.qr().await);
    let (status, _) = claim(&w.loopback, &code).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The code is still good on the LAN.
    let (status, _) = claim(&w.lan, &code).await;
    assert_eq!(status, StatusCode::CREATED);
    // Without a LAN listener there is no QR code.
    let p = Pairing::new(
        w.app.clock.clone(),
        w.pairing.phones().clone(),
        None,
        FINGERPRINT.into(),
    );
    assert_eq!(p.qr().unwrap_err(), QrError::LanOff);
}

/// At most 10 attempts a minute from one address and 30 in all; a valid
/// code is refused too while over the limit.
#[tokio::test]
async fn claims_are_rate_limited() {
    let w = World::new().await;
    let code = World::code(&w.qr().await);
    let attacker = w.at(Side::Lan, "192.168.1.66:4000");
    for _ in 0..MAX_PER_PEER_PER_MIN {
        let (status, _) = claim(&attacker, &"1".repeat(32)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let (status, res) = claim(&attacker, &code).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{res}");
    assert_eq!(res["error"]["code"], "rate_limited");
    // Another address is not blocked by it; after a minute the first one
    // may try again.
    let (status, _) = claim(&w.at(Side::Lan, "192.168.1.67:4000"), &"2".repeat(32)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    w.clock.advance(60);
    let (status, _) = claim(&attacker, &code).await;
    assert_eq!(status, StatusCode::CREATED);

    // 30 in all, from many addresses.
    w.clock.advance(60);
    let code = World::code(&w.qr().await);
    for i in 0..MAX_PER_MIN {
        let peer = format!("192.168.2.{}:4000", i + 1);
        let (status, _) = claim(&w.at(Side::Lan, &peer), &"3".repeat(32)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let (status, _) = claim(&w.lan, &code).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

/// A bad name is refused without using up the code.
#[tokio::test]
async fn bad_name_keeps_the_code() {
    let w = World::new().await;
    let code = World::code(&w.qr().await);
    for name in ["", "   ", &"x".repeat(65), "a\u{7}b"] {
        let (status, res) = call(
            &w.lan,
            Method::POST,
            "/v1/pairing/claim",
            None,
            Some(json!({"code": code, "name": name})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name:?}: {res}");
    }
    let (status, _) = claim(&w.lan, &code).await;
    assert_eq!(status, StatusCode::CREATED);
}

/// The tray lists phones (name, paired at, last seen) and renames them; the
/// records survive a restart (they are in the secret store).
#[tokio::test]
async fn list_rename_and_last_seen() {
    let w = World::new().await;
    let paired_at = w.app.clock.now();
    let (phone_id, phone) = w.pair_phone("Pixel 8").await;
    let (_, list) = call(&w.loopback, Method::GET, "/v1/phones", Some(w.tray()), None).await;
    let p = &list["phones"][0];
    assert_eq!(p["phone_id"], phone_id.as_str());
    assert_eq!(p["name"], "Pixel 8");
    assert_eq!(p["paired_at"], json!(paired_at));
    assert_eq!(p["last_seen"], Value::Null);
    assert!(p["user_id"].as_str().unwrap().starts_with("usr_"));
    assert_ne!(
        p["user_id"],
        json!(w.app.install.person_id),
        "its own person ID"
    );
    assert!(!list.to_string().contains(phone.rsplit('.').next().unwrap()));

    w.clock.advance(125);
    let (status, _) = call(&w.lan, Method::GET, "/v1/me", Some(&phone), None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, list) = call(&w.loopback, Method::GET, "/v1/phones", Some(w.tray()), None).await;
    let seen = list["phones"][0]["last_seen"].clone();
    assert_ne!(seen, Value::Null);

    let path = format!("/v1/phones/{phone_id}");
    let (status, res) = call(
        &w.loopback,
        Method::PATCH,
        &path,
        Some(w.tray()),
        Some(json!({"name": "  Kitchen tablet "})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["phone"]["name"], "Kitchen tablet");
    let (status, _) = call(
        &w.loopback,
        Method::PATCH,
        "/v1/phones/pho_nope",
        Some(w.tray()),
        Some(json!({"name": "x"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A new process reads the same records and accepts the same credential.
    let again = Phones::new(w.secrets.clone(), w.app.clock.clone(), Default::default());
    let list = again.list().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "Kitchen tablet");
    assert_eq!(json!(list[0].last_seen), seen);
    assert!(again.verify(&phone, None).await.is_ok());
    // What is stored is a hash, never the credential.
    let stored = w
        .secrets
        .get(&crate::secrets::SecretName::new(phones::SECRET).unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(!stored.expose().contains(phone.rsplit('.').next().unwrap()));
    assert!(
        stored
            .expose()
            .contains(&crate::auth::hex(&crate::auth::sha256(phone.as_bytes())))
    );
}

/// Removing a phone in the tray refuses its credential on the next request,
/// and nothing else.
#[tokio::test]
async fn removed_phone_refused_at_once() {
    let w = World::new().await;
    let (gone_id, gone) = w.pair_phone("Old phone").await;
    let (_, kept) = w.pair_phone("New phone").await;
    let (status, _) = call(&w.lan, Method::GET, "/v1/printers", Some(&gone), None).await;
    assert_eq!(status, StatusCode::OK);

    let path = format!("/v1/phones/{gone_id}");
    let (status, res) = call(&w.loopback, Method::DELETE, &path, Some(w.tray()), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{res}");
    for path in ["/v1/printers", "/v1/me", "/healthz"] {
        let (status, res) = call(&w.lan, Method::GET, path, Some(&gone), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}: {res}");
        assert_eq!(res.as_object().unwrap().len(), 1);
    }
    let (status, _) = call(&w.lan, Method::GET, "/v1/printers", Some(&kept), None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, list) = call(&w.loopback, Method::GET, "/v1/phones", Some(w.tray()), None).await;
    assert_eq!(list["phones"].as_array().unwrap().len(), 1);
    // Removing it again: not found.
    let (status, _) = call(&w.loopback, Method::DELETE, &path, Some(w.tray()), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // The log has the removal.
    let (_, log) = call(
        &w.loopback,
        Method::GET,
        "/v1/activity",
        Some(w.tray()),
        None,
    )
    .await;
    assert!(
        log["activity"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["action"] == "phone.removed" && e["subject"] == gone_id.as_str())
    );
}

/// The pairing code (and the QR payload holding it) never reaches the log,
/// at any level, whether the claim works or not; nor does the credential.
#[tokio::test]
async fn pairing_code_never_logged() {
    let capture = test_logs::capture();
    let w = World::new().await;
    let payload = w.qr().await;
    let code = World::code(&payload);
    let wrong = "9f".repeat(16);
    let (status, _) = claim(&w.lan, &wrong).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, res) = claim(&w.lan, &code).await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, _) = claim(&w.lan, &code).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let credential = res["credential"].as_str().unwrap();
    let logs = capture.text();
    assert!(
        logs.contains("pairing code refused"),
        "the capture works: {logs}"
    );
    capture.assert_none(&[
        &code,
        &payload,
        &wrong,
        credential.rsplit('.').next().unwrap(),
    ]);
    // Nor the activity log.
    let (_, log) = call(
        &w.loopback,
        Method::GET,
        "/v1/activity",
        Some(w.tray()),
        None,
    )
    .await;
    assert!(!log.to_string().contains(&code));
    assert!(!w.on_disk(&code));
}
