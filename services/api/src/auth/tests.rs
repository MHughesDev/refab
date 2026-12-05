//! Credentials: shapes, hashing, the peer rules, agent grant tokens, and
//! who is a person (safety policy, "Phone pairing and agent credentials",
//! "Human-only actions").

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use super::*;
use crate::listen::testing::{LAN_PEER, LOOPBACK_PEER, World, call};

#[test]
fn credential_shapes() {
    let secret = "ab".repeat(32);
    let ok = [
        (format!("rft.{secret}"), Kind::Tray, ""),
        (format!("rfp.pho_01ABC.{secret}"), Kind::Phone, "pho_01ABC"),
        (format!("rfa.agt_01ABC.{secret}"), Kind::Agent, "agt_01ABC"),
    ];
    for (c, kind, id) in &ok {
        let p = parse(c).unwrap_or_else(|| panic!("{c}"));
        assert_eq!((p.kind, p.id), (*kind, *id));
    }
    for bad in [
        String::new(),
        secret.clone(),
        format!("rft.{}", "ab".repeat(31)),
        format!("rft.{}", "AB".repeat(32)),
        format!("rft.x.{secret}"),
        format!("rfp.{secret}"),
        format!("rfp..{secret}"),
        format!("rfa.agt/1.{secret}"),
        format!("rfx.a.{secret}"),
        format!("rfa.a.{secret}.x"),
        format!("Bearer rft.{secret}"),
    ] {
        assert!(parse(&bad).is_none(), "{bad}");
    }
}

#[test]
fn hashes_compare_in_constant_time_and_exactly() {
    let a = sha256(b"one");
    let mut b = a;
    assert!(ct_eq(&a, &b));
    b[31] ^= 1;
    assert!(!ct_eq(&a, &b));
    assert_eq!(from_hex::<32>(&hex(&a)), Some(a));
    assert_eq!(from_hex::<32>("00"), None);
    assert_eq!(hex_bytes("0g"), None);
    assert_eq!(random_hex(SECRET_BYTES).len(), 64);
    assert_ne!(random_hex(SECRET_BYTES), random_hex(SECRET_BYTES));
}

#[test]
fn loopback_peers() {
    for ok in [
        "127.0.0.1:1",
        "127.9.9.9:1",
        "[::1]:1",
        "[::ffff:127.0.0.1]:1",
    ] {
        assert!(is_loopback_peer(Some(ok.parse().unwrap())), "{ok}");
    }
    for bad in [
        "192.168.1.50:1",
        "10.0.0.1:1",
        "[fd00::1]:1",
        "[::ffff:10.0.0.1]:1",
    ] {
        assert!(!is_loopback_peer(Some(bad.parse().unwrap())), "{bad}");
    }
    assert!(!is_loopback_peer(None));
}

/// A paired phone is a person: it reaches human-only actions (here the
/// placeholders behind the human-only gate) and its own identity is a
/// phone. An agent grant token is not: every human-only route answers it
/// `human_only`, even with every scope.
#[tokio::test]
async fn phone_credential_is_a_person_agent_token_is_not() {
    let w = World::new().await;
    let (phone_id, phone) = w.pair_phone("Pixel 8").await;
    let (agent_id, agent) = w
        .grant(json!([
            "view",
            "design",
            "prepare",
            "print",
            "control",
            "raw_gcode"
        ]))
        .await;

    let (status, me) = call(&w.lan, Method::GET, "/v1/me", Some(&phone), None).await;
    assert_eq!(status, StatusCode::OK, "{me}");
    assert_eq!(me["kind"], "person");
    assert_eq!(me["via"], "phone");
    assert_eq!(me["phone_id"], phone_id.as_str());

    let (status, me) = call(&w.loopback, Method::GET, "/v1/me", Some(&agent), None).await;
    assert_eq!(status, StatusCode::OK, "{me}");
    assert_eq!(me["kind"], "agent");
    assert_eq!(me["agent_id"], agent_id.as_str());

    let (status, me) = call(&w.loopback, Method::GET, "/v1/me", Some(w.tray()), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (me["kind"].clone(), me["via"].clone()),
        (json!("person"), json!("tray"))
    );

    let human_only: [(Method, &str, Option<Value>); 6] = [
        (Method::POST, "/v1/jobs/job_x/approve", None),
        (Method::POST, "/v1/jobs/job_x/bed-clear", None),
        (Method::POST, "/v1/kill-switch", None),
        (
            Method::PATCH,
            "/v1/settings/install",
            Some(json!({"set": {"units": "in"}})),
        ),
        (
            Method::PUT,
            "/v1/secrets/model-api-key",
            Some(json!({"value": "sk-test-1"})),
        ),
        (Method::GET, "/v1/secrets", None),
    ];
    for (method, path, body) in &human_only {
        let (status, res) = call(&w.lan, method.clone(), path, Some(&phone), body.clone()).await;
        assert!(
            // Past the human-only gate: done, or refused for the made-up
            // job or the missing body (M1-10 built the job routes).
            status.is_success()
                || status == StatusCode::NOT_FOUND
                || status == StatusCode::BAD_REQUEST,
            "phone, {method} {path}: {status} {res}"
        );
        let (status, res) = call(
            &w.loopback,
            method.clone(),
            path,
            Some(&agent),
            body.clone(),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "agent, {method} {path}: {res}"
        );
        assert_eq!(res["error"]["code"], "human_only", "{method} {path}");
    }
    // The agent may still read.
    let (status, _) = call(&w.loopback, Method::GET, "/v1/printers", Some(&agent), None).await;
    assert_eq!(status, StatusCode::OK);
}

