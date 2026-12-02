//! Who may reach what (CLAUDE.md rules 4 and 6, ADR-0021, ADR-0022,
//! ADR-0028): nothing without a credential; human-only endpoints refuse every
//! agent, the Refab Assistant included; the Assistant's grant exists from the
//! install's first start.

mod common;

use axum::http::{Method, StatusCode};
use common::{Harness, LAN_PEER};
use refab_api::db::Db;
use refab_api::secrets::SecretStore;
use serde_json::{Value, json};

/// Every route, with a request body that would be valid for a person. Keep
/// this in step with `http::router` (pairing routes, M1-16, are the only
/// ones allowed to answer without a credential).
fn every_route(h: &World) -> Vec<(Method, String, Option<Value>)> {
    let p = &h.printer;
    let d = &h.device;
    let f = &h.file;
    let a = &h.assistant_id;
    let settings = Some(json!({"set": {"units": "in"}}));
    let revert = Some(json!({"to_version": 0}));
    vec![
        (Method::GET, "/healthz".into(), None),
        (Method::GET, "/v1/me".into(), None),
        (Method::GET, "/v1/grants".into(), None),
        (
            Method::POST,
            "/v1/grants".into(),
            Some(json!({"name": "Claude Desktop", "scopes": ["view"]})),
        ),
        (
            Method::PATCH,
            format!("/v1/grants/{a}"),
            Some(json!({"scopes": ["view"]})),
        ),
        (Method::GET, "/v1/devices".into(), None),
        (Method::GET, "/v1/printers".into(), None),
        (
            Method::POST,
            "/v1/printers".into(),
            Some(json!({
                "device_id": d, "name": "P1S", "driver": "bambu_lan",
                "connection": {"kind": "network", "host": "192.168.1.30"},
                "access_code": "12345678",
            })),
        ),
        (Method::GET, format!("/v1/printers/{p}"), None),
        (Method::DELETE, format!("/v1/printers/{p}"), None),
        (Method::POST, format!("/v1/printers/{p}/stop"), None),
        (Method::GET, "/v1/settings/install".into(), None),
        (
            Method::PATCH,
            "/v1/settings/install".into(),
            settings.clone(),
        ),
        (Method::GET, "/v1/settings/install/versions".into(), None),
        (
            Method::POST,
            "/v1/settings/install/revert".into(),
            revert.clone(),
        ),
        (Method::GET, format!("/v1/settings/printer/{p}"), None),
        (
            Method::PATCH,
            format!("/v1/settings/printer/{p}"),
            Some(json!({"set": {"safety.max_nozzle_c": 230}})),
        ),
        (
            Method::GET,
            format!("/v1/settings/printer/{p}/versions"),
            None,
        ),
        (
            Method::POST,
            format!("/v1/settings/printer/{p}/revert"),
            revert.clone(),
        ),
        (Method::GET, format!("/v1/settings/bridge/{d}"), None),
        (
            Method::PATCH,
            format!("/v1/settings/bridge/{d}"),
            Some(json!({"set": {}})),
        ),
        (
            Method::GET,
            format!("/v1/settings/bridge/{d}/versions"),
            None,
        ),
        (
            Method::POST,
            format!("/v1/settings/bridge/{d}/revert"),
            revert,
        ),
        (Method::GET, "/v1/secrets".into(), None),
        (
            Method::PUT,
            "/v1/secrets/model-api-key".into(),
            Some(json!({"value": "sk-test-not-a-real-key"})),
        ),
        (Method::DELETE, "/v1/secrets/model-api-key".into(), None),
        (
            Method::POST,
            "/v1/files?kind=mesh&name=a.stl".into(),
            Some(json!({})),
        ),
        (Method::GET, format!("/v1/files/{f}"), None),
        (Method::GET, format!("/v1/files/{f}/content"), None),
        (Method::GET, "/v1/activity".into(), None),
        (Method::POST, "/v1/jobs/job_x/approve".into(), None),
        (Method::POST, "/v1/jobs/job_x/deny".into(), None),
        (Method::POST, "/v1/jobs/job_x/bed-clear".into(), None),
        (Method::POST, "/v1/jobs/job_x/cancel".into(), None),
        (Method::POST, "/v1/kill-switch".into(), None),
    ]
}

