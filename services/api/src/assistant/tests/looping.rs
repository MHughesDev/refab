//! The agent loop: tools, the grant, the kill switch, secrets, usage,
//! summaries and the degraded states.

use axum::http::{Method, StatusCode};
use refab_protocol::Secret;
use serde_json::{Value, json};

use super::*;
use crate::assistant::context::{SUMMARY_HEADER, estimate_tokens};
use crate::assistant::frames::Unavailable;
use crate::assistant::model::ModelError;
use crate::assistant::source::{ToolLayer, model_tools};
use crate::listen::testing::call;
use crate::secrets::{SecretName, SecretStore};
use crate::tools::{ToolError, ToolOutput};

/// The model is given exactly the tool layer's definitions: the real
/// `tools::registry()`, in order, with nothing added or changed.
#[tokio::test]
async fn assistant_tools_equal_registry() {
    let world = World::new().await;
    set_key(&world).await;
    let model = FakeModel::new(vec![text("hi")]);
    let a = crate::assistant::install(
        &world.app,
        model.clone(),
        Arc::new(ToolLayer),
        Limits::default(),
    );
    say(&a, "What can you do?").await;

    let registry = crate::tools::registry();
    let given = &model.turns()[0].tools;
    assert_eq!(given.len(), registry.len());
    for (t, d) in given.iter().zip(registry) {
        assert_eq!(t.name, d.name);
        assert_eq!(t.description, d.description);
        assert_eq!(t.input_schema, d.input_schema);
    }
    assert_eq!(a.model_tools(), model_tools(registry));

    // The same holds for whatever registry the Assistant is built on.
    let tools = FakeTools::new();
    let model = FakeModel::new(vec![text("hi")]);
    let a = crate::assistant::install(&world.app, model.clone(), tools.clone(), Limits::default());
    say(&a, "And now?").await;
    let names: Vec<_> = model.turns()[0]
        .tools
        .iter()
        .map(|t| t.name.clone())
        .collect();
    assert_eq!(names, ["list_printers", "request_print", "add_printer"]);
    assert_eq!(model.turns()[0].tools, model_tools(&tools.definitions()));
}

/// Every tool call runs under the install's Assistant grant, and its result
/// goes back to the model.
#[tokio::test]
async fn assistant_acts_under_its_grant() {
    let model = FakeModel::new(vec![
        tool("tu_1", "list_printers", json!({})),
        text("You have no printers yet."),
    ]);
    let tools = FakeTools::new();
    let (world, a) = setup(model.clone(), tools.clone(), Limits::default()).await;
    let mut rx = a.subscribe();
    say(&a, "Which printers do I have?").await;

    let grant = assistant_grant(&world.app).await;
    let calls = tools.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, grant);
    assert_eq!(calls[0].1, "list_printers");

    let turns = model.turns();
    assert_eq!(turns.len(), 2);
    let last = serde_json::to_value(&turns[1].messages).unwrap();
    let results = &last[2]["content"][0];
    assert_eq!(results["type"], "tool_result");
    assert_eq!(results["tool_use_id"], "tu_1");
    assert!(
        results["content"]
            .as_str()
            .unwrap()
            .contains("No printers.")
    );
    assert_eq!(texts(&drain(&mut rx)), ["You have no printers yet."]);
}

/// Only the Assistant's grant: never an outside agent's, and with the
/// grant revoked nothing runs at all.
#[tokio::test]
async fn assistant_runs_tools_under_assistant_grant_only() {
    let model = FakeModel::new(vec![
        tool("tu_1", "request_print", json!({"printer_id": "prn_1"})),
        text("Asked."),
    ]);
    let tools = FakeTools::new();
    let (world, a) = setup(model.clone(), tools.clone(), Limits::default()).await;
    let (outside, _) = world.grant(json!(["view", "print"])).await;
    say(&a, "Print the bracket on prn_1").await;
    let mine = assistant_grant(&world.app).await;
    assert_ne!(mine, outside);
    assert!(tools.calls().iter().all(|(agent, _, _)| *agent == mine));
    assert_eq!(tools.calls().len(), 1);

    sqlx::query("UPDATE agent_grants SET revoked = 1 WHERE kind = 'assistant'")
        .execute(world.app.db.pool())
        .await
        .unwrap();
    let mut rx = a.subscribe();
    let before = model.requests().len();
    say(&a, "Print it again").await;
    assert_eq!(
        model.requests().len(),
        before,
        "no model request without a grant"
    );
    assert_eq!(tools.calls().len(), 1, "no tool call without a grant");
    let status = last_status(&drain(&mut rx)).unwrap();
    assert_eq!(status.reason, Some(Unavailable::NotAvailable));
}

