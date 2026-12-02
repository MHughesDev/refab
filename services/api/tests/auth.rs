//! Sign-in, token checks, the Assistant's grant and the human-only gate.

mod common;

use std::sync::Arc;

use axum::http::{Method, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use common::{AUDIENCE, Harness, ISSUER, TestKeys, call, claims, subject};
use refab_api::accounts;
use refab_api::auth::oidc::{OidcKeys, OidcVerifier};
use refab_api::auth::{AgentKind, Credential, TokenVerifier};
use refab_api::clock::SystemClock;
use refab_api::db::Db;
use refab_api::files::FileStore;
use refab_api::fleet::relay::NoHub;
use refab_api::secrets::EnvSecretStore;
use refab_api::state::AppState;
use refab_config::{AgentGrant, GrantScope};
use serde_json::{Value, json};

/// A router whose database is never reached: authentication fails first.
fn router_without_db(keys: &TestKeys) -> Router {
    let files = FileStore::local(
        std::env::temp_dir()
            .join("refab-auth-test")
            .to_str()
            .unwrap(),
        "http://api.refab.test",
    )
    .unwrap();
    refab_api::http::router(AppState {
        db: Db::lazy_unchecked("postgres://nobody:nothing@127.0.0.1:1/none").unwrap(),
        verifier: keys.verifier(),
        files: Arc::new(files),
        relay: Arc::new(NoHub),
        secrets: Arc::new(EnvSecretStore),
        clock: Arc::new(SystemClock),
        web_url: "https://refab.ai".into(),
    })
}

fn code(body: &Value) -> &str {
    body["error"]["code"].as_str().unwrap_or("")
}

#[tokio::test]
async fn unauthenticated_rejected() {
    let keys = TestKeys::new();
    let router = router_without_db(&keys);
    for path in [
        "/v1/me",
        "/v1/printers",
        "/v1/activity",
        "/v1/settings/account/x",
    ] {
        let (status, body) = call(&router, Method::GET, path, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(code(&body), "unauthenticated");
    }
    let (status, _) = call(&router, Method::POST, "/v1/kill-switch", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = call(&router, Method::GET, "/v1/me", Some("not-a-jwt"), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(code(&body), "invalid_token");
    // The health check is the only open route.
    let (status, _) = call(&router, Method::GET, "/healthz", None, None).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn expired_token_rejected() {
    let keys = TestKeys::new();
    let router = router_without_db(&keys);
    let mut c = claims("expired_user", json!({"sid": "s1"}));
    c["exp"] = json!(common::now() - 3600);
    c["iat"] = json!(common::now() - 7200);
    let (status, body) = call(&router, Method::GET, "/v1/me", Some(&keys.sign(&c)), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(code(&body), "token_expired");
}

#[tokio::test]
async fn tokens_with_wrong_issuer_audience_key_or_algorithm_rejected() {
    let keys = TestKeys::new();
    let other = TestKeys::new();
    let router = router_without_db(&keys);
    let session = json!({"sid": "s1"});
    let mut wrong_iss = claims("u", session.clone());
    wrong_iss["iss"] = json!("https://evil.example");
    let mut wrong_aud = claims("u", session.clone());
    wrong_aud["aud"] = json!("someone-else");
    let mut not_yet = claims("u", session.clone());
    not_yet["nbf"] = json!(common::now() + 3600);
    let mut no_exp = claims("u", session.clone());
    no_exp.as_object_mut().unwrap().remove("exp");
    let good = claims("u", session.clone());
    let cases = [
        ("wrong issuer", keys.sign(&wrong_iss)),
        ("wrong audience", keys.sign(&wrong_aud)),
        ("not valid yet", keys.sign(&not_yet)),
        ("no expiry", keys.sign(&no_exp)),
        ("someone else's key", other.sign(&good)),
        (
            "alg none",
            keys.sign_with_header(&json!({"alg": "none", "kid": common::KID}), &good),
        ),
        (
            "alg HS256",
            keys.sign_with_header(&json!({"alg": "HS256", "kid": common::KID}), &good),
        ),
        (
            "unknown kid",
            keys.sign_with_header(&json!({"alg": "EdDSA", "kid": "other"}), &good),
        ),
    ];
    for (why, token) in cases {
        let (status, body) = call(&router, Method::GET, "/v1/me", Some(&token), None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{why}: {body}");
    }
    // A valid token that is neither a session nor an agent token.
    let neither = keys.sign(&claims("u", json!({})));
    let (status, body) = call(&router, Method::GET, "/v1/me", Some(&neither), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(code(&body), "unsupported_credential");
}

#[tokio::test]
async fn oidc_discovery_and_jwks_fetched_from_issuer() {
    refab_api::install_crypto_provider();
    let keys = TestKeys::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let issuer = format!(
        "http://127.0.0.1:{}/dev",
        listener.local_addr().unwrap().port()
    );
    let jwks = serde_json::to_value(keys.jwks()).unwrap();
    let discovery = json!({"issuer": issuer, "jwks_uri": format!("{issuer}/jwks")});
    let app = Router::new()
        .route(
            "/dev/.well-known/openid-configuration",
            get(move || async move { Json(discovery) }),
        )
        .route("/dev/jwks", get(move || async move { Json(jwks) }));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let http = reqwest::Client::new();
    let verifier = OidcVerifier::new(
        &issuer,
        AUDIENCE,
        Arc::new(OidcKeys::new(&issuer, http).unwrap()),
    );
    let mut c = claims("alice", json!({"sid": "s1", "email": "a@example.com"}));
    c["iss"] = json!(issuer);
    let cred = verifier.verify(&keys.sign(&c)).await.unwrap();
    assert_eq!(
        cred,
        Credential::HumanSession {
            issuer: issuer.clone(),
            subject: "alice".into(),
            email: Some("a@example.com".into())
        }
    );
    // A public issuer must use https.
    assert!(OidcKeys::new("http://id.example.com", reqwest::Client::new()).is_err());
    let _ = ISSUER;
}

macro_rules! harness {
    () => {
        match Harness::new().await {
            Some(h) => h,
            None => return,
        }
    };
}

#[tokio::test]
async fn assistant_grant_created_per_account_with_default_scopes() {
    let h = harness!();
    let mut assistants = Vec::new();
    for tag in ["grant_a", "grant_b"] {
        let token = h.keys.human(&subject(tag));
        let (_, me1) = h.call(Method::GET, "/v1/me", Some(&token), None).await;
        // Signing in again creates nothing new.
        let (_, me2) = h.call(Method::GET, "/v1/me", Some(&token), None).await;
        assert_eq!(me1, me2);
        let (status, body) = h.call(Method::GET, "/v1/grants", Some(&token), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let grants = body["grants"].as_array().unwrap();
        assert_eq!(grants.len(), 1, "exactly one grant at sign-up: {body}");
        let g = &grants[0];
        assert_eq!(g["kind"], "assistant");
        assert_eq!(g["name"], "Refab Assistant");
        assert_eq!(
            g["scopes"],
            json!(["view", "design", "prepare", "print", "control"])
        );
        assert_eq!(g["printers"], Value::Null);
        assert_eq!(g["revoked"], false);
        assert_eq!(g["suspended"], false);
        assistants.push(g["agent_id"].as_str().unwrap().to_owned());

        let (_, log) = h
            .call(Method::GET, "/v1/activity", Some(&token), None)
            .await;
        let actions: Vec<&str> = log["activity"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["action"].as_str().unwrap())
            .collect();
        assert!(actions.contains(&"account.created"));
        assert!(actions.contains(&"grant.created"));
    }
    assert_ne!(
        assistants[0], assistants[1],
        "one Assistant grant per account"
    );
    // Never raw_gcode.
    let a = AgentGrant::refab_assistant(refab_api::ids::agent());
    assert!(!a.scopes.contains(&GrantScope::RawGcode));
}

/// Every human-only endpoint, as (method, path).
fn human_only_endpoints(
    account: &str,
    printer: &str,
    agent: &str,
) -> Vec<(Method, String, Option<Value>)> {
    let job = refab_api::ids::new_id("job");
    let device = refab_api::ids::new_id("dev");
    vec![
        (Method::POST, format!("/v1/jobs/{job}/approve"), None),
        (Method::POST, format!("/v1/jobs/{job}/deny"), None),
        (Method::POST, format!("/v1/jobs/{job}/bed-clear"), None),
        (Method::POST, format!("/v1/jobs/{job}/cancel"), None),
        (Method::POST, format!("/v1/printers/{printer}/stop"), None),
        (Method::POST, "/v1/kill-switch".into(), None),
        (
            Method::PATCH,
            format!("/v1/settings/printer/{printer}"),
            Some(json!({"set": {"approval_mode": "always_ask"}})),
        ),
        (
            Method::PATCH,
            format!("/v1/settings/account/{account}"),
            Some(json!({"set": {"units": "in"}})),
        ),
        (
            Method::POST,
            format!("/v1/settings/printer/{printer}/revert"),
            Some(json!({"to_version": 0})),
        ),
        (
            Method::PATCH,
            format!("/v1/grants/{agent}"),
            Some(json!({"scopes": ["view", "raw_gcode"]})),
        ),
        (
            Method::POST,
            "/v1/printers".into(),
            Some(json!({
                "device_id": device, "name": "X1", "driver": "bambu",
                "connection": {"kind": "network", "host": "192.168.1.20"},
                "access_code": "AGENT-SUPPLIED-CODE",
            })),
        ),
        (Method::DELETE, format!("/v1/printers/{printer}"), None),
    ]
}

#[tokio::test]
async fn human_only_endpoints_refuse_agent_credentials() {
    let h = harness!();
    let user = subject("human_only");
    let human = h.keys.human(&user);
    let (_, me) = h.call(Method::GET, "/v1/me", Some(&human), None).await;
    let account = refab_protocol::AccountId::parse(me["account_id"].as_str().unwrap()).unwrap();
    let device = h.pair_bridge(&account).await;
    let printer = h.add_printer(&human, &device, None).await;
    h.relay.take();

    // An outside MCP client with a grant on this account.
    let mut tx = h.app.db.tenant(&account).await.unwrap();
    let mcp = AgentGrant {
        name: "Claude".into(),
        ..AgentGrant::refab_assistant(refab_api::ids::agent())
    };
    accounts::insert_grant(&mut tx, &account, &mcp, AgentKind::Mcp, "mcp-client-claude")
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let agent_tokens = [
        (
            "Refab Assistant",
            h.keys.agent(&user, refab_api::auth::ASSISTANT_CLIENT_ID),
        ),
        ("MCP client", h.keys.agent(&user, "mcp-client-claude")),
    ];
    // The agent tokens are valid: they can read with their `view` scope.
    for (who, token) in &agent_tokens {
        let (status, body) = h.call(Method::GET, "/v1/printers", Some(token), None).await;
        assert_eq!(status, StatusCode::OK, "{who}: {body}");
    }

    let (_, settings_before) = h
        .call(
            Method::GET,
            &format!("/v1/settings/printer/{printer}"),
            Some(&human),
            None,
        )
        .await;
    let endpoints = human_only_endpoints(account.as_str(), printer.as_str(), mcp.agent_id.as_str());
    for (method, path, body) in &endpoints {
        for (who, token) in &agent_tokens {
            let (status, res) = h
                .call(method.clone(), path, Some(token), body.clone())
                .await;
            assert_eq!(
                status,
                StatusCode::FORBIDDEN,
                "{who} {method} {path}: {res}"
            );
            assert_eq!(code(&res), "human_only", "{who} {method} {path}");
        }
    }
    assert!(
        h.relay.take().is_empty(),
        "an agent request reached a bridge"
    );
    let (_, settings_after) = h
        .call(
            Method::GET,
            &format!("/v1/settings/printer/{printer}"),
            Some(&human),
            None,
        )
        .await;
    assert_eq!(settings_before, settings_after, "an agent changed settings");
    let (_, grants) = h.call(Method::GET, "/v1/grants", Some(&human), None).await;
    assert!(
        !grants.to_string().contains("raw_gcode"),
        "an agent widened a grant"
    );

    // Every refusal is in the activity log.
    let (_, log) = h
        .call(Method::GET, "/v1/activity?limit=500", Some(&human), None)
        .await;
    let refusals = log["activity"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["action"] == "human_only.refused" && e["actor_kind"] == "agent")
        .count();
    assert_eq!(refusals, endpoints.len() * agent_tokens.len());

    // The same endpoints accept the person's own session (they may still
    // answer "not yet built" or a validation error, never 401/403).
    for (method, path, body) in &endpoints {
        let (status, res) = h
            .call(method.clone(), path, Some(&human), body.clone())
            .await;
        assert!(
            status != StatusCode::UNAUTHORIZED && status != StatusCode::FORBIDDEN,
            "human {method} {path}: {status} {res}"
        );
    }
}

#[tokio::test]
async fn agent_without_grant_or_revoked_is_refused() {
    let h = harness!();
    let user = subject("nogrant");
    let human = h.keys.human(&user);
    let (status, _) = h.call(Method::GET, "/v1/me", Some(&human), None).await;
    assert_eq!(status, StatusCode::OK);
    let stranger = h.keys.agent(&user, "unknown-client");
    let (status, body) = h
        .call(Method::GET, "/v1/printers", Some(&stranger), None)
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, "no_agent_grant")
    );
    // An agent for a person who never signed up.
    let orphan = h.keys.agent(&subject("nobody"), "mcp");
    let (status, body) = h
        .call(Method::GET, "/v1/printers", Some(&orphan), None)
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::UNAUTHORIZED, "no_account")
    );

    // The person revokes the Assistant: its token stops working.
    let (_, grants) = h.call(Method::GET, "/v1/grants", Some(&human), None).await;
    let agent = grants["grants"][0]["agent_id"].as_str().unwrap().to_owned();
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("/v1/grants/{agent}"),
            Some(&human),
            Some(json!({"revoked": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let assistant = h.keys.agent(&user, refab_api::auth::ASSISTANT_CLIENT_ID);
    let (status, body) = h
        .call(Method::GET, "/v1/printers", Some(&assistant), None)
        .await;
    assert_eq!(
        (status, code(&body)),
        (StatusCode::FORBIDDEN, "grant_revoked")
    );
}
