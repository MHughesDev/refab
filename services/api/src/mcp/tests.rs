//! The MCP server's tests (mcp-tools spec, "Transports"; M3-01's "Done
//! when"). The loopback and local-network routers are the ones the real
//! listeners serve (`listen::app` with the Device Hub); credentials are
//! minted per test, nothing secret is committed.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use refab_protocol::{AgentId, Secret};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tower::ServiceExt;

use super::stdio::{Launcher, NOT_RUNNING, REFUSED};
use crate::listen::testing::{LAN_PEER, LOOPBACK_PEER, TempDir, World, call};
use crate::listen::{Side, app};
use crate::secrets::{SecretName, SecretStore};
use crate::tools;

/// The routers both listeners serve, with the hub (as in production).
struct Mcp {
    w: World,
    loopback: Router,
    lan: Router,
    _hub: Arc<crate::hub::Hub>,
}

impl Mcp {
    async fn new() -> Mcp {
        let w = World::new().await;
        let hub = crate::hub::Hub::start(&w.app).await.expect("hub starts");
        let at = |side, peer: &str| {
            app(side, &w.app, Some(&hub), w.creds.clone(), w.pairing.clone())
                .layer(MockConnectInfo(peer.parse::<SocketAddr>().unwrap()))
        };
        let loopback = at(Side::Loopback, LOOPBACK_PEER);
        let lan = at(Side::Lan, LAN_PEER);
        Mcp {
            w,
            loopback,
            lan,
            _hub: hub,
        }
    }

    /// The loopback router as a client at `peer` reaches it.
    async fn loopback_from(&self, peer: &str) -> Router {
        app(
            Side::Loopback,
            &self.w.app,
            Some(&self._hub),
            self.w.creds.clone(),
            self.w.pairing.clone(),
        )
        .layer(MockConnectInfo(peer.parse::<SocketAddr>().unwrap()))
    }

    async fn grant(&self, scopes: Value) -> (AgentId, String) {
        self.w.grant(scopes).await
    }

    async fn tray(&self, method: Method, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        call(&self.w.loopback, method, path, Some(self.w.tray()), body).await
    }

    /// The install's agent access level, set by a person in the tray
    /// (ADR-0059).
    async fn set_access(&self, level: &str) {
        let (status, res) = self
            .tray(
                Method::PUT,
                "/v1/agents/access",
                Some(json!({ "access": level })),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{res}");
        assert_eq!(res["access"], level);
    }
}

/// The registry's tools the level holds, in order.
fn listed_under(level: refab_config::AgentAccess) -> Vec<&'static str> {
    tools::registry()
        .iter()
        .filter(|d| level.allows(d.scope))
        .map(|d| d.name)
        .collect()
}

/// A JSON-RPC request.
fn rpc(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

fn initialize() -> Value {
    rpc(
        1,
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "test-agent", "version": "1.0"}
        }),
    )
}

fn tool_call(id: u64, name: &str, arguments: Value) -> Value {
    rpc(
        id,
        "tools/call",
        json!({"name": name, "arguments": arguments}),
    )
}

/// POST one message to `/v1/mcp` with these headers; the status, the
/// headers and the body as text.
async fn post_with(
    router: &Router,
    headers: &[(&str, &str)],
    body: &Value,
) -> (StatusCode, header::HeaderMap, String) {
    let mut req = Request::builder()
        .method(Method::POST)
        .uri("/v1/mcp")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let req = req.body(Body::from(body.to_string())).unwrap();
    let res = router.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        headers,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
}

/// POST as an agent on 127.0.0.1 with `token`; the status and the JSON
/// body (a JSON-RPC answer, or the API's error body).
async fn post(router: &Router, token: Option<&str>, body: &Value) -> (StatusCode, Value) {
    let bearer = token.map(|t| format!("Bearer {t}"));
    let mut headers = vec![("host", "127.0.0.1:47100")];
    if let Some(b) = &bearer {
        headers.push(("authorization", b.as_str()));
    }
    let (status, _, text) = post_with(router, &headers, body).await;
    (status, serde_json::from_str(&text).unwrap_or(Value::Null))
}