struct World {
    device: String,
    printer: String,
    file: String,
    assistant_id: String,
}

async fn world(h: &Harness) -> World {
    let device = h.pair_bridge().await;
    let printer = h.add_printer(&device, None).await;
    let (status, file) = common::call_raw(
        &h.router,
        Method::POST,
        "/v1/files?kind=gcode&name=part.gcode",
        Some(&h.tray),
        Some(("text/x-gcode", b"G28\n".to_vec())),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let file: Value = serde_json::from_slice(&file).unwrap();
    h.relay.take();
    World {
        device: device.to_string(),
        printer: printer.to_string(),
        file: file["file"]["file_id"].as_str().unwrap().to_owned(),
        assistant_id: h.assistant_id.to_string(),
    }
}

/// Everything observable that a request could change.
async fn snapshot(h: &Harness) -> String {
    common::dump_all_rows(&h.app.db).await
}

#[tokio::test]
async fn unpaired_client_gets_nothing() {
    let h = Harness::new().await;
    let w = world(&h).await;
    let routes = every_route(&w);
    let before = snapshot(&h).await;
    let lan = h.router_at(LAN_PEER);

    for (method, path, body) in &routes {
        for (router, peer) in [(&h.router, "loopback"), (&lan, "lan")] {
            for (token, code) in [
                (None, "unauthenticated"),
                (Some("not-a-credential"), "invalid_credential"),
                (Some(""), "unauthenticated"),
            ] {
                let (status, res) =
                    common::call(router, method.clone(), path, token, body.clone()).await;
                assert_eq!(
                    status,
                    StatusCode::UNAUTHORIZED,
                    "{method} {path} from {peer} with {token:?}: {res}"
                );
                assert_eq!(res["error"]["code"], code, "{method} {path}");
                assert_eq!(
                    res.as_object().unwrap().keys().collect::<Vec<_>>(),
                    ["error"],
                    "{method} {path} answered more than an error: {res}"
                );
            }
        }
    }
    // Over a real socket too.
    for path in ["/healthz", "/v1/me", "/v1/printers", "/v1/activity"] {
        let (status, _, body) = common::http_get(h.addr, path, None).await;
        assert_eq!(status, 401, "{path}");
        assert!(!String::from_utf8_lossy(&body).contains(&w.printer));
    }

    // The bridge's file route answers only a valid signature, never a bare
    // request.
    for q in ["", "?exp=1&sig=00", "?sig=abc"] {
        let path = format!("/v1/bridge-files/{}{q}", w.file);
        let (status, body) = common::call_raw(&h.router, Method::GET, &path, None, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        assert!(!body.windows(4).any(|x| x == b"G28\n"));
    }

    // Nothing changed, nothing reached a bridge.
    assert_eq!(
        snapshot(&h).await,
        before,
        "an unauthenticated request changed data"
    );
    assert!(h.relay.take().is_empty());
    assert!(
        h.secrets
            .get(&refab_api::secrets::SecretName::new("model-api-key").unwrap())
            .await
            .unwrap()
            .is_none()
    );
}

/// The human-only requests: approve, deny, bed-clear, cancel, Stop Printer,
/// the kill switch, settings changes and reverts, grants, adding or removing
/// a printer (its access code), and secrets.
fn human_only(w: &World) -> Vec<(Method, String, Option<Value>)> {
    every_route(w)
        .into_iter()
        .filter(|(m, path, _)| {
            let write = *m != Method::GET;
            let is_file_upload = path.starts_with("/v1/files");
            path.starts_with("/v1/secrets") || (write && !is_file_upload)
        })
        .collect()
}

#[tokio::test]
async fn human_only_endpoints_refuse_agent_credentials() {
    let h = Harness::new().await;
    let w = world(&h).await;
    // An outside agent with every scope there is, raw G-code included.
    let (status, created) = h
        .call(
            Method::POST,
            "/v1/grants",
            Some(&h.tray),
            Some(json!({
                "name": "Claude Desktop",
                "scopes": ["view", "design", "prepare", "print", "control", "raw_gcode"],
            })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let outside_id =
        refab_protocol::AgentId::parse(created["grant"]["agent_id"].as_str().unwrap()).unwrap();
    let outside = h.agent_token(&outside_id);

    let routes = human_only(&w);
    let paths: Vec<String> = routes.iter().map(|(m, p, _)| format!("{m} {p}")).collect();
    for needed in [
        "POST /v1/jobs/job_x/approve",
        "POST /v1/jobs/job_x/deny",
        "POST /v1/jobs/job_x/bed-clear",
        "POST /v1/jobs/job_x/cancel",
        "POST /v1/kill-switch",
        "PATCH /v1/settings/install",
        "PUT /v1/secrets/model-api-key",
        "GET /v1/secrets",
    ] {
        assert!(paths.iter().any(|p| p == needed), "{needed} not covered");
    }
    assert!(paths.iter().any(|p| p.ends_with("/stop")));

    let before = common::dump_all_rows(&h.app.db).await;
    let refusals_before = h
        .activity()
        .await
        .iter()
        .filter(|e| e["action"] == "human_only.refused")
        .count();
    let agents = [
        (&h.assistant, h.assistant_id.to_string()),
        (&outside, outside_id.to_string()),
    ];
    for (token, _) in &agents {
        for (method, path, body) in &routes {
            let (status, res) = h
                .call(method.clone(), path, Some(token), body.clone())
                .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {path}: {res}");
            assert_eq!(res["error"]["code"], "human_only", "{method} {path}");
        }
        // The same agent is not refused everywhere: it may read.
        let (status, _) = h.call(Method::GET, "/v1/printers", Some(token), None).await;
        assert_eq!(status, StatusCode::OK);
    }

    // Nothing changed except the log of the refusals; nothing reached the
    // bridge; no secret was set.
    let after = common::dump_all_rows(&h.app.db).await;
    let strip = |s: &str| -> String {
        s.lines()
            .filter(|l| !l.contains("human_only.refused"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(strip(&after), strip(&before));
    assert!(
        h.relay.take().is_empty(),
        "an agent's request reached the bridge"
    );
    let (status, secrets) = h
        .call(Method::GET, "/v1/secrets", Some(&h.tray), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(secrets["secrets"]["model-api-key"]["set"], false);

    // Every refusal is in the activity log, with the agent that tried.
    let log = h.activity().await;
    let refusals: Vec<&Value> = log
        .iter()
        .filter(|e| e["action"] == "human_only.refused")
        .collect();
    assert_eq!(
        refusals.len() - refusals_before,
        routes.len() * agents.len()
    );
    for (_, id) in &agents {
        assert_eq!(
            refusals
                .iter()
                .filter(|e| e["actor_id"] == id.as_str())
                .count(),
            routes.len()
        );
    }
    assert!(
        refusals
            .iter()
            .all(|e| e["actor_kind"] == "agent" && e["result"] == "refused")
    );

    // A person reaches the same endpoints: the tray and a paired phone. The
    // job services look the phone up in the phone store (its person ID), so
    // this one is paired there.
    let (paired, _) = refab_api::pairing::Phones::new(
        h.app.secrets.clone(),
        h.app.clock.clone(),
        std::sync::Arc::new(refab_api::listen::conns::Connections::default()),
    )
    .add("Pixel 8")
    .await
    .unwrap();
    let phone = h.verifier.issue(refab_api::principal::Identity::Phone {
        phone_id: paired.phone_id,
    });
    for token in [&h.tray, &phone] {
        // Past the human-only gate (M1-10): the made-up job is not found,
        // and the kill switch is pressed.
        for (path, body, want) in [
            (
                "/v1/jobs/job_x/approve",
                Some(json!({"approval_request_id": "apr_x", "bed_clear_confirmed": false})),
                StatusCode::NOT_FOUND,
            ),
            (
                "/v1/jobs/job_x/bed-clear",
                Some(json!({"confirmed": true})),
                StatusCode::NOT_FOUND,
            ),
            ("/v1/kill-switch", None, StatusCode::OK),
        ] {
            let (status, res) = h.call(Method::POST, path, Some(token), body).await;
            assert_eq!(status, want, "{path}: {res}");
        }
        let (status, res) = h
            .call(
                Method::PUT,
                "/v1/secrets/model-api-key",
                Some(token),
                Some(json!({"value": "sk-test-not-a-real-key"})),
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{res}");
    }
    // Secrets the server makes itself are not for anyone to set.
    let (status, _) = h
        .call(
            Method::PUT,
            "/v1/secrets/approval-token-signing-key",
            Some(&h.tray),
            Some(json!({"value": "x"})),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // A secret is written, never read back.
    let (_, secrets) = h
        .call(Method::GET, "/v1/secrets", Some(&h.tray), None)
        .await;
    assert_eq!(secrets["secrets"]["model-api-key"], json!({"set": true}));
    assert!(!secrets.to_string().contains("sk-test-not-a-real-key"));
    assert!(
        !common::dump_all_rows(&h.app.db)
            .await
            .contains("sk-test-not-a-real-key")
    );
}

#[tokio::test]
async fn assistant_grant_created_at_install_with_default_scopes() {
    let h = Harness::new().await;
    let (status, list) = h.call(Method::GET, "/v1/grants", Some(&h.tray), None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    let grants = list["grants"].as_array().unwrap();
    assert_eq!(grants.len(), 1, "{list}");
    let g = &grants[0];
    assert_eq!(g["kind"], "assistant");
    assert_eq!(g["name"], "Refab Assistant");
    assert_eq!(g["agent_id"], h.assistant_id.as_str());
    assert_eq!(
        g["scopes"],
        json!(["view", "design", "prepare", "print", "control"]),
        "default scopes, never raw_gcode"
    );
    assert_eq!(g["printers"], Value::Null, "every printer");
    assert_eq!(g["revoked"], false);
    assert_eq!(g["suspended"], false);

    // The install's first start logged it.
    let log = h.activity().await;
    let created = log
        .iter()
        .find(|e| e["action"] == "grant.created")
        .expect("grant.created");
    assert_eq!(created["actor_kind"], "system");
    assert_eq!(created["subject"], h.assistant_id.as_str());
    assert!(log.iter().any(|e| e["action"] == "install.created"));

    // The Assistant's credential works as that agent.
    let (status, me) = h
        .call(Method::GET, "/v1/me", Some(&h.assistant), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{me}");
    assert_eq!(me["kind"], "agent");
    assert_eq!(me["agent_id"], h.assistant_id.as_str());
    assert_eq!(me["install_id"], h.install().install_id.as_str());

    // Starting again creates nothing new: one install, one Assistant.
    let path = h.data.0.join("refab.db");
    let again = refab_api::install::bootstrap(&h.app.db).await.unwrap();
    assert_eq!(&again, h.install());
    let reopened = Db::open(&path).await.unwrap();
    let third = refab_api::install::bootstrap(&reopened).await.unwrap();
    assert_eq!(&third, h.install());
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM agent_grants WHERE kind = 'assistant'")
        .fetch_one(reopened.pool())
        .await
        .unwrap();
    assert_eq!(n, 1);
    // The schema allows only one.
    let err = sqlx::query(
        "INSERT INTO agent_grants (agent_id, kind, name, scopes, created_at, updated_at)
         VALUES ('agt_01J0000000000000000000000X', 'assistant', 'Second', '[]', 0, 0)",
    )
    .execute(reopened.pool())
    .await
    .expect_err("a second Assistant");
    assert!(err.to_string().contains("UNIQUE"), "{err}");
    reopened.close().await;
}
