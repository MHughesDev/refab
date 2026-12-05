//! The local grant, "Claude on this PC" (W-08; ADR-0057;
//! `configuration.md`, "Agent grants").

use axum::http::{Method, StatusCode};
use refab_protocol::AgentId;
use serde_json::{Value, json};

use super::token_name;
use crate::auth::tokens;
use crate::listen::testing::{World, call};
use crate::secrets::SecretStore;

async fn tray(w: &World, method: Method, path: &str) -> (StatusCode, Value) {
    call(&w.loopback, method, path, Some(w.tray()), None).await
}

async fn stored(w: &World) -> Option<String> {
    w.secrets
        .get(&token_name())
        .await
        .unwrap()
        .map(|s| s.expose().to_owned())
}

/// Created once; like every grant it carries no scopes and no printer list
/// (its scopes are the access level's, every printer; ADR-0059); its token
/// is stored (hash and DPAPI entry) and never answered.
#[tokio::test]
async fn local_grant_created_once_with_exactly_those_scopes() {
    let logs = crate::auth::test_logs::capture();
    let w = World::new().await;

    let (status, res) = tray(&w, Method::GET, "/v1/grants/local").await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["grant"], Value::Null);

    let (status, res) = tray(&w, Method::POST, "/v1/grants/local").await;
    assert_eq!(status, StatusCode::CREATED, "{res}");
    assert_eq!(res["created"], true);
    let grant = &res["grant"];
    assert_eq!(grant["name"], "Claude on this PC");
    assert!(grant.get("scopes").is_none(), "{grant}");
    assert!(grant.get("printers").is_none(), "{grant}");
    assert_eq!(grant["kind"], "mcp");
    assert!(res.get("token").is_none(), "{res}");
    let agent = AgentId::parse(grant["agent_id"].as_str().unwrap()).unwrap();

    // The token: stored twice, as the hash and as the local entry.
    let token = stored(&w).await.expect("the local token is stored");
    assert!(token.starts_with(&format!("rfa.{agent}.")), "{token}");
    assert!(
        w.secrets
            .get(&tokens::secret_name(&agent))
            .await
            .unwrap()
            .is_some()
    );
    let secret = token.rsplit('.').next().unwrap().to_owned();
    assert!(!res.to_string().contains(&secret));
    assert!(!w.on_disk(&secret), "the token reached the data folder");

    // Again: the same grant, not a second one, and the same token.
    for _ in 0..2 {
        let (status, again) = tray(&w, Method::POST, "/v1/grants/local").await;
        assert_eq!(status, StatusCode::OK, "{again}");
        assert_eq!(again["created"], false);
        assert_eq!(again["grant"]["agent_id"], agent.as_str());
    }
    assert_eq!(stored(&w).await.as_deref(), Some(token.as_str()));
    let (_, list) = tray(&w, Method::GET, "/v1/grants").await;
    let named: Vec<_> = list["grants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|g| g["name"] == "Claude on this PC")
        .collect();
    assert_eq!(named.len(), 1, "{list}");
    assert_eq!(list["local_agent_id"], agent.as_str());
    let (_, got) = tray(&w, Method::GET, "/v1/grants/local").await;
    assert_eq!(got["grant"]["agent_id"], agent.as_str());

    // The token works as an agent's, with those scopes only.
    let (status, me) = call(&w.loopback, Method::GET, "/v1/me", Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "{me}");

    // Its token is never shown: `New token` is refused.
    let (status, res) = tray(&w, Method::POST, &format!("/v1/grants/{agent}/token")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{res}");
    assert_eq!(res["error"]["code"], "local_grant_has_no_token");
    assert_eq!(stored(&w).await.as_deref(), Some(token.as_str()));

    // A lost stored token is made again on the next request.
    w.secrets.delete(&token_name()).await.unwrap();
    let (status, _) = tray(&w, Method::POST, "/v1/grants/local").await;
    assert_eq!(status, StatusCode::OK);
    let renewed = stored(&w).await.expect("a new local token");
    assert_ne!(renewed, token);
    let (status, _) = call(&w.loopback, Method::GET, "/v1/me", Some(&token), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "the old token is refused");

    // No answer and no log held it.
    let (_, activity) = tray(&w, Method::GET, "/v1/activity?limit=200").await;
    assert!(!activity.to_string().contains(&secret));
    let renewed_secret = renewed.rsplit('.').next().unwrap();
    logs.assert_none(&[&token, &secret, &renewed, renewed_secret]);
}

/// Turning it off (or revoking it in the list) revokes the grant and
/// deletes its hash and its stored token; it can be made again.
#[tokio::test]
async fn local_grant_off_deletes_the_stored_token() {
    let w = World::new().await;
    let (status, res) = tray(&w, Method::DELETE, "/v1/grants/local").await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["revoked"], false);

    let (_, res) = tray(&w, Method::POST, "/v1/grants/local").await;
    let agent = AgentId::parse(res["grant"]["agent_id"].as_str().unwrap()).unwrap();
    let token = stored(&w).await.unwrap();

    let (status, res) = tray(&w, Method::DELETE, "/v1/grants/local").await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(res["revoked"], true);
    assert_eq!(stored(&w).await, None);
    assert!(
        w.secrets
            .get(&tokens::secret_name(&agent))
            .await
            .unwrap()
            .is_none()
    );
    let (status, _) = call(&w.loopback, Method::GET, "/v1/me", Some(&token), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (_, got) = tray(&w, Method::GET, "/v1/grants/local").await;
    assert_eq!(got["grant"], Value::Null);
    let (_, list) = tray(&w, Method::GET, "/v1/grants").await;
    assert_eq!(list["local_agent_id"], Value::Null);

    // On again: a new grant, a new token.
    let (status, res) = tray(&w, Method::POST, "/v1/grants/local").await;
    assert_eq!(status, StatusCode::CREATED, "{res}");
    let second = AgentId::parse(res["grant"]["agent_id"].as_str().unwrap()).unwrap();
    assert_ne!(second, agent);

    // Revoked from the grants list: the same clean-up.
    let (status, _) = call(
        &w.loopback,
        Method::PATCH,
        &format!("/v1/grants/{second}"),
        Some(w.tray()),
        Some(json!({"revoked": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(stored(&w).await, None);
    let (_, got) = tray(&w, Method::GET, "/v1/grants/local").await;
    assert_eq!(got["grant"], Value::Null);

    // Revoking another grant leaves the local token alone.
    tray(&w, Method::POST, "/v1/grants/local").await;
    let kept = stored(&w).await.unwrap();
    let (other, _) = w.grant(json!(["view"])).await;
    call(
        &w.loopback,
        Method::PATCH,
        &format!("/v1/grants/{other}"),
        Some(w.tray()),
        Some(json!({"revoked": true})),
    )
    .await;
    assert_eq!(stored(&w).await, Some(kept));
}

/// Tray only and human only: a phone gets `tray_only`, an agent (the local
/// grant's own token included) `human_only`; nothing changes. No tool
/// reaches it (CLAUDE.md rule 6).
#[tokio::test]
async fn local_grant_routes_are_tray_only_and_never_a_tool() {
    let w = World::new().await;
    let (_, phone) = w.pair_phone("Pixel 8").await;
    let (_, agent) = w
        .grant(json!(["view", "prepare", "print", "control"]))
        .await;
    tray(&w, Method::POST, "/v1/grants/local").await;
    let local = stored(&w).await.unwrap();
    let before = tray(&w, Method::GET, "/v1/grants").await.1;

    for method in [Method::GET, Method::POST, Method::DELETE] {
        let (status, res) = call(
            &w.lan,
            method.clone(),
            "/v1/grants/local",
            Some(&phone),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "phone {method}: {res}");
        assert_eq!(res["error"]["code"], "tray_only");
        for token in [&agent, &local] {
            let (status, res) = call(
                &w.loopback,
                method.clone(),
                "/v1/grants/local",
                Some(token),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "agent {method}: {res}");
            assert_eq!(res["error"]["code"], "human_only");
        }
        let (status, _) = call(&w.loopback, method.clone(), "/v1/grants/local", None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(tray(&w, Method::GET, "/v1/grants").await.1, before);
    assert_eq!(stored(&w).await, Some(local));

    // No tool makes, changes or reads grants.
    for def in crate::tools::registry() {
        assert!(!def.name.contains("grant"), "{}", def.name);
        assert!(!def.name.contains("claude"), "{}", def.name);
    }
}