/// Each credential works only on its own listener: the tray's and agents'
/// on loopback from a loopback peer, phones' on the local network.
#[tokio::test]
async fn credentials_only_on_their_listener() {
    let w = World::new().await;
    let (_, phone) = w.pair_phone("Pixel 8").await;
    let (_, agent) = w.grant(json!(["view"])).await;
    let tray = w.tray().to_owned();
    // A loopback-listener request from a peer that is not loopback (it
    // cannot happen on 127.0.0.1, but the rule holds anyway).
    let odd_peer = w.at(Side::Loopback, LAN_PEER);
    let lan_from_pc = w.at(Side::Lan, LOOPBACK_PEER);
    let refused = [
        (&w.lan, tray.as_str(), "tray on the LAN listener"),
        (&w.lan, agent.as_str(), "agent on the LAN listener"),
        (
            &lan_from_pc,
            tray.as_str(),
            "tray on the LAN listener from the PC",
        ),
        (&w.loopback, phone.as_str(), "phone on loopback"),
        (&odd_peer, tray.as_str(), "tray from a LAN peer"),
        (&odd_peer, agent.as_str(), "agent from a LAN peer"),
    ];
    for (router, token, what) in refused {
        let (status, res) = call(router, Method::GET, "/v1/me", Some(token), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{what}: {res}");
        assert_eq!(res["error"]["code"], "invalid_credential", "{what}");
        assert_eq!(res.as_object().unwrap().len(), 1, "{what}: {res}");
    }
    let accepted = [
        (&w.lan, phone.as_str()),
        (&lan_from_pc, phone.as_str()),
        (&w.loopback, tray.as_str()),
        (&w.loopback, agent.as_str()),
    ];
    for (router, token) in accepted {
        let (status, res) = call(router, Method::GET, "/v1/me", Some(token), None).await;
        assert_eq!(status, StatusCode::OK, "{res}");
    }
    // A made-up tray credential of the right shape is refused.
    let fake = format!("{TRAY_PREFIX}.{}", random_hex(SECRET_BYTES));
    let (status, _) = call(&w.loopback, Method::GET, "/v1/me", Some(&fake), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

/// Without supervision there is no tray credential: nothing acts as the tray.
#[tokio::test]
async fn unsupervised_server_has_no_tray() {
    let w = World::new().await;
    let creds = Arc::new(Credentials::new(
        w.pairing.phones().clone(),
        w.secrets.clone(),
    ));
    let verifier = ListenerVerifier::new(Side::Loopback, creds);
    let peer = Some(LOOPBACK_PEER.parse().unwrap());
    for bearer in [w.tray(), &format!("{TRAY_PREFIX}.{}", "0".repeat(64))] {
        assert_eq!(
            verifier.verify(Presented { bearer, peer }).await,
            Err(AuthError::Invalid("unknown credential"))
        );
    }
}

/// Creating a grant answers its token once; only its hash is stored (in
/// the secret store, never the database); no later answer holds it.
#[tokio::test]
async fn agent_token_shown_once_stored_hashed() {
    let w = World::new().await;
    let (agent_id, token) = w.grant(json!(["view", "prepare"])).await;
    assert!(token.starts_with(&format!("rfa.{agent_id}.")), "{token}");
    assert_eq!(token.len(), "rfa.".len() + agent_id.as_str().len() + 1 + 64);

    let stored = w
        .secrets
        .get(&tokens::secret_name(&agent_id))
        .await
        .unwrap()
        .expect("the hash is stored");
    assert_eq!(stored.expose(), hex(&sha256(token.as_bytes())));
    assert_ne!(stored.expose(), token);
    let secret = token.rsplit('.').next().unwrap();
    assert!(!w.on_disk(secret), "the token reached the data folder");

    // Never shown again: not in the grant list, not in a grant change, not
    // in the activity log.
    for (method, path, body) in [
        (Method::GET, "/v1/grants".to_owned(), None),
        (
            Method::PATCH,
            format!("/v1/grants/{agent_id}"),
            Some(json!({"name": "Renamed"})),
        ),
        (Method::GET, "/v1/activity".to_owned(), None),
    ] {
        let (status, res) = call(&w.loopback, method, &path, Some(w.tray()), body).await;
        assert_eq!(status, StatusCode::OK, "{path}: {res}");
        assert!(!res.to_string().contains(secret), "{path}: {res}");
    }
    // It works.
    let (status, _) = call(&w.loopback, Method::GET, "/v1/printers", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);

    // Rotating makes a new one, also stored only as a hash; the old one is
    // refused at once.
    let path = format!("/v1/grants/{agent_id}/token");
    let (status, res) = call(&w.loopback, Method::POST, &path, Some(w.tray()), None).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let new = res["token"].as_str().unwrap().to_owned();
    assert_ne!(new, token);
    let (status, _) = call(&w.loopback, Method::GET, "/v1/printers", Some(&token), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = call(&w.loopback, Method::GET, "/v1/printers", Some(&new), None).await;
    assert_eq!(status, StatusCode::OK);
    let stored = w
        .secrets
        .get(&tokens::secret_name(&agent_id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.expose(), hex(&sha256(new.as_bytes())));

    // The Assistant runs in the server: no token for its grant.
    let mut tx = w.app.db.read().await.unwrap();
    let assistant = crate::grants::list(&mut tx)
        .await
        .unwrap()
        .into_iter()
        .find(|g| g.agent_kind() == crate::principal::AgentKind::Assistant)
        .unwrap();
    tx.rollback().await.unwrap();
    let path = format!("/v1/grants/{}/token", assistant.grant.agent_id);
    let (status, res) = call(&w.loopback, Method::POST, &path, Some(w.tray()), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{res}");
    assert_eq!(res["error"]["code"], "assistant_has_no_token");
}

/// Revoking a grant refuses its token at once, and its hash is deleted.
#[tokio::test]
async fn revoked_agent_token_refused() {
    let w = World::new().await;
    let (agent_id, token) = w.grant(json!(["view"])).await;
    let (status, _) = call(&w.loopback, Method::GET, "/v1/me", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, res) = call(
        &w.loopback,
        Method::PATCH,
        &format!("/v1/grants/{agent_id}"),
        Some(w.tray()),
        Some(json!({"revoked": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["grant"]["revoked"], true);
    for path in ["/v1/me", "/v1/printers", "/healthz"] {
        let (status, res) = call(&w.loopback, Method::GET, path, Some(&token), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}: {res}");
    }
    assert!(
        w.secrets
            .get(&tokens::secret_name(&agent_id))
            .await
            .unwrap()
            .is_none(),
        "the hash is gone"
    );
    // A revoked grant gets no new token.
    let path = format!("/v1/grants/{agent_id}/token");
    let (status, res) = call(&w.loopback, Method::POST, &path, Some(w.tray()), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{res}");

    // Even if a hash were left behind, the revoked grant is refused.
    let (other_id, other) = w.grant(json!(["view"])).await;
    sqlx::query("UPDATE agent_grants SET revoked = 1 WHERE agent_id = ?")
        .bind(other_id.as_str())
        .execute(w.app.db.pool())
        .await
        .unwrap();
    let (status, res) = call(&w.loopback, Method::GET, "/v1/me", Some(&other), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
    assert_eq!(res["error"]["code"], "grant_revoked");
}

/// Pairing and removing phones and managing grants are tray only: a phone
/// gets `tray_only`, an agent `human_only`; nothing changes.
#[tokio::test]
async fn tray_only_routes_refuse_phones() {
    let w = World::new().await;
    let (phone_id, phone) = w.pair_phone("Pixel 8").await;
    let (agent_id, agent) = w
        .grant(json!(["view", "prepare", "print", "control"]))
        .await;
    let routes: Vec<(Method, String, Option<Value>)> = vec![
        (Method::POST, "/v1/pairing/qr".into(), None),
        (Method::GET, "/v1/phones".into(), None),
        (
            Method::PATCH,
            format!("/v1/phones/{phone_id}"),
            Some(json!({"name": "Mine"})),
        ),
        (Method::DELETE, format!("/v1/phones/{phone_id}"), None),
        (
            Method::POST,
            "/v1/grants".into(),
            Some(json!({"name": "Sneaky", "scopes": ["view"]})),
        ),
        (
            Method::PATCH,
            format!("/v1/grants/{agent_id}"),
            Some(json!({"scopes": ["view", "raw_gcode"]})),
        ),
        (Method::POST, format!("/v1/grants/{agent_id}/token"), None),
    ];
    let grants_before = call(&w.loopback, Method::GET, "/v1/grants", Some(w.tray()), None)
        .await
        .1;
    for (method, path, body) in &routes {
        let (status, res) = call(&w.lan, method.clone(), path, Some(&phone), body.clone()).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "phone, {method} {path}: {res}"
        );
        assert_eq!(res["error"]["code"], "tray_only", "{method} {path}");
        assert!(res["error"]["message"].as_str().unwrap().contains("tray"));
        let (status, res) = call(
            &w.loopback,
            method.clone(),
            path,
            Some(&agent),
            body.clone(),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "agent, {method} {path}: {res}"
        );
        assert_eq!(res["error"]["code"], "human_only", "{method} {path}");
    }
    // Nothing changed: the phone still works, the grants are as they were,
    // the old token still works.
    let (status, _) = call(&w.lan, Method::GET, "/v1/me", Some(&phone), None).await;
    assert_eq!(status, StatusCode::OK);
    let grants_after = call(&w.loopback, Method::GET, "/v1/grants", Some(w.tray()), None)
        .await
        .1;
    assert_eq!(grants_before, grants_after);
    let (status, _) = call(&w.loopback, Method::GET, "/v1/me", Some(&agent), None).await;
    assert_eq!(status, StatusCode::OK);
    // The refusals are in the activity log.
    let (_, log) = call(
        &w.loopback,
        Method::GET,
        "/v1/activity?limit=200",
        Some(w.tray()),
        None,
    )
    .await;
    let refused = log["activity"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["action"] == "tray_only.refused")
        .count();
    assert_eq!(refused, routes.len());
    // The tray can do each of them.
    let (status, res) = call(&w.loopback, Method::GET, "/v1/phones", Some(w.tray()), None).await;
    assert_eq!(status, StatusCode::OK, "{res}");
}

/// Credentials, tokens and codes never reach the log, at any level: the
/// code is checked here, before the redactor.
#[tokio::test]
async fn credentials_never_in_trace_logs() {
    let capture = test_logs::capture();
    let w = World::new().await;
    let payload = w.qr().await;
    let code = World::code(&payload);
    let (status, res) = call(
        &w.lan,
        Method::POST,
        "/v1/pairing/claim",
        None,
        Some(json!({"code": code, "name": "Pixel"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let phone = res["credential"].as_str().unwrap().to_owned();
    let (agent_id, agent) = w.grant(json!(["view"])).await;
    let path = format!("/v1/grants/{agent_id}/token");
    let rotated = call(&w.loopback, Method::POST, &path, Some(w.tray()), None)
        .await
        .1["token"]
        .as_str()
        .unwrap()
        .to_owned();
    for (router, token) in [
        (&w.lan, phone.as_str()),
        (&w.loopback, w.tray()),
        (&w.loopback, agent.as_str()),
        (&w.loopback, rotated.as_str()),
        (&w.lan, w.tray()),
    ] {
        let _ = call(router, Method::GET, "/v1/me", Some(token), None).await;
    }
    let logs = capture.text();
    assert!(logs.contains("phone paired"), "the capture works: {logs}");
    let tail = |s: &str| s.rsplit('.').next().unwrap().to_owned();
    capture.assert_none(&[
        &code,
        &payload,
        &tail(&phone),
        &tail(w.tray()),
        &tail(&agent),
        &tail(&rotated),
    ]);
}
