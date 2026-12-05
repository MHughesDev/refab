//! `GET /v1/app/socket` over a real TCP connection: who may open it, what
//! it forwards, and what it refuses.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{self, Message};
use tokio_tungstenite::{WebSocketStream, client_async};

use super::*;
use crate::assistant::cards::PRINTER_PICKED;
use crate::clock::Clock;
use crate::listen::Side;
use crate::listen::testing::{LAN_PEER, LOOPBACK_PEER};
use crate::notifications::{AppEvent, EventKind};
use crate::tools::ToolOutput;

type Ws = WebSocketStream<TcpStream>;

/// Serve `world`'s `side` listener on a real port.
async fn serve(world: &World, side: Side) -> String {
    let peer = match side {
        Side::Lan => LAN_PEER,
        Side::Loopback => LOOPBACK_PEER,
    };
    let router = world.at(side, peer);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    addr.to_string()
}

/// Open the socket with `token`; the HTTP status on refusal.
async fn open(addr: &str, token: Option<&str>) -> Result<Ws, u16> {
    let mut req = format!("ws://{addr}/v1/app/socket")
        .into_client_request()
        .unwrap();
    if let Some(t) = token {
        req.headers_mut()
            .insert("authorization", format!("Bearer {t}").parse().unwrap());
    }
    let stream = TcpStream::connect(addr).await.unwrap();
    match client_async(req, stream).await {
        Ok((ws, _)) => Ok(ws),
        Err(tungstenite::Error::Http(res)) => Err(res.status().as_u16()),
        Err(e) => panic!("handshake: {e}"),
    }
}

/// The next frame within two seconds, as JSON.
async fn next(ws: &mut Ws) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .expect("a frame in time")
            .expect("the socket is open")
            .expect("a frame");
        if let Message::Text(t) = msg {
            return serde_json::from_str(t.as_str()).unwrap();
        }
    }
}

/// Frames until one of `kind` arrives (that one included).
async fn until(ws: &mut Ws, kind: &str) -> Vec<Value> {
    let mut out = Vec::new();
    loop {
        let f = next(ws).await;
        let done = f["type"] == kind;
        out.push(f);
        if done {
            return out;
        }
    }
}

async fn send(ws: &mut Ws, frame: Value) {
    ws.send(Message::text(frame.to_string())).await.unwrap();
}

/// Only a person opens the socket: a paired phone on the local network, the
/// tray on loopback. No credential, a wrong-listener credential, a removed
/// phone or a forged one gets `401`; an agent gets `403`.
#[tokio::test]
async fn socket_requires_phone_credential() {
    let (world, _a) = setup(FakeModel::new(vec![]), FakeTools::new(), Limits::default()).await;
    let lan = serve(&world, Side::Lan).await;
    let loopback = serve(&world, Side::Loopback).await;
    let (_, phone) = world.pair_phone("Pixel").await;
    let (_, agent) = world.grant(json!(["view", "print"])).await;
    let removed = {
        let (id, cred) = world.pair_phone("Gone").await;
        world.pairing.phones().remove(&id).await.unwrap();
        cred
    };
    let forged = format!("rfp.pho_x.{}", "0".repeat(64));

    for token in [
        None,
        Some("nonsense"),
        Some(world.tray()),
        Some(agent.as_str()),
        Some(removed.as_str()),
        Some(forged.as_str()),
    ] {
        assert_eq!(open(&lan, token).await.err(), Some(401), "LAN, {token:?}");
    }
    assert_eq!(open(&loopback, None).await.err(), Some(401));
    assert_eq!(open(&loopback, Some(&phone)).await.err(), Some(401));
    assert_eq!(open(&loopback, Some(&agent)).await.err(), Some(403));

    let mut ws = open(&lan, Some(&phone)).await.expect("the phone opens it");
    let first = next(&mut ws).await;
    assert_eq!(
        first,
        json!({"type": "assistant.status", "available": true, "provider": "anthropic"})
    );
    let mut tray = open(&loopback, Some(world.tray()))
        .await
        .expect("the tray opens it");
    assert_eq!(next(&mut tray).await["type"], "assistant.status");

    // A plain GET (no upgrade) is refused.
    let (code, _) = crate::listen::testing::call(
        &world.lan,
        axum::http::Method::GET,
        "/v1/app/socket",
        Some(&phone),
        None,
    )
    .await;
    assert_eq!(code, axum::http::StatusCode::BAD_REQUEST);
}

