//! The Assistant's settings from the chat (M1-32; app-socket.md "Settings",
//! "Proposals", "Cards"; ADR-0037, ADR-0038): an agent proposes
//! `assistant.*` keys with `request_settings_change` and no `printer_id`,
//! and never saves them; a key is never proposed; only the person's
//! `PATCH /v1/assistant/settings` with the `proposal_id` saves it.

use axum::http::{Method, StatusCode};
use refab_protocol::AgentId;
use serde_json::{Value, json};

use super::*;
use crate::assistant::cards::{ASSISTANT, HUMAN_ONLY_FUNCTIONS, for_tool};
use crate::assistant::store;
use crate::listen::testing::{World, call};
use crate::tools::ToolError;

/// A made-up OpenAI-compatible key a hostile model tries to propose.
const PROPOSED_KEY: &str = "sk-proposed-0123456789-NEVER-STORED";

async fn propose(world: &World, agent: &AgentId, input: Value) -> ToolError {
    crate::tools::call(&world.app, agent, "request_settings_change", input)
        .await
        .expect_err("request_settings_change always answers an error")
}

async fn proposals(world: &World) -> Vec<(String, String, String, String, i64, String)> {
    sqlx::query_as(
        "SELECT proposal_id, scope, scope_id, state, base_version, items
         FROM settings_proposals ORDER BY created_at, proposal_id",
    )
    .fetch_all(world.app.db.pool())
    .await
    .unwrap()
}