/// actor kind, actor ID, action, subject, result.
type ActivityRow = (String, Option<String>, String, Option<String>, String);

/// End to end on the real tool layer: the calls reach `tools::call`, which
/// logs each with the Assistant's grant as the actor, and a request to
/// change the approval mode is refused there, and the refusal reaches the
/// model. (With no printer named there is no printer settings card; the
/// card for a printer is covered in `a2ui.rs`.)
#[tokio::test]
async fn assistant_on_the_real_tool_layer() {
    let world = World::new().await;
    set_key(&world).await;
    let model = FakeModel::new(vec![
        tool("tu_1", "list_printers", json!({})),
        tool(
            "tu_2",
            "request_settings_change",
            json!({"changes": {"default_approval_mode": "auto_approve"}, "reason": "faster"}),
        ),
        text("Only you can change that, in the card below."),
    ]);
    let a = crate::assistant::install(
        &world.app,
        model.clone(),
        Arc::new(ToolLayer),
        Limits::default(),
    );
    let mut rx = a.subscribe();
    say(&a, "List my printers and turn on auto-approve").await;

    let mine = assistant_grant(&world.app).await;
    let rows: Vec<ActivityRow> = sqlx::query_as(
        "SELECT actor_kind, actor_id, action, subject, result FROM activity WHERE action = 'tool.called' ORDER BY seq",
    )
    .fetch_all(world.app.db.pool())
    .await
    .unwrap();
    assert_eq!(rows.len(), 2, "{rows:?}");
    for (kind, actor, _, _, _) in &rows {
        assert_eq!(kind, "agent");
        assert_eq!(actor.as_deref(), Some(mine.as_str()));
    }
    assert_eq!(rows[0].3.as_deref(), Some("list_printers"));
    assert_eq!(rows[0].4, "ok");
    assert_eq!(rows[1].3.as_deref(), Some("request_settings_change"));
    assert_ne!(rows[1].4, "ok");

    let turns = model.turns();
    let results = serde_json::to_string(&turns[2].messages).unwrap();
    assert!(results.contains("settings_change_refused"), "{results}");
    let frames = drain(&mut rx);
    assert!(cards(&frames).is_empty());
    assert_eq!(
        texts(&frames),
        ["Only you can change that, in the card below."]
    );
}

/// The kill switch suspends the Assistant's grant: no request is sent, and
/// a suspension during a turn stops it before the next step.
#[tokio::test]
async fn assistant_suspended_by_kill_switch() {
    let model = FakeModel::new(vec![]);
    let (world, a) = setup(model.clone(), FakeTools::new(), Limits::default()).await;
    suspend_assistant(&world.app).await;
    let mut rx = a.subscribe();
    say(&a, "Hello").await;
    assert!(model.requests().is_empty());
    let status = last_status(&drain(&mut rx)).unwrap();
    assert!(!status.available);
    assert_eq!(status.reason, Some(Unavailable::SuspendedByKillSwitch));
    let (code, overview) = call(
        &world.loopback,
        Method::GET,
        "/v1/assistant",
        Some(world.tray()),
        None,
    )
    .await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(overview["status"]["reason"], "suspended_by_kill_switch");

    // Engaged while a tool runs: the loop stops after that step.
    let model = FakeModel::new(vec![
        tool("tu_1", "list_printers", json!({})),
        tool("tu_2", "list_printers", json!({})),
    ]);
    let tools = FakeTools::suspending();
    let (world, a) = setup(model.clone(), tools.clone(), Limits::default()).await;
    let mut rx = a.subscribe();
    say(&a, "List printers twice").await;
    assert_eq!(model.requests().len(), 1);
    assert_eq!(tools.calls().len(), 1);
    let status = last_status(&drain(&mut rx)).unwrap();
    assert_eq!(status.reason, Some(Unavailable::SuspendedByKillSwitch));
    drop(world);
}

