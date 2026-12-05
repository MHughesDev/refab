//! The activity reader (jobs-api spec, "Activity"): a person only, its
//! filters, and no secret in what it answers.

use axum::http::{Method, StatusCode};
use refab_protocol::PrinterId;
use serde_json::{Value, json};

use super::*;
use crate::listen::testing::{World, call};

async fn write(w: &World, entry: Entry) {
    record_alone(&w.app.db, entry).await.unwrap();
}

fn printer() -> PrinterId {
    PrinterId::parse("prn_01JD7X8K3M5N6P7Q8R9S0T1V2W").unwrap()
}

#[tokio::test]
async fn activity_route_is_person_only_and_has_no_secrets() {
    let w = World::new().await;
    let (phone_id, phone) = w.pair_phone("Ana's Pixel").await;
    let (agent_id, agent) = w.grant(json!(["view", "control"])).await;
    // Entries as writers make them, and one a careless writer might make:
    // secret-named fields at any depth.
    write(
        &w,
        Entry::new(
            ActorRef {
                kind: "agent",
                id: Some(agent_id.to_string()),
            },
            "tool.called",
            Outcome::Ok,
        )
        .printer(&printer())
        .subject("pause_job")
        .detail(json!({"tool": "pause_job", "code": "ok"})),
    )
    .await;
    write(
        &w,
        Entry::new(ActorRef::system(), "careless.write", Outcome::Error).detail(json!({
            "token": agent,
            "nested": {"access_code": "12345678", "keys": ["safety.max_nozzle_c"]},
            "list": [{"api_key": "sk-test-0123456789"}, {"model_api_key": "sk-ant-abc"}],
            "qr_payload": "refab://pair?v=1&c=secretcode",
            "signature": "deadbeef",
            "count": 3,
        })),
    )
    .await;

    // The tray reads it.
    let (status, res) = call(
        &w.loopback,
        Method::GET,
        "/v1/activity?limit=500",
        Some(w.tray()),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{res}");
    let entries = res["activity"].as_array().unwrap();
    assert!(entries.len() >= 3, "{res}");
    assert_eq!(res["next_before"], Value::Null);
    let careless = entries
        .iter()
        .find(|e| e["action"] == "careless.write")
        .unwrap();
    assert_eq!(careless["detail"]["token"], "[removed]");
    assert_eq!(careless["detail"]["nested"]["access_code"], "[removed]");
    assert_eq!(
        careless["detail"]["nested"]["keys"],
        json!(["safety.max_nozzle_c"])
    );
    assert_eq!(careless["detail"]["list"][0]["api_key"], "[removed]");
    assert_eq!(careless["detail"]["list"][1]["model_api_key"], "[removed]");
    assert_eq!(careless["detail"]["qr_payload"], "[removed]");
    assert_eq!(careless["detail"]["signature"], "[removed]");
    assert_eq!(careless["detail"]["count"], 3);
    let text = res.to_string();
    for secret in [
        agent.as_str(),
        phone.as_str(),
        w.tray(),
        "12345678",
        "sk-test-0123456789",
        "sk-ant-abc",
        "secretcode",
        "deadbeef",
    ] {
        assert!(!text.contains(secret), "{secret} in the activity answer");
    }

    // A paired phone is a person too.
    let (status, res) = call(&w.lan, Method::GET, "/v1/activity", Some(&phone), None).await;
    assert_eq!(status, StatusCode::OK, "{res}");
    assert!(!res.to_string().contains(phone.as_str()));

    // An agent is refused before the query is read, even a bad one, and
    // the attempt is logged.
    for path in ["/v1/activity", "/v1/activity?limit=0", "/v1/activity?x=1"] {
        let (status, res) = call(&w.loopback, Method::GET, path, Some(&agent), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {res}");
        assert_eq!(res["error"]["code"], "human_only", "{path}");
        assert!(res.get("activity").is_none());
    }
    let (_, res) = call(
        &w.loopback,
        Method::GET,
        "/v1/activity?actor=agent&limit=500",
        Some(w.tray()),
        None,
    )
    .await;
    let refusals = res["activity"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["action"] == "human_only.refused" && e["actor_id"] == agent_id.as_str())
        .count();
    assert_eq!(refusals, 3, "{res}");

    // Without a credential: nothing.
    let (status, res) = call(&w.loopback, Method::GET, "/v1/activity", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(res.get("activity").is_none());

    // The phone's own entries carry its actor ID, never its credential.
    let (_, res) = call(
        &w.loopback,
        Method::GET,
        &format!("/v1/activity?actor=phone:{phone_id}"),
        Some(w.tray()),
        None,
    )
    .await;
    for e in res["activity"].as_array().unwrap() {
        assert_eq!(e["actor_id"], format!("phone:{phone_id}"));
    }
}

#[tokio::test]
async fn activity_filters_and_pages() {
    let w = World::new().await;
    for i in 0..5 {
        write(
            &w,
            Entry::new(ActorRef::system(), "test.entry", Outcome::Ok)
                .printer(&printer())
                .detail(json!({ "n": i })),
        )
        .await;
    }
    let get = |path: String| {
        let w = &w;
        async move { call(&w.loopback, Method::GET, &path, Some(w.tray()), None).await }
    };

    // The printer's entries, a page of two at a time.
    let base = format!("/v1/activity?printer_id={}&limit=2", printer());
    let (status, first) = get(base.clone()).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let ns = |res: &Value| -> Vec<i64> {
        res["activity"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["detail"]["n"].as_i64().unwrap())
            .collect()
    };
    assert_eq!(ns(&first), [4, 3]);
    let next = first["next_before"].as_str().unwrap().to_owned();
    let (_, second) = get(format!("{base}&before={next}")).await;
    assert_eq!(ns(&second), [2, 1]);
    let next = second["next_before"].as_str().unwrap().to_owned();
    let (_, third) = get(format!("{base}&before={next}")).await;
    assert_eq!(ns(&third), [0]);
    assert_eq!(third["next_before"], Value::Null);

    // By actor kind and one actor, and by time.
    let (_, people) = get("/v1/activity?actor=person".into()).await;
    assert!(
        people["activity"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["actor_kind"] == "person")
    );
    let (_, none) = get("/v1/activity?since=4000000000".into()).await;
    assert_eq!(none["activity"], json!([]));
    let (_, all) = get("/v1/activity?until=4000000000&limit=500".into()).await;
    assert!(all["activity"].as_array().unwrap().len() >= 5);

    // A query that does not fit is refused.
    for bad in [
        "/v1/activity?limit=0",
        "/v1/activity?limit=501",
        "/v1/activity?limit=x",
        "/v1/activity?actor=everyone",
        "/v1/activity?actor=phone:",
        "/v1/activity?printer_id=a/b",
        "/v1/activity?since=-1",
        "/v1/activity?unknown=1",
    ] {
        let (status, res) = get(bad.into()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {res}");
    }
}

#[test]
fn secret_names_are_caught() {
    for name in [
        "token",
        "grant_token",
        "access_code",
        "api_key",
        "openai-compatible-api-key",
        "Authorization",
        "payload",
        "sig",
    ] {
        assert!(secret_name(name), "{name}");
    }
    for name in ["keys", "code", "tool", "origin", "signed_at", "design", "n"] {
        assert!(!secret_name(name), "{name}");
    }
}