/// A tool call's result: `structuredContent` and `isError`.
async fn call_tool(router: &Router, token: &str, name: &str, args: Value) -> (Value, bool) {
    let (status, res) = post(router, Some(token), &tool_call(7, name, args)).await;
    assert_eq!(status, StatusCode::OK, "{name}: {res}");
    let result = &res["result"];
    assert!(result.is_object(), "{name}: {res}");
    (
        result["structuredContent"].clone(),
        result["isError"].as_bool().unwrap_or(false),
    )
}

async fn activity(w: &World) -> Vec<crate::activity::Record> {
    let mut tx = w.app.db.read().await.unwrap();
    let rows = crate::activity::recent(&mut tx, 500).await.unwrap();
    tx.rollback().await.unwrap();
    rows
}

#[tokio::test]
async fn mcp_lists_exactly_the_registry() {
    let m = Mcp::new().await;
    for scopes in [
        json!(["view"]),
        json!(["view", "design", "prepare", "print", "control"]),
    ] {
        let (_, token) = m.grant(scopes).await;
        let (status, init) = post(&m.loopback, Some(&token), &initialize()).await;
        assert_eq!(status, StatusCode::OK, "{init}");
        let info = &init["result"];
        assert_eq!(info["serverInfo"]["name"], "refab", "{init}");
        assert!(info["capabilities"]["tools"].is_object(), "{init}");
        for other in ["resources", "prompts"] {
            assert!(info["capabilities"].get(other).is_none(), "{init}");
        }

        let (status, list) =
            post(&m.loopback, Some(&token), &rpc(2, "tools/list", json!({}))).await;
        assert_eq!(status, StatusCode::OK, "{list}");
        let listed = list["result"]["tools"].as_array().expect("tools");
        let registry = tools::registry();
        assert_eq!(listed.len(), registry.len(), "{list}");
        for (tool, def) in listed.iter().zip(registry) {
            assert_eq!(tool["name"], def.name);
            assert_eq!(tool["description"], def.description);
            assert_eq!(tool["inputSchema"], def.input_schema, "{}", def.name);
            if def.output_schema["type"] == "object" {
                assert_eq!(tool["outputSchema"], def.output_schema, "{}", def.name);
            } else {
                assert!(tool.get("outputSchema").is_none(), "{}", def.name);
            }
        }
    }
}