/// No secret reaches the model: not the model API key, not any other
/// secret in the store, not a credential. The key is used only for the
/// request's authentication (checked by the fake model).
#[tokio::test]
async fn secret_never_in_model_context() {
    let model = FakeModel::new(vec![
        tool(
            "tu_1",
            "add_printer",
            json!({"device_id": "dev_1", "discovery_key": "usb:COM3", "name": "Ender 3"}),
        ),
        text("Pick its machine profile in the card."),
    ]);
    let tools = FakeTools::new();
    tools.answer(
        "add_printer",
        Ok(ToolOutput {
            result: json!({"printer_id": "prn_1", "in_allow_list": true}),
            summary: "Added Ender 3; pick its machine profile.".into(),
        }),
    );
    let (world, a) = setup(model.clone(), tools, Limits::default()).await;
    let signing = "signing-key-0123456789-SECRET";
    world
        .secrets
        .put(
            &SecretName::new(SecretName::APPROVAL_TOKEN_SIGNING_KEY).unwrap(),
            &Secret::new(signing),
        )
        .await
        .unwrap();
    let access = "ACCESS-CODE-87654321";
    world
        .secrets
        .put(
            &SecretName::new("printer.prn-1.access-code").unwrap(),
            &Secret::new(access),
        )
        .await
        .unwrap();
    let (_, phone) = world.pair_phone("Pixel").await;
    let mut rx = a.subscribe();
    say(&a, "Add my Ender 3").await;
    a.add_note("settings.changed: something changed")
        .await
        .unwrap();
    say(&a, "Thanks").await;

    let seen = model.seen();
    for secret in [KEY, signing, access, world.tray(), phone.as_str()] {
        assert!(!seen.contains(secret), "a secret reached the model");
    }
    assert!(
        !world.on_disk(KEY),
        "the key is not in the conversation store"
    );
    // The settings card carries no value, only the printer and section.
    let frames = drain(&mut rx);
    let all = serde_json::to_string(&cards(&frames)).unwrap();
    assert!(all.contains("SettingsCard") && all.contains("machine_profile"));
    for secret in [KEY, signing, access] {
        assert!(!all.contains(secret));
    }
    let (_, conversation) = call(
        &world.loopback,
        Method::GET,
        "/v1/assistant/conversation",
        Some(world.tray()),
        None,
    )
    .await;
    assert!(!conversation.to_string().contains(KEY));
}