async fn proposal(world: &World, id: &str) -> Value {
    let (code, res) = call(
        &world.loopback,
        Method::GET,
        &format!("/v1/settings/proposals/{id}"),
        Some(world.tray()),
        None,
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{res}");
    res["proposal"].clone()
}

async fn patch(world: &World, token: &str, body: Value) -> (StatusCode, Value) {
    call(
        &world.loopback,
        Method::PATCH,
        "/v1/assistant/settings",
        Some(token),
        Some(body),
    )
    .await
}

/// An agent may only propose the Assistant's settings: the answer is
/// `settings_change_refused` with a `proposal_id`, nothing changes, and the
/// proposal is the install's, its `base_version` the settings' `version`.
/// Neither the Assistant's grant nor an outside agent can save it (`403
/// human_only` on the route that saves), and no tool writes the keys. A
/// call that mixes an Assistant setting with any other key (the approval
/// mode, a safety key) proposes nothing, and nor does one naming a
/// printer or a value that fails the person's checks.
#[tokio::test]
async fn assistant_keys_proposed_never_saved_by_an_agent() {
    let world = World::new().await;
    let (outside, token) = world
        .grant(json!(["view", "design", "prepare", "print", "control"]))
        .await;
    let mine = assistant_grant(&world.app).await;
    let before = store::settings(&world.app.db).await.unwrap();

    for agent in [&mine, &outside] {
        let e = propose(
            &world,
            agent,
            json!({"changes": {"assistant.provider": "openai_compatible",
                               "assistant.base_url": "http://127.0.0.1:11434/v1",
                               "assistant.model": "llama3.1:8b"},
                   "reason": "You asked for a model on this PC."}),
        )
        .await;
        assert_eq!(e.code, "settings_change_refused");
        let detail = e.detail.clone().unwrap();
        let id = detail["proposal_id"]
            .as_str()
            .expect("a proposal")
            .to_owned();
        assert!(id.starts_with("spr_"));
        assert!(
            detail["where"]["path"]
                .as_str()
                .unwrap()
                .starts_with("settings/assistant?field=assistant."),
            "{detail}"
        );
        let p = proposal(&world, &id).await;
        assert_eq!(p["scope"], "install");
        assert_eq!(p["state"], "waiting");
        assert_eq!(p["base_version"], before.version);
        assert_eq!(p["reason"], "You asked for a model on this PC.");
        let items = p["items"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        for item in items {
            assert_eq!(item["class"], "safety");
        }
        let provider = items
            .iter()
            .find(|i| i["key"] == "assistant.provider")
            .unwrap();
        assert_eq!(provider["now"], "anthropic");
        assert_eq!(provider["proposed"], "openai_compatible");

        // An agent never saves it: the route is a person's.
        let agent_token = if agent == &outside {
            token.clone()
        } else {
            // The Assistant has no token of its own: its grant acts only
            // through the tool layer, which has no saving tool.
            continue;
        };
        let (code, res) = patch(
            &world,
            &agent_token,
            json!({"provider": "openai_compatible", "base_url": "http://127.0.0.1:11434/v1",
                   "model": "llama3.1:8b", "base_version": before.version, "proposal_id": id}),
        )
        .await;
        assert_eq!(code, StatusCode::FORBIDDEN, "{res}");
        assert_eq!(res["error"]["code"], "human_only");
        assert_eq!(proposal(&world, &id).await["state"], "waiting");
    }
    // The Assistant's second proposal superseded its first; the outside
    // agent's waits beside it.
    let states: Vec<String> = proposals(&world).await.into_iter().map(|p| p.3).collect();
    assert_eq!(states, ["waiting", "waiting"]);

    // No tool writes the keys.
    for agent in [&mine, &outside] {
        let p = crate::tools::call(
            &world.app,
            agent,
            "update_printer_setup",
            json!({"printer_ids": ["prn_01J00000000000000000000000"], "changes": {"assistant.model": "x"}, "reason": "asked"}),
        )
        .await
        .unwrap_err();
        assert_ne!(p.code, "ok");
    }

    // Never with a safety key of another kind, the approval mode included:
    // all of `changes` or nothing.
    let count = proposals(&world).await.len();
    for changes in [
        json!({"assistant.model": "claude-opus-5-5", "default_approval_mode": "auto_approve"}),
        json!({"default_approval_mode": "auto_approve", "assistant.model": "claude-opus-5-5"}),
        json!({"assistant.model": "claude-opus-5-5", "assistant.approval_mode": "auto_approve"}),
        json!({"assistant.model": "claude-opus-5-5", "assistant.proposal_id": "spr_1"}),
    ] {
        let e = propose(&world, &mine, json!({"changes": changes})).await;
        assert_eq!(e.code, "settings_change_refused", "{changes}");
        assert!(e.detail.unwrap()["proposal_id"].is_null(), "{changes}");
    }
    // Not for a printer's layer.
    let e = propose(
        &world,
        &mine,
        json!({"printer_id": "prn_01J00000000000000000000000", "changes": {"assistant.model": "claude-opus-5-5"}}),
    )
    .await;
    assert!(e.detail.unwrap_or(Value::Null)["proposal_id"].is_null());
    // A value that fails the person's checks: refused naming the check,
    // nothing proposed. An address the rules refuse is one.
    for changes in [
        json!({"assistant.provider": "openai_compatible", "assistant.base_url": "http://203.0.113.9/v1"}),
        json!({"assistant.model": "Not A Model"}),
        json!({"assistant.monthly_cap_tokens": 0}),
        json!({"assistant.retention_days": "forever"}),
        json!({"assistant.provider": null}),
    ] {
        let e = propose(&world, &mine, json!({"changes": changes})).await;
        assert_eq!(e.code, "settings_change_refused", "{changes}");
        let detail = e.detail.unwrap();
        assert_eq!(detail["invalid"], "invalid_value", "{changes} {detail}");
        assert!(detail["proposal_id"].is_null());
    }
    assert_eq!(proposals(&world).await.len(), count);
    assert_eq!(store::settings(&world.app.db).await.unwrap(), before);
}

/// A proposal never carries a key: one that names either model key, alone
/// or beside Assistant settings, stores nothing, and the value is dropped:
/// not in the database, the activity log, the answer or the files. The
/// answer points to Settings → Assistant, and no card is placed.
#[tokio::test]
async fn proposal_never_carries_a_key() {
    let world = World::new().await;
    let mine = assistant_grant(&world.app).await;
    for changes in [
        json!({"openai_compatible_api_key": PROPOSED_KEY}),
        json!({"model_api_key": PROPOSED_KEY}),
        json!({"assistant.model": "llama3.1:8b", "openai_compatible_api_key": PROPOSED_KEY}),
        json!({"assistant.provider": "anthropic", "model-api-key": PROPOSED_KEY}),
        json!({"assistant.openai_compatible_api_key": PROPOSED_KEY}),
    ] {
        let input = json!({"changes": changes, "reason": PROPOSED_KEY});
        let e = propose(&world, &mine, input.clone()).await;
        assert_eq!(e.code, "settings_change_refused", "{changes}");
        let text = format!("{e:?}");
        assert!(!text.contains(PROPOSED_KEY), "{text}");
        let detail = e.detail.clone().unwrap();
        assert!(detail["secret"].is_string(), "{detail}");
        assert!(detail["proposal_id"].is_null());
        assert!(e.message.contains("Settings → Assistant"), "{}", e.message);
        assert!(
            detail["where"]["path"]
                .as_str()
                .unwrap()
                .starts_with("settings/assistant?field="),
            "{detail}"
        );
        assert!(for_tool("request_settings_change", &input, &Err(e)).is_empty());
    }
    assert!(proposals(&world).await.is_empty());
    assert!(!world.on_disk(PROPOSED_KEY));
}

/// The person saves an Assistant proposal with `PATCH
/// /v1/assistant/settings` and its `proposal_id`: the values on screen
/// (here changed from the proposal's) are saved, the proposal is `saved`,
/// and the activity log names it. Saving it again is `409
/// proposal_closed`; a conflict leaves it waiting; a printer's proposal or
/// an unknown one is `404`; the install's settings route does not save an
/// Assistant proposal. Nothing changes on a refusal.
#[tokio::test]
async fn patch_with_proposal_id_saves_and_closes_it() {
    let world = World::new().await;
    let mine = assistant_grant(&world.app).await;
    let before = store::settings(&world.app.db).await.unwrap();
    let e = propose(
        &world,
        &mine,
        json!({"changes": {"assistant.monthly_cap_tokens": 2_000_000, "assistant.retention_days": 30}}),
    )
    .await;
    let id = e.detail.unwrap()["proposal_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // A stale version: nothing changes and it stays waiting.
    let (code, res) = patch(
        &world,
        world.tray(),
        json!({"monthly_cap_tokens": 3_000_000, "base_version": before.version + 7, "proposal_id": id}),
    )
    .await;
    assert_eq!(code, StatusCode::CONFLICT, "{res}");
    assert_eq!(res["error"]["code"], "version_conflict");
    assert_eq!(proposal(&world, &id).await["state"], "waiting");

    // The install's settings route never saves it.
    let (code, res) = call(
        &world.loopback,
        Method::PATCH,
        "/v1/settings/install",
        Some(world.tray()),
        Some(json!({"set": {"default_approval_mode": "always_ask"}, "proposal_id": id})),
    )
    .await;
    assert_eq!(code, StatusCode::NOT_FOUND, "{res}");
    assert_eq!(proposal(&world, &id).await["state"], "waiting");

    // An unknown proposal.
    let (code, _) = patch(
        &world,
        world.tray(),
        json!({"monthly_cap_tokens": 3_000_000, "proposal_id": "spr_01J00000000000000000000000"}),
    )
    .await;
    assert_eq!(code, StatusCode::NOT_FOUND);
    assert_eq!(store::settings(&world.app.db).await.unwrap(), before);

    // Saved, with the person's own value for the cap.
    let (code, res) = patch(
        &world,
        world.tray(),
        json!({"monthly_cap_tokens": 3_000_000, "retention_days": 30,
               "base_version": before.version, "proposal_id": id}),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{res}");
    assert_eq!(res["settings"]["monthly_cap_tokens"], 3_000_000);
    assert_eq!(res["settings"]["retention_days"], 30);
    assert_eq!(res["settings"]["version"], before.version + 1);
    let p = proposal(&world, &id).await;
    assert_eq!(p["state"], "saved");
    assert!(p["closed_at"].is_number());
    let (logged,): (String,) = sqlx::query_as(
        "SELECT detail FROM activity WHERE action = 'assistant.settings_changed'
         ORDER BY seq DESC LIMIT 1",
    )
    .fetch_one(world.app.db.pool())
    .await
    .unwrap();
    assert!(logged.contains(&id), "{logged}");

    // Again: closed, and nothing changes.
    let after = store::settings(&world.app.db).await.unwrap();
    let (code, res) = patch(
        &world,
        world.tray(),
        json!({"monthly_cap_tokens": 9_000_000, "proposal_id": id}),
    )
    .await;
    assert_eq!(code, StatusCode::CONFLICT, "{res}");
    assert_eq!(res["error"]["code"], "proposal_closed");
    assert_eq!(store::settings(&world.app.db).await.unwrap(), after);

    // A dismissed one is closed too.
    let e = propose(
        &world,
        &mine,
        json!({"changes": {"assistant.retention_days": 90}}),
    )
    .await;
    let id = e.detail.unwrap()["proposal_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (code, _) = call(
        &world.loopback,
        Method::POST,
        &format!("/v1/settings/proposals/{id}/dismiss"),
        Some(world.tray()),
        Some(json!({})),
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    let (code, res) = patch(
        &world,
        world.tray(),
        json!({"retention_days": 90, "proposal_id": id}),
    )
    .await;
    assert_eq!(code, StatusCode::CONFLICT, "{res}");
    assert_eq!(res["error"]["code"], "proposal_closed");
    assert_eq!(store::settings(&world.app.db).await.unwrap(), after);
}

/// The cards for the Assistant's settings (app-socket.md, "Cards"): a
/// proposal is the `SettingsCard` proposal with no printer; a refusal
/// without one is the `assistant` section, which carries no ID at all;
/// `checkAssistantConnection` is human-only and no card refers to it.
#[tokio::test]
async fn assistant_settings_cards() {
    let world = World::new().await;
    let mine = assistant_grant(&world.app).await;
    let root = |cards: &[crate::assistant::cards::Card]| {
        assert_eq!(cards.len(), 1);
        assert!(cards[0].actions.is_empty());
        assert!(
            !cards[0]
                .message
                .to_string()
                .contains("checkAssistantConnection")
        );
        cards[0].message["createSurface"]["components"][0].clone()
    };
    let input = json!({"changes": {"assistant.model": "claude-opus-5-5"}});
    let e = propose(&world, &mine, input.clone()).await;
    let id = e.detail.clone().unwrap()["proposal_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        root(&for_tool("request_settings_change", &input, &Err(e))),
        json!({"id": "root", "component": "SettingsCard", "section": "proposal", "proposalId": id})
    );
    let input = json!({"changes": {"assistant.temperature": 0.2}});
    let e = propose(&world, &mine, input.clone()).await;
    assert!(e.detail.clone().unwrap()["proposal_id"].is_null());
    assert_eq!(
        root(&for_tool("request_settings_change", &input, &Err(e))),
        json!({"id": "root", "component": "SettingsCard", "section": ASSISTANT})
    );
    // A value that fails its check places nothing.
    let input = json!({"changes": {"assistant.monthly_cap_tokens": -1}});
    let e = propose(&world, &mine, input.clone()).await;
    assert!(for_tool("request_settings_change", &input, &Err(e)).is_empty());
    // The section takes no ID.
    use crate::assistant::cards::human_only;
    assert!(human_only("SettingsCard", &[("section", ASSISTANT)]).is_some());
    assert!(
        human_only(
            "SettingsCard",
            &[("section", ASSISTANT), ("printerId", "prn_1")]
        )
        .is_none()
    );
    assert!(
        human_only(
            "SettingsCard",
            &[("section", ASSISTANT), ("proposalId", "spr_1")]
        )
        .is_none()
    );
    assert!(HUMAN_ONLY_FUNCTIONS.contains(&"checkAssistantConnection"));
}