/// W-10: `tools/list` follows the access level, read afresh on every
/// request: Full lists the registry, Limited leaves out every `print` and
/// `control` tool; the kill switch does not shorten it.
#[tokio::test]
async fn mcp_tools_list_follows_the_access_level() {
    use refab_config::{AgentAccess, GrantScope};
    let m = Mcp::new().await;
    let (agent, token) = m
        .grant(json!(["view", "design", "prepare", "print", "control"]))
        .await;
    let list = |m: &Mcp| {
        let router = m.loopback.clone();
        let token = token.clone();
        async move {
            let (status, list) =
                post(&router, Some(&token), &rpc(2, "tools/list", json!({}))).await;
            assert_eq!(status, StatusCode::OK, "{list}");
            list["result"]["tools"]
                .as_array()
                .expect("tools")
                .iter()
                .map(|t| t["name"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        }
    };
    let full = list(&m).await;
    assert_eq!(full, listed_under(AgentAccess::Full));
    assert_eq!(full.len(), tools::registry().len());

    m.set_access("limited").await;
    let limited = list(&m).await;
    assert_eq!(limited, listed_under(AgentAccess::Limited));
    for name in [
        "request_print",
        "set_temperature",
        "home",
        "move_axes",
        "cancel_job",
    ] {
        assert!(
            !limited.iter().any(|n| n == name),
            "{name} listed under Limited"
        );
    }
    for d in tools::registry() {
        let listed = limited.iter().any(|n| n == d.name);
        let print_or_control = matches!(d.scope, GrantScope::Print | GrantScope::Control);
        assert_eq!(listed, !print_or_control, "{}", d.name);
    }
    // A call to a tool left out still answers `scope_missing`.
    let (result, is_error) = call_tool(
        &m.loopback,
        &token,
        "request_print",
        json!({"job_id": crate::ids::new_id("job")}),
    )
    .await;
    assert!(is_error);
    assert_eq!(result["code"], "scope_missing", "{result}");

    // The kill switch does not shorten the list.
    let (status, res) = m
        .tray(
            Method::PATCH,
            &format!("/v1/grants/{agent}"),
            Some(json!({"suspended": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(list(&m).await, limited);

    // Full again: the whole registry on the next request.
    m.set_access("full").await;
    assert_eq!(list(&m).await, full);
}

#[tokio::test]
async fn mcp_call_goes_through_tools_call_with_the_grant() {
    let m = Mcp::new().await;
    let (agent, token) = m.grant(json!(["view", "design"])).await;
    m.set_access("limited").await;

    // The same answer as the tool layer gives this grant directly.
    let (result, is_error) = call_tool(&m.loopback, &token, "list_printers", json!({})).await;
    assert!(!is_error, "{result}");
    let direct = tools::call(&m.w.app, &agent, "list_printers", json!({}))
        .await
        .unwrap();
    assert_eq!(result, direct.result);

    // A write with the grant's scope runs, as this agent.
    let (result, is_error) = call_tool(
        &m.loopback,
        &token,
        "create_project",
        json!({"name": "Knob"}),
    )
    .await;
    assert!(!is_error, "{result}");

    // The tool layer decides, not the adapter: a scope the level lacks, an
    // unknown tool and a bad input are the tool layer's refusals.
    let (result, is_error) = call_tool(
        &m.loopback,
        &token,
        "home",
        json!({"printer_id": "prn_01ARZ3NDEKTSV4RRFFQ69G5FAV", "axes": ["x"]}),
    )
    .await;
    assert!(is_error);
    assert_eq!(result["code"], "scope_missing", "{result}");
    let (result, is_error) = call_tool(&m.loopback, &token, "approve_job", json!({})).await;
    assert!(is_error);
    assert_eq!(result["code"], "unknown_tool", "{result}");
    let (result, is_error) = call_tool(
        &m.loopback,
        &token,
        "list_printers",
        json!({"access_code": "x"}),
    )
    .await;
    assert!(is_error);
    assert_eq!(result["code"], "bad_input", "{result}");

    // Every call is in the activity log, naming the grant.
    let calls: Vec<_> = activity(&m.w)
        .await
        .into_iter()
        .filter(|r| r.action == "tool.called")
        .collect();
    // Five over MCP and one direct.
    assert_eq!(calls.len(), 6, "{calls:#?}");
    for r in &calls {
        assert_eq!(r.actor_kind, "agent");
        assert_eq!(r.actor_id.as_deref(), Some(agent.as_str()));
    }
    let codes: Vec<&str> = calls
        .iter()
        .map(|r| r.detail["code"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes,
        [
            "bad_input",
            "unknown_tool",
            "scope_missing",
            "ok",
            "ok",
            "ok"
        ]
    );
}

#[tokio::test]
async fn mcp_refuses_without_or_with_a_revoked_token() {
    let m = Mcp::new().await;
    let (agent, token) = m.grant(json!(["view"])).await;
    let ok = |status: StatusCode, res: &Value| {
        assert_eq!(status, StatusCode::OK, "{res}");
        assert!(res["result"].is_object(), "{res}");
    };
    let refused = |status: StatusCode, res: &Value, want: StatusCode, code: &str| {
        assert_eq!(status, want, "{res}");
        assert_eq!(res["error"]["code"], code, "{res}");
        assert!(res.get("result").is_none());
    };

    let (status, res) = post(&m.loopback, Some(&token), &initialize()).await;
    ok(status, &res);

    // No token, a malformed one, an unknown one: 401 with a challenge.
    let unknown = format!("rfa.{agent}.{}", "0".repeat(64));
    for bad in [None, Some("nonsense"), Some(unknown.as_str())] {
        let (status, res) = post(&m.loopback, bad, &initialize()).await;
        refused(status, &res, StatusCode::UNAUTHORIZED, "unauthorized");
    }
    let (status, headers, _) =
        post_with(&m.loopback, &[("host", "127.0.0.1:47100")], &initialize()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(headers[header::WWW_AUTHENTICATE], "Bearer");

    // A person's credential is not an agent's: the tray's is refused, a
    // phone's is unknown on 127.0.0.1.
    let (status, res) = post(&m.loopback, Some(m.w.tray()), &initialize()).await;
    refused(status, &res, StatusCode::FORBIDDEN, "agents_only");
    let (_, phone) = m.w.pair_phone("Pixel").await;
    let (status, res) = post(&m.loopback, Some(&phone), &initialize()).await;
    refused(status, &res, StatusCode::UNAUTHORIZED, "unauthorized");

    // The token from a peer that is not on this PC.
    let far = m.loopback_from("192.168.1.77:5000").await;
    let (status, res) = post(&far, Some(&token), &initialize()).await;
    refused(status, &res, StatusCode::UNAUTHORIZED, "unauthorized");

    // DNS rebinding and web pages: Host and Origin.
    let bearer = format!("Bearer {token}");
    for host in [
        "evil.example",
        "127.0.0.1.evil.example:47100",
        "192.168.1.20:47100",
        "[::1]:47100",
    ] {
        let (status, _, text) = post_with(
            &m.loopback,
            &[("host", host), ("authorization", &bearer)],
            &initialize(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{host}: {text}");
        assert!(text.contains("host_refused"), "{text}");
    }
    for origin in [
        "http://evil.example",
        "https://127.0.0.1:47100",
        "http://127.0.0.1:8080",
        "http://localhost:47100",
        "null",
    ] {
        let (status, _, text) = post_with(
            &m.loopback,
            &[
                ("host", "127.0.0.1:47100"),
                ("origin", origin),
                ("authorization", &bearer),
            ],
            &initialize(),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{origin}: {text}");
        assert!(text.contains("origin_refused"), "{text}");
    }
    for (host, origin) in [
        ("127.0.0.1:47100", "http://127.0.0.1:47100"),
        ("localhost:47100", "http://localhost:47100"),
    ] {
        let (status, _, text) = post_with(
            &m.loopback,
            &[
                ("host", host),
                ("origin", origin),
                ("authorization", &bearer),
            ],
            &initialize(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{origin}: {text}");
    }

    // A new token: the old one stops working at once.
    let (status, res) = m
        .tray(Method::POST, &format!("/v1/grants/{agent}/token"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let new_token = res["token"].as_str().unwrap().to_owned();
    let (status, res) = post(&m.loopback, Some(&token), &initialize()).await;
    refused(status, &res, StatusCode::UNAUTHORIZED, "unauthorized");
    let (status, res) = post(&m.loopback, Some(&new_token), &initialize()).await;
    ok(status, &res);

    // Revoked in the tray: refused on the next message.
    let (status, res) = m
        .tray(
            Method::PATCH,
            &format!("/v1/grants/{agent}"),
            Some(json!({"revoked": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let (status, res) = post(
        &m.loopback,
        Some(&new_token),
        &rpc(3, "tools/list", json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{res}");
    assert!(
        ["unauthorized", "grant_revoked"].contains(&res["error"]["code"].as_str().unwrap()),
        "{res}"
    );

    // A grant revoked while its token's hash is still stored (the tool
    // layer's own check is covered by `tools`): the guard says so.
    let (agent2, token2) = m.grant(json!(["view"])).await;
    {
        let mut tx = m.w.app.db.write().await.unwrap();
        sqlx::query("UPDATE agent_grants SET revoked = 1 WHERE agent_id = ?")
            .bind(agent2.as_str())
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    let (status, res) = post(&m.loopback, Some(&token2), &initialize()).await;
    refused(status, &res, StatusCode::UNAUTHORIZED, "grant_revoked");
}

#[tokio::test]
async fn mcp_http_listens_only_on_loopback() {
    let m = Mcp::new().await;
    let (_, token) = m.grant(json!(["view"])).await;
    let (_, phone) = m.w.pair_phone("Pixel").await;

    // The local-network listener never serves it, whatever the credential.
    for credential in [Some(token.as_str()), Some(phone.as_str()), None] {
        let (status, _) = post(&m.lan, credential, &initialize()).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _) = call(&m.lan, Method::GET, "/v1/mcp", credential, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    // The guard itself refuses any listener but loopback, even without the
    // LAN path filter in front of it.
    let bare = crate::http::mcp_routes(m.w.app.clone());
    let (status, _) = post(&bare, Some(&token), &initialize()).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no listener");
    let lan_side = bare.clone().layer(axum::Extension(Side::Lan));
    let (status, _) = post(&lan_side, Some(&token), &initialize()).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the LAN side");

    // The real loopback socket serves it, bound on 127.0.0.1 only.
    let server = RealServer::start(&m).await;
    assert!(server.addr.ip().is_loopback());
    let res = no_proxy()
        .post(format!("http://{}/v1/mcp", server.addr))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .body(initialize().to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let body: Value = serde_json::from_slice(&res.bytes().await.unwrap()).unwrap();
    assert_eq!(body["result"]["serverInfo"]["name"], "refab", "{body}");
}

#[tokio::test]
async fn mcp_kill_switch_suspends_mid_session() {
    let m = Mcp::new().await;
    let (_, token) = m.grant(json!(["view", "design", "prepare"])).await;
    let (status, res) = post(&m.loopback, Some(&token), &initialize()).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let (result, is_error) = call_tool(
        &m.loopback,
        &token,
        "create_project",
        json!({"name": "Before"}),
    )
    .await;
    assert!(!is_error, "{result}");

    // A person presses the kill switch in the tray.
    let (status, res) = m
        .tray(Method::POST, "/v1/kill-switch", Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::OK, "{res}");

    // The same client, its next message: writes are suspended, viewing
    // still works, and the list is unchanged.
    let (result, is_error) = call_tool(
        &m.loopback,
        &token,
        "create_project",
        json!({"name": "After"}),
    )
    .await;
    assert!(is_error);
    assert_eq!(result["code"], "suspended_by_kill_switch", "{result}");
    let (result, is_error) = call_tool(&m.loopback, &token, "list_printers", json!({})).await;
    assert!(!is_error, "{result}");
    let (_, list) = post(&m.loopback, Some(&token), &rpc(4, "tools/list", json!({}))).await;
    assert_eq!(
        list["result"]["tools"].as_array().unwrap().len(),
        tools::registry().len()
    );

    // A person releases it; writes work again.
    let (status, res) = m
        .tray(Method::POST, "/v1/kill-switch/release", Some(json!({})))
        .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let (result, is_error) = call_tool(
        &m.loopback,
        &token,
        "create_project",
        json!({"name": "Later"}),
    )
    .await;
    assert!(!is_error, "{result}");
}

#[tokio::test]
async fn stdio_launcher_proxies_and_never_opens_the_database() {
    let m = Mcp::new().await;
    let (agent, token) = m.grant(json!(["view"])).await;
    m.set_access("limited").await;
    let server = RealServer::start(&m).await;
    let data_dir = TempDir::new("m301-launcher");

    // The launcher reads only the token and the loopback port.
    let asked = Arc::new(Mutex::new(Vec::<String>::new()));
    let env = {
        let asked = asked.clone();
        let token = token.clone();
        let listen = server.addr.to_string();
        let data = data_dir.0.display().to_string();
        move |name: &str| {
            asked.lock().unwrap().push(name.to_owned());
            match name {
                "REFAB_AGENT_TOKEN" => Some(token.clone()),
                "REFAB_LISTEN_ADDR" => Some(listen.clone()),
                "REFAB_DATA_DIR" => Some(data.clone()),
                _ => None,
            }
        }
    };
    let launcher = Launcher::from_lookup(&env).unwrap();
    assert_eq!(
        launcher.url(),
        format!("http://127.0.0.1:{}/v1/mcp", server.addr.port())
    );
    let mut names = asked.lock().unwrap().clone();
    names.sort();
    names.dedup();
    assert_eq!(names, ["REFAB_AGENT_TOKEN", "REFAB_LISTEN_ADDR"]);
    assert!(!format!("{launcher:?}").contains(&token));

    let lines = run_launcher(
        launcher,
        &[
            initialize().to_string(),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
            String::new(),
            rpc(2, "tools/list", json!({})).to_string(),
            tool_call(3, "list_printers", json!({})).to_string(),
            tool_call(
                4,
                "home",
                json!({"printer_id": "prn_01ARZ3NDEKTSV4RRFFQ69G5FAV", "axes": ["x"]}),
            )
            .to_string(),
            "{not json".to_owned(),
        ],
    )
    .await;
    let by_id = |id: Value| {
        lines
            .iter()
            .find(|l| l["id"] == id)
            .unwrap_or_else(|| panic!("no answer {id}: {lines:#?}"))
            .clone()
    };
    assert_eq!(lines.len(), 5, "one answer per request: {lines:#?}");
    assert_eq!(by_id(json!(1))["result"]["serverInfo"]["name"], "refab");
    let list = by_id(json!(2));
    let listed: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(listed, listed_under(refab_config::AgentAccess::Limited));
    assert_eq!(by_id(json!(3))["result"]["isError"], false);
    assert_eq!(
        by_id(json!(4))["result"]["structuredContent"]["code"],
        "scope_missing"
    );
    assert_eq!(by_id(Value::Null)["error"]["code"], -32700);
    // The calls ran as this grant.
    assert!(
        activity(&m.w)
            .await
            .iter()
            .any(|r| r.action == "tool.called" && r.actor_id.as_deref() == Some(agent.as_str()))
    );

    // Nothing was created in the data folder it was pointed at.
    let entries: Vec<_> = std::fs::read_dir(&data_dir.0).unwrap().collect();
    assert!(entries.is_empty(), "{entries:?}");

    // A revoked grant: a JSON-RPC error with the server's code.
    let (status, _) = m
        .tray(
            Method::PATCH,
            &format!("/v1/grants/{agent}"),
            Some(json!({"revoked": true})),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let lines = run_launcher(
        Launcher::from_lookup(&env).unwrap(),
        &[rpc(9, "tools/list", json!({})).to_string()],
    )
    .await;
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert_eq!(lines[0]["id"], 9);
    assert_eq!(lines[0]["error"]["code"], REFUSED);
    assert_eq!(
        lines[0]["error"]["data"]["code"], "unauthorized",
        "{lines:#?}"
    );

    // The server not running: says so, and keeps going.
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    let closed_env = |name: &str| match name {
        "REFAB_AGENT_TOKEN" => Some(token.clone()),
        "REFAB_LISTEN_ADDR" => Some(closed.to_string()),
        _ => None,
    };
    let lines = run_launcher(
        Launcher::from_lookup(&closed_env).unwrap(),
        &[
            rpc(1, "ping", json!({})).to_string(),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string(),
            rpc(2, "ping", json!({})).to_string(),
        ],
    )
    .await;
    assert_eq!(lines.len(), 2, "{lines:#?}");
    for l in &lines {
        assert_eq!(l["error"]["code"], NOT_RUNNING, "{l}");
    }

    // No token, or not a grant token: refused before anything is read.
    let none = |_: &str| None;
    assert!(
        Launcher::from_lookup(&none)
            .unwrap_err()
            .contains("REFAB_AGENT_TOKEN")
    );
    let tray = m.w.tray().to_owned();
    let not_agent = |name: &str| (name == "REFAB_AGENT_TOKEN").then(|| tray.clone());
    let err = Launcher::from_lookup(&not_agent).unwrap_err();
    assert!(!err.contains(&tray), "{err}");
}

/// `refab-api mcp --local-grant` (W-08): the token from the server's
/// secret store, never from the environment, reaches `/v1/mcp` as the local
/// grant; the token is never logged or written out.
#[tokio::test]
async fn local_grant_launcher_reaches_mcp_with_the_stored_token() {
    let logs = crate::auth::test_logs::capture();
    let m = Mcp::new().await;
    let (status, res) = m.tray(Method::POST, "/v1/grants/local", None).await;
    assert_eq!(status, StatusCode::CREATED, "{res}");
    let agent = res["grant"]["agent_id"].as_str().unwrap().to_owned();
    m.set_access("limited").await;
    let token =
        m.w.secrets
            .get(&crate::auth::local::token_name())
            .await
            .unwrap()
            .unwrap()
            .expose()
            .to_owned();
    let server = RealServer::start(&m).await;

    let asked = Arc::new(Mutex::new(Vec::<String>::new()));
    let env = {
        let asked = asked.clone();
        let listen = server.addr.to_string();
        move |name: &str| {
            asked.lock().unwrap().push(name.to_owned());
            match name {
                // Ignored with --local-grant.
                "REFAB_AGENT_TOKEN" => Some("rfa.agt_x.not-a-token".to_owned()),
                "REFAB_LISTEN_ADDR" => Some(listen.clone()),
                _ => None,
            }
        }
    };
    let launcher = Launcher::from_local_grant(&*m.w.secrets, &env)
        .await
        .unwrap();
    assert!(
        !asked
            .lock()
            .unwrap()
            .iter()
            .any(|n| n == "REFAB_AGENT_TOKEN")
    );
    assert!(!format!("{launcher:?}").contains(&token));
    let lines = run_launcher(
        launcher,
        &[
            initialize().to_string(),
            tool_call(2, "list_printers", json!({})).to_string(),
            // `control` is not in Limited's scopes.
            tool_call(
                3,
                "set_temperature",
                json!({"printer_id": "prn_x", "target": "nozzle", "celsius": 200}),
            )
            .to_string(),
        ],
    )
    .await;
    assert_eq!(lines.len(), 3, "{lines:#?}");
    let by_id = |id: u64| lines.iter().find(|l| l["id"] == id).unwrap().clone();
    assert_eq!(by_id(1)["result"]["serverInfo"]["name"], "refab");
    assert_eq!(by_id(2)["result"]["isError"], false, "{lines:#?}");
    assert_eq!(
        by_id(3)["result"]["structuredContent"]["code"],
        "scope_missing",
        "{lines:#?}"
    );
    assert!(
        activity(&m.w)
            .await
            .iter()
            .any(|r| r.action == "tool.called" && r.actor_id.as_deref() == Some(agent.as_str()))
    );
    for l in &lines {
        assert!(!l.to_string().contains(&token));
    }
    let secret = token.rsplit('.').next().unwrap();
    logs.assert_none(&[&token, secret]);
}

/// No local grant (never made, or turned off): the launcher stops with
/// the one line the person can act on, and nothing holds a token.
#[tokio::test]
async fn local_grant_launcher_without_a_token_is_turned_off() {
    let m = Mcp::new().await;
    let env = |_: &str| None;
    let err = Launcher::from_local_grant(&*m.w.secrets, &env)
        .await
        .unwrap_err();
    assert_eq!(err, super::stdio::LOCAL_GRANT_OFF);
    assert_eq!(
        err,
        "Refab: Claude on this PC is turned off in the Refab app"
    );
    assert_eq!(super::stdio::LOCAL_GRANT_OFF_EXIT, 2);

    // Made, then turned off: off again.
    m.tray(Method::POST, "/v1/grants/local", None).await;
    assert!(
        Launcher::from_local_grant(&*m.w.secrets, &env)
            .await
            .is_ok()
    );
    m.tray(Method::DELETE, "/v1/grants/local", None).await;
    let err = Launcher::from_local_grant(&*m.w.secrets, &env)
        .await
        .unwrap_err();
    assert_eq!(err, super::stdio::LOCAL_GRANT_OFF);

    // Something stored that is not a grant token: off, and not echoed.
    let junk = format!("rft.{}", crate::auth::random_hex(32));
    m.w.secrets
        .put(
            &crate::auth::local::token_name(),
            &refab_protocol::Secret::new(junk.clone()),
        )
        .await
        .unwrap();
    let err = Launcher::from_local_grant(&*m.w.secrets, &env)
        .await
        .unwrap_err();
    assert_eq!(err, super::stdio::LOCAL_GRANT_OFF);
    assert!(!err.contains(&junk));
}

#[tokio::test]
async fn no_human_only_tool_or_secret_over_mcp() {
    let logs = crate::auth::test_logs::capture();
    let m = Mcp::new().await;
    let (_, token) = m
        .grant(json!(["view", "design", "prepare", "print", "control"]))
        .await;

    // Secrets the install holds: a printer access code and a model API key.
    let access_code = format!("AC{}", crate::auth::random_hex(8));
    let api_key = format!("sk-ant-{}", crate::auth::random_hex(20));
    for (name, value) in [
        ("printer-access-code.test", &access_code),
        ("model-api-key", &api_key),
    ] {
        m.w.secrets
            .put(&SecretName::new(name).unwrap(), &Secret::new(value.clone()))
            .await
            .unwrap();
    }

    // No human-only tool is listed, and no tool takes a secret.
    let (_, list) = post(&m.loopback, Some(&token), &rpc(2, "tools/list", json!({}))).await;
    let listed = list["result"]["tools"].as_array().unwrap();
    let human_only = [
        "approve",
        "deny",
        "bed_clear",
        "bedclear",
        "stop_printer",
        "emergency",
        "kill_switch",
        "secret",
        "grant",
        "pair",
        "phone",
        "allow_auto_approve",
        "approval_mode",
        "approve_design",
    ];
    for tool in listed {
        let name = tool["name"].as_str().unwrap();
        for word in human_only {
            assert!(!name.contains(word), "{name} looks human-only");
        }
        let props = tool["inputSchema"]["properties"].as_object();
        for field in props.into_iter().flat_map(|p| p.keys()) {
            for word in [
                "secret",
                "password",
                "token",
                "access_code",
                "api_key",
                "credential",
            ] {
                assert!(!field.contains(word), "{name} takes {field}");
            }
        }
    }
    // Asking for one anyway: not a tool, nothing changes.
    for name in [
        "approve_job",
        "confirm_bed_clear",
        "stop_printer",
        "kill_switch",
        "get_secret",
    ] {
        let (result, is_error) = call_tool(&m.loopback, &token, name, json!({})).await;
        assert!(is_error);
        assert_eq!(result["code"], "unknown_tool", "{name}");
    }

    // Every read the agent has: no secret and no token in any answer.
    let mut answers = vec![list.to_string()];
    for def in tools::registry() {
        let (_, res) = post(
            &m.loopback,
            Some(&token),
            &tool_call(9, def.name, json!({})),
        )
        .await;
        answers.push(res.to_string());
    }
    let (_, init) = post(&m.loopback, Some(&token), &initialize()).await;
    answers.push(init.to_string());
    for a in &answers {
        for secret in [&token, &access_code, &api_key] {
            assert!(!a.contains(secret.as_str()), "a secret in {a}");
        }
    }

    // The launcher too, and neither logs the token at any level.
    let server = RealServer::start(&m).await;
    let env = |name: &str| match name {
        "REFAB_AGENT_TOKEN" => Some(token.clone()),
        "REFAB_LISTEN_ADDR" => Some(server.addr.to_string()),
        _ => None,
    };
    let lines = run_launcher(
        Launcher::from_lookup(&env).unwrap(),
        &[
            initialize().to_string(),
            rpc(2, "tools/list", json!({})).to_string(),
        ],
    )
    .await;
    assert_eq!(lines.len(), 2);
    for l in &lines {
        assert!(!l.to_string().contains(&token));
    }
    let bearer = format!("Bearer {token}");
    let (status, _, _) = post_with(
        &m.loopback,
        &[("host", "evil.example"), ("authorization", &bearer)],
        &initialize(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let secret_part = token.rsplit('.').next().unwrap();
    logs.assert_none(&[&token, secret_part, &access_code, &api_key]);
}

// --- Helpers: a real loopback socket and the launcher on pipes ---------------

/// The loopback router on a real socket on 127.0.0.1.
struct RealServer {
    addr: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl RealServer {
    async fn start(m: &Mcp) -> RealServer {
        let listener = crate::listen::bind_loopback("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let router = app(
            Side::Loopback,
            &m.w.app,
            Some(&m._hub),
            m.w.creds.clone(),
            m.w.pairing.clone(),
        );
        let task = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });
        RealServer { addr, task }
    }
}

impl Drop for RealServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn no_proxy() -> reqwest::Client {
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(rustls::RootCertStore::empty())
    .with_no_client_auth();
    reqwest::Client::builder()
        .no_proxy()
        .tls_backend_preconfigured(tls)
        .build()
        .unwrap()
}

/// Run `launcher` with `input` on its standard input, then end it; every
/// line it wrote, as JSON.
async fn run_launcher(launcher: Launcher, input: &[String]) -> Vec<Value> {
    let (mut stdin, launcher_in) = tokio::io::duplex(1 << 20);
    let (launcher_out, stdout) = tokio::io::duplex(1 << 20);
    let task = tokio::spawn(launcher.run(BufReader::new(launcher_in), launcher_out));
    for line in input {
        stdin.write_all(line.as_bytes()).await.unwrap();
        stdin.write_all(b"\n").await.unwrap();
    }
    drop(stdin);
    let done = tokio::time::timeout(std::time::Duration::from_secs(20), task)
        .await
        .expect("the launcher ends with its input");
    assert!(matches!(done, Ok(Ok(()))), "{done:?}");
    let mut lines = BufReader::new(stdout).lines();
    let mut out = Vec::new();
    while let Some(line) = lines.next_line().await.unwrap() {
        out.push(serde_json::from_str(&line).unwrap_or_else(|_| panic!("not JSON: {line}")));
    }
    out
}