/// Tokens are counted per calendar month (UTC), shown by `GET
/// /v1/assistant`, and refused past the cap until the next month.
#[tokio::test]
async fn usage_shown_and_capped_per_month() {
    let model = FakeModel::new(vec![]);
    let (world, a) = setup(model.clone(), FakeTools::new(), Limits::default()).await;
    let (_, phone) = world.pair_phone("Pixel").await;
    let (_, agent) = world.grant(json!(["view"])).await;

    // Only a person sets the cap; an agent gets 403 human_only.
    for path in ["/v1/assistant", "/v1/assistant/conversation"] {
        let (code, res) = call(&world.loopback, Method::GET, path, Some(&agent), None).await;
        assert_eq!(code, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(res["error"]["code"], "human_only");
    }
    let (code, res) = call(
        &world.loopback,
        Method::PATCH,
        "/v1/assistant/settings",
        Some(&agent),
        Some(json!({"monthly_cap_tokens": 1_000_000_000})),
    )
    .await;
    assert_eq!(code, StatusCode::FORBIDDEN);
    assert_eq!(res["error"]["code"], "human_only");
    let (code, res) = call(
        &world.lan,
        Method::PATCH,
        "/v1/assistant/settings",
        Some(&phone),
        Some(json!({"monthly_cap_tokens": 30})),
    )
    .await;
    assert_eq!(code, StatusCode::OK, "{res}");
    assert_eq!(res["settings"]["monthly_cap_tokens"], 30);
    let (code, _) = call(
        &world.lan,
        Method::PATCH,
        "/v1/assistant/settings",
        Some(&phone),
        Some(json!({"monthly_cap_tokens": 0})),
    )
    .await;
    assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY);

    let overview = |w: &World| {
        let (router, tray) = (w.loopback.clone(), w.tray().to_owned());
        async move {
            call(&router, Method::GET, "/v1/assistant", Some(&tray), None)
                .await
                .1
        }
    };
    let o = overview(&world).await;
    assert_eq!(
        o["usage"],
        json!({"month": "2026-09", "used_tokens": 0, "cap_tokens": 30, "estimated": false})
    );
    assert_eq!(o["status"]["available"], true);

    say(&a, "one").await; // 15 tokens
    assert_eq!(overview(&world).await["usage"]["used_tokens"], 15);
    let mut rx = a.subscribe();
    say(&a, "two").await; // 30 tokens: the cap
    let o = overview(&world).await;
    assert_eq!(o["usage"]["used_tokens"], 30);
    assert_eq!(o["status"]["reason"], "usage_cap_reached");
    say(&a, "three").await;
    assert_eq!(model.turns().len(), 2, "no request past the cap");
    let status = last_status(&drain(&mut rx)).unwrap();
    assert_eq!(status.reason, Some(Unavailable::UsageCapReached));
    assert!(status.message.unwrap().contains("limit is reached"));

    // A new month starts at zero; the unanswered message is answered.
    world.clock.advance(10 * 86_400);
    let o = overview(&world).await;
    assert_eq!(
        o["usage"],
        json!({"month": "2026-10", "used_tokens": 0, "cap_tokens": 30, "estimated": false})
    );
    assert_eq!(o["status"]["available"], true);
    a.run_turn().await;
    assert_eq!(model.turns().len(), 3);
    assert_eq!(overview(&world).await["usage"]["used_tokens"], 15);

    // The change was logged with the person who made it.
    let (_, log) = call(
        &world.loopback,
        Method::GET,
        "/v1/activity",
        Some(world.tray()),
        None,
    )
    .await;
    assert!(
        log.to_string().contains("assistant.settings_changed"),
        "{log}"
    );
}

/// A long conversation is summarised: every request stays under the
/// context budget, the summary leads, the latest person messages are kept
/// word for word, and the oldest are gone.
#[tokio::test]
async fn long_conversation_summarised_under_budget() {
    let limits = Limits {
        context_budget_tokens: 2_500,
        keep_user_turns: 2,
        ..Limits::default()
    };
    let model = FakeModel::new(vec![]);
    let (_world, a) = setup(model.clone(), FakeTools::new(), limits).await;
    let long = |n: usize| format!("message {n}: {}", "bracket ".repeat(150));
    for n in 0..12 {
        say(&a, &long(n)).await;
    }
    let summaries = model.requests().len() - model.turns().len();
    assert!(summaries >= 1, "the conversation was summarised");
    for r in model.turns() {
        assert!(
            estimate_tokens(&r) <= limits.context_budget_tokens,
            "a request over the budget: {}",
            estimate_tokens(&r)
        );
    }
    let last = model.turns().pop().unwrap();
    let body = serde_json::to_string(&last.messages).unwrap();
    let first = serde_json::to_value(&last.messages[0]).unwrap();
    assert_eq!(first["role"], "user");
    let lead = first["content"][0]["text"].as_str().unwrap();
    assert!(
        lead.starts_with(SUMMARY_HEADER) && lead.contains(SUMMARY),
        "{lead}"
    );
    assert!(body.contains(&long(11)) && body.contains(&long(10)));
    assert!(!body.contains("message 0:"));
    // No two replies in a row, and none without the person's message.
    let roles: Vec<Value> = last
        .messages
        .iter()
        .map(|m| serde_json::to_value(m.role).unwrap())
        .collect();
    assert!(
        roles
            .windows(2)
            .all(|w| !(w[0] == "assistant" && w[1] == "assistant")),
        "{roles:?}"
    );
    // The summary request saw the old messages, as data.
    let summary_req = model
        .requests()
        .into_iter()
        .find(|r| r.system == crate::assistant::SUMMARY_PROMPT)
        .unwrap();
    assert!(summary_req.tools.is_empty());
    assert!(
        serde_json::to_string(&summary_req)
            .unwrap()
            .contains("message 0:")
    );
}