/// The socket carries the chat (the echo of the person's message, the
/// reply, the cards and the status) and every in-app event, to every open
/// socket.
#[tokio::test]
async fn socket_forwards_app_events() {
    let model = FakeModel::new(vec![
        tool("tu_1", "pick_best_printer", json!({})),
        text("Pick a printer."),
    ]);
    let tools = FakeTools::new();
    tools.answer(
        "pick_best_printer",
        Ok(ToolOutput {
            result: json!({"candidates": [{"printer_id": "prn_1", "name": "X1"}]}),
            summary: "One printer fits.".into(),
        }),
    );
    let (world, _a) = setup(model.clone(), tools, Limits::default()).await;
    let lan = serve(&world, Side::Lan).await;
    let (_, phone) = world.pair_phone("Pixel").await;
    let (_, tablet) = world.pair_phone("Tablet").await;
    let mut ws = open(&lan, Some(&phone)).await.unwrap();
    let mut other = open(&lan, Some(&tablet)).await.unwrap();
    next(&mut ws).await;
    next(&mut other).await;

    let event = AppEvent {
        event_id: "evt_1".into(),
        at: world.clock.now(),
        kind: EventKind::JobCompleted,
        title: "Bracket finished on X1".into(),
        detail: None,
        job_id: None,
        printer_id: None,
        approval_request_id: None,
        design_id: None,
        project_id: None,
    };
    world.app.notifier.publish(event.clone());
    for socket in [&mut ws, &mut other] {
        let f = until(socket, "event").await.pop().unwrap();
        assert_eq!(f["event"], serde_json::to_value(&event).unwrap());
        assert_eq!(f["event"]["kind"], "job.completed");
    }

    send(
        &mut ws,
        json!({"type": "user.text", "message_id": "m-1", "text": "Which printer?"}),
    )
    .await;
    let frames = until(&mut ws, "assistant.text").await;
    assert!(
        frames
            .iter()
            .any(|f| f
                == &json!({"type": "user.text", "message_id": "m-1", "text": "Which printer?"}))
    );
    let card = frames
        .iter()
        .find(|f| f["type"] == "assistant.a2ui")
        .expect("a card");
    assert_eq!(
        card["payload"]["createSurface"]["components"][0]["component"],
        "PrinterPicker"
    );
    assert_eq!(frames.last().unwrap()["text"], "Pick a printer.");
    // The other phone sees the same conversation.
    let seen = until(&mut other, "assistant.text").await;
    assert!(seen.iter().any(|f| f["type"] == "user.text"));

    // The picker's action comes back as the person's next message.
    let surface = card["payload"]["createSurface"]["surfaceId"]
        .as_str()
        .unwrap();
    send(
        &mut ws,
        json!({"type": "a2ui", "message": {"version": "1.0", "action": {
            "name": PRINTER_PICKED, "surfaceId": surface, "sourceComponentId": "root",
            "timestamp": "2026-09-21T10:00:00Z", "context": {"printerId": "prn_1"}}}}),
    )
    .await;
    until(&mut ws, "assistant.text").await;
    let last = serde_json::to_string(&model.turns().last().unwrap().messages).unwrap();
    assert!(
        last.contains("printer_picked") && last.contains("prn_1"),
        "{last}"
    );
}

