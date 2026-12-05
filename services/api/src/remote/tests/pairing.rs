//! The welcome screen's tick "Also let this phone reach Refab away from
//! home" (W-09, ADR-0058; safety policy, "At pairing"): the tray's QR
//! request carries `remote`, and the claim of a phone with a link key turns
//! that phone's remote access and the remote link on, in one step.

use serde_json::{Value, json};

use super::harness::Server;

async fn activity(s: &Server) -> Vec<Value> {
    let (status, log) = s.tray_call("GET", "/v1/activity?limit=100", None).await;
    assert_eq!(status, 200, "{log}");
    log["activity"].as_array().unwrap().clone()
}

async fn link_enabled(s: &Server) -> bool {
    let (status, res) = s.tray_call("GET", "/v1/remote-link", None).await;
    assert_eq!(status, 200, "{res}");
    res["enabled"].as_bool().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pairing_with_remote_turns_on_link_and_phone_access() {
    let s = Server::start().await;
    assert!(!link_enabled(&s).await);
    let (p, res) = s
        .pair_with("Pixel 8", true, Some(json!({"remote": true})))
        .await;
    assert_eq!(res["remote"], json!(true), "{res}");
    assert!(link_enabled(&s).await);
    assert_eq!(s.row(&p).await["remote"], json!(true));

    let log = activity(&s).await;
    for action in ["phone.remote_on", "remote_link.enabled"] {
        let e = log
            .iter()
            .find(|e| e["action"] == action)
            .unwrap_or_else(|| panic!("{action} is logged: {log:?}"));
        assert_eq!(e["detail"]["via"], "pairing", "{e}");
        assert_eq!(
            (e["actor_kind"].clone(), e["actor_id"].clone()),
            (json!("person"), json!("tray")),
            "{e}"
        );
    }
    let started = log
        .iter()
        .find(|e| e["action"] == "phone.pairing_started")
        .unwrap();
    assert_eq!(started["detail"]["remote"], true);
    // The tick is kept on the PC: the QR's payload does not carry it.
    let (_, qr) = s
        .tray_call("POST", "/v1/pairing/qr", Some(json!({"remote": true})))
        .await;
    assert!(!qr["payload"].as_str().unwrap().contains("remote"), "{qr}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pairing_without_remote_changes_nothing() {
    let s = Server::start().await;
    // No body, an empty object and an explicit false all leave things as
    // they were.
    for (i, body) in [None, Some(json!({})), Some(json!({"remote": false}))]
        .into_iter()
        .enumerate()
    {
        let (p, res) = s.pair_with(&format!("Phone {i}"), true, body).await;
        assert_eq!(res["remote"], json!(false), "{res}");
        assert_eq!(s.row(&p).await["remote"], json!(false));
    }
    // Without a link key the tick cannot give remote access.
    let (p, res) = s
        .pair_with("Old phone", false, Some(json!({"remote": true})))
        .await;
    assert_eq!(res["remote"], json!(false), "{res}");
    assert_eq!(s.row(&p).await["remote"], json!(false));
    assert!(!link_enabled(&s).await);
    let log = activity(&s).await;
    assert!(
        !log.iter()
            .any(|e| e["action"] == "phone.remote_on" || e["action"] == "remote_link.enabled"),
        "{log:?}"
    );
    // Anything else in the body is refused.
    let (status, res) = s
        .tray_call("POST", "/v1/pairing/qr", Some(json!({"remote": "yes"})))
        .await;
    assert_eq!(status, 400, "{res}");
    let (status, res) = s
        .tray_call("POST", "/v1/pairing/qr", Some(json!({"link": true})))
        .await;
    assert_eq!(status, 400, "{res}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pairing_remote_is_tray_only_and_never_a_tool() {
    let s = Server::start().await;
    let p = s.pair("Pixel 8", true).await;
    let (status, grant) = s
        .tray_call(
            "POST",
            "/v1/grants",
            Some(json!({"name": "Claude Desktop", "scopes": ["view", "control", "prepare"]})),
        )
        .await;
    assert_eq!(status, 201, "{grant}");
    let agent = grant["token"].as_str().unwrap().to_owned();
    let body = Some(json!({"remote": true}));

    let (status, res) = s
        .lan(Some(&p.cred), "POST", "/v1/pairing/qr", body.clone())
        .await;
    assert_eq!(
        (status, res["error"]["code"].clone()),
        (403, json!("tray_only")),
        "{res}"
    );
    let (status, res) = s
        .loopback_as(&agent, "POST", "/v1/pairing/qr", body.clone())
        .await;
    assert_eq!(
        (status, res["error"]["code"].clone()),
        (403, json!("human_only")),
        "{res}"
    );
    // Unpaired: 401.
    let (status, _) = s.lan(None, "POST", "/v1/pairing/qr", body).await;
    assert_eq!(status, 401);

    // No tool pairs a phone or turns remote access on.
    for tool in crate::tools::registry() {
        for word in ["pair", "remote", "link"] {
            assert!(
                !tool.name.contains(word),
                "tool {} touches {word}",
                tool.name
            );
        }
    }
    assert!(!link_enabled(&s).await);
    assert_eq!(s.row(&p).await["remote"], json!(false));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pairing_remote_keeps_the_link_off_under_the_kill_switch() {
    let s = Server::start().await;
    let (status, res) = s.tray_call("POST", "/v1/kill-switch", None).await;
    assert_eq!(status, 200, "{res}");
    let (p, res) = s
        .pair_with("Pixel 8", true, Some(json!({"remote": true})))
        .await;
    // The phone's own remote access is given (what the person ticked);
    // the link itself stays off until the person turns it on.
    assert_eq!(res["remote"], json!(true), "{res}");
    assert_eq!(s.row(&p).await["remote"], json!(true));
    assert!(!link_enabled(&s).await);
    let log = activity(&s).await;
    assert!(
        !log.iter().any(|e| e["action"] == "remote_link.enabled"),
        "{log:?}"
    );
}