/// When the model service is down, the person gets a plain status notice
/// (not an error) and the message is answered once it is back. Without a
/// key, or with a refused key, the notice says so.
#[tokio::test]
async fn model_down_returns_degraded_notice() {
    let model = FakeModel::new(vec![
        Err(ModelError::Unreachable(
            crate::assistant::model::Unreach::Timeout,
        )),
        text("Back again."),
        Err(ModelError::Unauthorized { key_sent: true }),
    ]);
    let (world, a) = setup(model.clone(), FakeTools::new(), Limits::default()).await;
    let mut rx = a.subscribe();
    say(&a, "Are you there?").await;
    let frames = drain(&mut rx);
    let status = last_status(&frames).unwrap();
    assert!(!status.available);
    assert_eq!(status.reason, Some(Unavailable::ModelUnreachable));
    assert!(status.message.unwrap().contains("Can't reach the model"));
    assert!(texts(&frames).is_empty());
    let (_, o) = call(
        &world.loopback,
        Method::GET,
        "/v1/assistant",
        Some(world.tray()),
        None,
    )
    .await;
    assert_eq!(o["status"]["reason"], "model_unreachable");

    a.run_turn().await;
    let frames = drain(&mut rx);
    assert_eq!(
        last_status(&frames).unwrap(),
        crate::assistant::frames::Status::up().with_provider("anthropic")
    );
    assert_eq!(texts(&frames), ["Back again."]);

    say(&a, "And now?").await;
    let status = last_status(&drain(&mut rx)).unwrap();
    assert_eq!(status.reason, Some(Unavailable::NoApiKey));

    // No key at all: the model is never asked.
    let model = FakeModel::new(vec![]);
    let world = World::new().await;
    let a = crate::assistant::install(
        &world.app,
        model.clone(),
        FakeTools::new(),
        Limits::default(),
    );
    let mut rx = a.subscribe();
    say(&a, "Hello").await;
    assert!(model.requests().is_empty());
    assert_eq!(
        last_status(&drain(&mut rx)).unwrap().reason,
        Some(Unavailable::NoApiKey)
    );
}

/// A tool error goes back to the model as an error result; the Assistant
/// decides nothing from it.
#[tokio::test]
async fn tool_errors_reach_the_model() {
    let model = FakeModel::new(vec![
        tool("tu_1", "request_print", json!({})),
        text("Only you can change that."),
    ]);
    let tools = FakeTools::new();
    tools.answer(
        "request_print",
        Err(ToolError::new("scope_missing", "the grant lacks print")),
    );
    let (_world, a) = setup(model.clone(), tools, Limits::default()).await;
    say(&a, "Print it").await;
    let last = serde_json::to_value(&model.turns()[1].messages).unwrap();
    assert_eq!(last[2]["content"][0]["is_error"], true);
    assert!(
        last[2]["content"][0]["content"]
            .as_str()
            .unwrap()
            .contains("scope_missing")
    );
}

/// The step limit ends a runaway turn with a plain message.
#[tokio::test]
async fn step_limit_ends_the_turn() {
    let script = (0..5)
        .map(|n| tool(&format!("tu_{n}"), "list_printers", json!({})))
        .collect();
    let model = FakeModel::new(script);
    let limits = Limits {
        max_steps: 3,
        ..Limits::default()
    };
    let (_world, a) = setup(model.clone(), FakeTools::new(), limits).await;
    let mut rx = a.subscribe();
    say(&a, "Loop").await;
    assert_eq!(model.turns().len(), 3);
    assert!(
        texts(&drain(&mut rx))
            .last()
            .unwrap()
            .contains("stopped after 3 steps")
    );
}