/// No human-only action passes through the socket, in any form: a frame
/// type naming one, an A2UI function call, an action from a human-only or
/// unknown card, or a message naming a human-only component. Each gets an
/// `error` frame and changes nothing.
#[tokio::test]
async fn socket_never_accepts_human_only_action() {
    let model = FakeModel::new(vec![]);
    let tools = FakeTools::new();
    let (world, a) = setup(model.clone(), tools.clone(), Limits::default()).await;
    let lan = serve(&world, Side::Lan).await;
    let (_, phone) = world.pair_phone("Pixel").await;
    let mut ws = open(&lan, Some(&phone)).await.unwrap();
    next(&mut ws).await;

    // Place an approval card the way the Assistant does.
    let approval = crate::assistant::cards::approval("apr_1").unwrap();
    let approval_surface = approval.surface_id.clone();

    let a2ui = |message: Value| json!({"type": "a2ui", "message": message});
    let action = |name: &str, surface: &str, context: Value| {
        a2ui(
            json!({"version": "1.0", "action": {"name": name, "surfaceId": surface,
            "sourceComponentId": "root", "timestamp": "2026-09-21T10:00:00Z", "context": context}}),
        )
    };
    let attempts: Vec<(Value, &str)> = vec![
        (json!({"type": "approve", "job_id": "job_1"}), "human_only"),
        (
            json!({"type": "job.approve", "approval_request_id": "apr_1"}),
            "human_only",
        ),
        (
            json!({"type": "bed_clear", "job_id": "job_1"}),
            "human_only",
        ),
        (
            json!({"type": "cancel_job", "job_id": "job_1"}),
            "human_only",
        ),
        (
            json!({"type": "stop_printer", "printer_id": "prn_1"}),
            "human_only",
        ),
        (json!({"type": "kill_switch"}), "human_only"),
        (
            json!({"type": "settings.patch", "set": {"approval_mode": "auto_approve"}}),
            "human_only",
        ),
        (json!({"type": "secret", "value": "1234"}), "human_only"),
        (
            a2ui(
                json!({"version": "1.0", "callFunction": {"call": "approveJob", "args": {"approvalRequestId": "apr_1"}}}),
            ),
            "human_only",
        ),
        (
            action(
                "approve",
                &approval_surface,
                json!({"x": {"@call": "approveJob", "args": {}}}),
            ),
            "human_only",
        ),
        (
            action("approveJob", &approval_surface, json!({})),
            "human_only",
        ),
        (
            action(
                "approve",
                &approval_surface,
                json!({"approvalRequestId": "apr_1"}),
            ),
            "not_allowed",
        ),
        (
            action(PRINTER_PICKED, "srf_unknown", json!({"printerId": "prn_1"})),
            "not_allowed",
        ),
        (
            action(
                PRINTER_PICKED,
                "srf_x",
                json!({"card": {"component": "ApprovalCard"}}),
            ),
            "not_allowed",
        ),
        (
            a2ui(json!({"version": "1.0", "createSurface": {"surfaceId": "s", "catalogId": "c"}})),
            "not_allowed",
        ),
        (
            json!({"type": "user.text", "message_id": "m1", "text": "hi", "approve": true}),
            "bad_frame",
        ),
        (
            json!({"type": "user.file", "file_id": "fil_nope", "name": "x.stl"}),
            "bad_frame",
        ),
    ];
    for (frame, code) in &attempts {
        send(&mut ws, frame.clone()).await;
        let f = until(&mut ws, "error").await.pop().unwrap();
        assert!(f["error"].is_null());
        assert_eq!(f["code"], *code, "{frame}");
    }
    // A binary frame is refused too.
    ws.send(Message::binary(b"{}".to_vec())).await.unwrap();
    assert_eq!(
        until(&mut ws, "error").await.pop().unwrap()["code"],
        "bad_frame"
    );

    // Nothing happened: no model request, no tool call, nothing stored.
    assert!(model.requests().is_empty());
    assert!(tools.calls().is_empty());
    let (stored,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM assistant_messages")
        .fetch_one(world.app.db.pool())
        .await
        .unwrap();
    assert_eq!(stored, 0);
    assert!(!a.takes_action(&approval_surface, "approve"));

    // An oversized frame ends the socket after a `too_large` error.
    let big = "x".repeat(70 * 1024);
    let _ = ws
        .send(Message::text(
            json!({"type": "user.text", "message_id": "m2", "text": big}).to_string(),
        ))
        .await;
    let mut codes = Vec::new();
    while let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_secs(2), ws.next()).await {
        if let Message::Text(t) = msg {
            codes.push(serde_json::from_str::<Value>(t.as_str()).unwrap()["code"].clone());
        }
    }
    assert!(codes.contains(&json!("too_large")), "{codes:?}");
}

/// `design.progress` frames published by the design service reach every
/// open socket in their own shape (`app-socket.md`, "Server → app").
#[tokio::test]
async fn socket_forwards_design_progress() {
    let (world, _a) = setup(FakeModel::new(vec![]), FakeTools::new(), Limits::default()).await;
    let lan = serve(&world, Side::Lan).await;
    let (_, phone) = world.pair_phone("Pixel").await;
    let mut ws = open(&lan, Some(&phone)).await.expect("the phone opens it");
    assert_eq!(next(&mut ws).await["type"], "assistant.status");

    world
        .app
        .notifier
        .publish_design_progress(crate::notifications::DesignProgressFrame {
            design_id: "dsn_1".into(),
            task: "cad.build".into(),
            stage: "building".into(),
            fraction: 0.5,
            message: None,
            queued: false,
        });
    let f = until(&mut ws, "design.progress").await.pop().unwrap();
    assert_eq!(
        f,
        json!({"type": "design.progress", "design_id": "dsn_1", "task": "cad.build",
               "stage": "building", "fraction": 0.5, "queued": false})
    );
}
