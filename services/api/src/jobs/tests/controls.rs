//! Manual controls (M1-18; jobs-api spec, "Pause" and "Printer controls";
//! safety policy, "Action classes"): a person pauses, heats and homes; an
//! agent does the same with `control` through the tools; the policy decides
//! before anything is sent, and each command goes to the bridge once with
//! its own ID and expiry.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Method, StatusCode};
use refab_protocol::commands::Axis;
use refab_protocol::events::{Heater, PauseReason, PrinterState};
use refab_protocol::{AckStatus, AgentId, CommandBody};
use serde_json::json;

use super::*;
use crate::fleet::{
    self, HomeRequest, ManualHeater, MoveRequest, SentCommand, SetTemperatureRequest,
};
use crate::jobs;

fn heat(heater: ManualHeater, target_c: f64) -> SetTemperatureRequest {
    SetTemperatureRequest {
        heater,
        index: 0,
        target_c,
    }
}

fn home_all() -> HomeRequest {
    HomeRequest {
        axes: vec![Axis::X, Axis::Y, Axis::Z],
    }
}

/// Wait until the server's shadow of `printer` reports `want`.
async fn shadow(t: &T, printer: &PrinterId, want: impl Fn(&PrinterState) -> bool) {
    until(async || {
        jobs::ctx_of(&t.app, printer)
            .await
            .unwrap()
            .is_some_and(|c| want(&c.state))
    })
    .await;
}

/// One bridge, one printer, a job on it printing, and the printer reporting
/// it.
async fn printing(t: &T, settings: Value) -> (PrinterId, Client, JobId) {
    let (_b, printer, mut client) = t.setup(settings).await;
    let job = t.queued(&printer, PLA).await;
    t.to_printing(&mut client, &job).await;
    client
        .state(&printer, PrinterState::Printing, Some(&job))
        .await;
    shadow(t, &printer, |s| *s == PrinterState::Printing).await;
    (printer, client, job)
}

/// Report the printer paused for `reason` and wait for the job to follow.
async fn paused(t: &T, client: &mut Client, printer: &PrinterId, job: &JobId, reason: PauseReason) {
    client
        .state(printer, PrinterState::Paused { reason }, Some(job))
        .await;
    t.wait(job, JobState::Paused).await;
    shadow(t, printer, |s| matches!(s, PrinterState::Paused { .. })).await;
}

/// The `printer.set_temperature` a command carries.
fn temperature_of(c: &Command) -> (Heater, u8, f64) {
    match c.body() {
        CommandBody::PrinterSetTemperature(s) => (s.heater, s.index, s.target_c),
        other => panic!("not printer.set_temperature: {}", other.type_name()),
    }
}

/// The agent grant ID of an agent principal.
fn agent_id(who: &Principal) -> AgentId {
    match who {
        Principal::Agent(a) => a.agent_id().clone(),
        Principal::Person(_) => panic!("not an agent"),
    }
}

// --- Pause ---------------------------------------------------------------------

#[tokio::test]
async fn person_pauses_print() {
    let t = T::new().await;
    let (printer, mut client, job) = printing(&t, ender3()).await;
    for (who, phone) in [(t.tray(), false), (t.phone().await.0, true)] {
        let view = jobs::pause(&t.app, &who, &job).await.unwrap();
        // Sent; the job stays printing until the printer reports the pause.
        assert_eq!(view.state, JobState::Printing);
        let pause = client.command_of("job.pause").await;
        assert_eq!(job_of_pause(&pause), job);
        assert_eq!(pause.printer_id(), Some(&printer));
        client.ack(&pause, AckStatus::Accepted).await;
        paused(&t, &mut client, &printer, &job, PauseReason::Command).await;
        let view = t.view(&job).await;
        assert_eq!(view.pause_reason.as_deref(), Some("command"));

        // A plain pause: the person resumes it (no token).
        jobs::resume(&t.app, &who, &job).await.unwrap();
        let resume = client.command_of("job.resume").await;
        assert!(token_of(&resume).is_none());
        client.ack(&resume, AckStatus::Accepted).await;
        client
            .state(&printer, PrinterState::Printing, Some(&job))
            .await;
        t.wait(&job, JobState::Printing).await;
        shadow(&t, &printer, |s| *s == PrinterState::Printing).await;

        let sent = t.activity("job.pause_sent").await;
        let (kind, id, subject, detail) = sent.last().unwrap();
        assert_eq!(kind, "person");
        assert_eq!(id.as_deref().unwrap().starts_with("phone:"), phone);
        assert_eq!(subject.as_deref(), Some(job.as_str()));
        assert!(detail.contains(pause.id().as_str()), "{detail}");
    }
    assert_eq!(t.activity("job.pause_sent").await.len(), 2);
}

fn job_of_pause(c: &Command) -> JobId {
    match c.body() {
        CommandBody::JobPause(r) => r.job_id.clone(),
        other => panic!("not job.pause: {}", other.type_name()),
    }
}

#[tokio::test]
async fn pause_needs_printing_job() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;

    // Ready: nothing to pause.
    let ready = t.queue(&t.tray(), &printer, PLA).await.job_id;
    let e = jobs::pause(&t.app, &t.tray(), &ready).await.unwrap_err();
    assert_eq!(code(&e), "job_not_printing");

    // Printing, but the printer has not said so yet.
    let job = t.queued(&printer, PLA).await;
    t.to_printing(&mut client, &job).await;
    let e = jobs::pause(&t.app, &t.tray(), &job).await.unwrap_err();
    assert_eq!(code(&e), "printer_not_printing");

    // Already paused (here after a fault): nothing more to pause.
    client
        .state(&printer, PrinterState::Printing, Some(&job))
        .await;
    shadow(&t, &printer, |s| *s == PrinterState::Printing).await;
    paused(&t, &mut client, &printer, &job, PauseReason::Runout).await;
    let e = jobs::pause(&t.app, &t.tray(), &job).await.unwrap_err();
    assert_eq!(code(&e), "job_not_printing");

    // Final.
    jobs::cancel(&t.app, &t.tray(), &job).await.unwrap();
    let _cancel = client.command_of("job.cancel").await;
    let e = jobs::pause(&t.app, &t.tray(), &job).await.unwrap_err();
    assert_eq!(code(&e), "job_not_printing");
    assert!(client.quiet(200).await, "no job.pause was sent");
    assert!(t.activity("job.pause_sent").await.is_empty());
}

#[tokio::test]
async fn pause_reaches_bridge_once_with_expiry() {
    let t = T::new().await;
    let (_printer, mut client, job) = printing(&t, ender3()).await;
    let agent = t.assistant().await;
    jobs::pause(&t.app, &t.tray(), &job).await.unwrap();
    let pause = client.command_of("job.pause").await;
    assert!(pause.id().as_str().starts_with("cmd_"));
    assert!(pause.expires_at() > pause.ts());
    assert!(pause.lifetime_secs() <= 600);

    // A double tap, a retried request, an agent at the same time: the first
    // command is still open, so nothing more is sent.
    jobs::pause(&t.app, &t.tray(), &job).await.unwrap();
    jobs::pause(&t.app, &agent, &job).await.unwrap();
    client.ack(&pause, AckStatus::Accepted).await;
    jobs::pause(&t.app, &t.tray(), &job).await.unwrap();
    assert!(client.quiet(200).await, "one job.pause only");
    assert_eq!(t.activity("job.pause_sent").await.len(), 1);

    // It expired without the printer pausing: a new pause is a new command.
    t.clock.advance(pause.lifetime_secs());
    jobs::pause(&t.app, &t.tray(), &job).await.unwrap();
    let again = client.command_of("job.pause").await;
    assert_ne!(again.id(), pause.id());
    assert!(again.ts() >= pause.expires_at());
    assert_eq!(t.activity("job.pause_sent").await.len(), 2);
}

// --- Set a temperature ------------------------------------------------------------

#[tokio::test]
async fn set_temperature_within_cap_only() {
    let t = T::new().await;
    // Caps: the printer's 260/110 °C, and a user cap of 100 °C on the bed.
    let (_b, printer, mut client) = t.setup(ender3_with("safety.max_bed_c", json!(100))).await;
    let phone = t.phone().await.0;

    let sent = fleet::set_temperature(&t.app, &phone, &printer, heat(ManualHeater::Nozzle, 260.0))
        .await
        .unwrap();
    assert_eq!(
        sent,
        SentCommand::SetTemperature {
            heater: ManualHeater::Nozzle,
            index: 0,
            target_c: 260.0
        }
    );
    let c = client.command_of("printer.set_temperature").await;
    assert_eq!(temperature_of(&c), (Heater::Nozzle, 0, 260.0));
    assert!(c.expires_at() > c.ts() && c.lifetime_secs() <= 600);

    fleet::set_temperature(&t.app, &t.tray(), &printer, heat(ManualHeater::Bed, 100.0))
        .await
        .unwrap();
    assert_eq!(
        temperature_of(&client.command_of("printer.set_temperature").await),
        (Heater::Bed, 0, 100.0)
    );

    // Over a cap: refused, with the limit named, and nothing sent.
    for (who, req) in [
        (phone.clone(), heat(ManualHeater::Nozzle, 261.0)),
        (t.tray(), heat(ManualHeater::Bed, 100.5)),
    ] {
        let e = fleet::set_temperature(&t.app, &who, &printer, req)
            .await
            .unwrap_err();
        assert_eq!(code(&e), "over_cap");
        assert!(e.to_string().contains("°C"), "{e}");
    }
    // 0 (off) is always within the cap.
    fleet::set_temperature(&t.app, &phone, &printer, heat(ManualHeater::Bed, 0.0))
        .await
        .unwrap();
    assert_eq!(
        temperature_of(&client.command_of("printer.set_temperature").await),
        (Heater::Bed, 0, 0.0)
    );
    // Not a temperature, or a heater index out of range: a bad request.
    for req in [
        heat(ManualHeater::Nozzle, -1.0),
        SetTemperatureRequest {
            heater: ManualHeater::Nozzle,
            index: 8,
            target_c: 200.0,
        },
    ] {
        let e = fleet::set_temperature(&t.app, &phone, &printer, req)
            .await
            .unwrap_err();
        assert_eq!(code(&e), "bad_request");
    }
    // The same through the agent's tool.
    let agent = agent_id(&t.assistant().await);
    let out = crate::tools::call(
        &t.app,
        &agent,
        "set_temperature",
        json!({"printer_id": printer, "heater": "nozzle", "target_c": 200}),
    )
    .await
    .unwrap();
    assert_eq!(
        out.result,
        json!({"sent": {"type": "printer.set_temperature", "heater": "nozzle", "index": 0, "target_c": 200.0}})
    );
    assert_eq!(
        temperature_of(&client.command_of("printer.set_temperature").await),
        (Heater::Nozzle, 0, 200.0)
    );
    let e = crate::tools::call(
        &t.app,
        &agent,
        "set_temperature",
        json!({"printer_id": printer, "heater": "nozzle", "target_c": 300}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, "over_cap");
    assert!(client.quiet(200).await, "nothing over the cap was sent");

    // Every send is logged with who and what.
    let log = t.activity("printer.set_temperature").await;
    assert_eq!(log.len(), 4);
    assert!(log.iter().any(|(kind, _, _, _)| kind == "agent"));
}

#[tokio::test]
async fn set_temperature_unknown_cap_refused() {
    let t = T::new().await;
    // No user cap and no known printer maximum: the cap is unknown.
    let mut settings = ender3();
    let m = settings.as_object_mut().unwrap();
    m.remove("machine.max_nozzle_c");
    m.remove("machine.max_bed_c");
    let (_b, printer, mut client) = t.setup(settings).await;
    for heater in [ManualHeater::Nozzle, ManualHeater::Bed] {
        let e = fleet::set_temperature(&t.app, &t.tray(), &printer, heat(heater, 50.0))
            .await
            .unwrap_err();
        assert_eq!(code(&e), "cap_unknown", "{heater:?}");
    }
    assert!(client.quiet(200).await, "fail closed: nothing sent");
    // Turning a heater off is always within the cap.
    fleet::set_temperature(&t.app, &t.tray(), &printer, heat(ManualHeater::Nozzle, 0.0))
        .await
        .unwrap();
    assert_eq!(
        temperature_of(&client.command_of("printer.set_temperature").await),
        (Heater::Nozzle, 0, 0.0)
    );
}

#[tokio::test]
async fn set_temperature_refused_while_printing() {
    let t = T::new().await;
    let (printer, mut client, job) = printing(&t, ender3()).await;
    let agent = t.assistant().await;
    for who in [t.tray(), t.phone().await.0, agent.clone()] {
        let e = fleet::set_temperature(&t.app, &who, &printer, heat(ManualHeater::Nozzle, 200.0))
            .await
            .unwrap_err();
        assert_eq!(code(&e), "printer_not_idle");
    }
    let e = crate::tools::call(
        &t.app,
        &agent_id(&agent),
        "set_temperature",
        json!({"printer_id": printer, "heater": "bed", "target_c": 60}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, "printer_not_idle");
    assert!(client.quiet(200).await, "nothing sent while printing");

    // Paused: allowed again (Heat / move needs idle or paused).
    paused(&t, &mut client, &printer, &job, PauseReason::Command).await;
    fleet::set_temperature(
        &t.app,
        &t.tray(),
        &printer,
        heat(ManualHeater::Nozzle, 200.0),
    )
    .await
    .unwrap();
    client.command_of("printer.set_temperature").await;
}

// --- Home ------------------------------------------------------------------------

#[tokio::test]
async fn home_needs_idle_or_paused() {
    let t = T::new().await;
    let (printer, mut client, job) = printing(&t, ender3()).await;
    let phone = t.phone().await.0;

    // Printing: refused, nothing sent.
    let e = fleet::home(&t.app, &phone, &printer, home_all())
        .await
        .unwrap_err();
    assert_eq!(code(&e), "printer_not_idle");
    assert!(client.quiet(200).await);

    // Paused: allowed.
    paused(&t, &mut client, &printer, &job, PauseReason::Command).await;
    let sent = fleet::home(&t.app, &phone, &printer, home_all())
        .await
        .unwrap();
    assert_eq!(
        sent,
        SentCommand::Home {
            axes: vec![Axis::X, Axis::Y, Axis::Z]
        }
    );
    let c = client.command_of("printer.home").await;
    assert!(
        matches!(c.body(), CommandBody::PrinterHome(h) if h.axes == [Axis::X, Axis::Y, Axis::Z])
    );
    assert!(c.expires_at() > c.ts() && c.lifetime_secs() <= 600);

    // Idle: allowed; one axis is enough.
    jobs::cancel(&t.app, &t.tray(), &job).await.unwrap();
    client.command_of("job.cancel").await;
    client.state(&printer, PrinterState::Idle, None).await;
    shadow(&t, &printer, |s| *s == PrinterState::Idle).await;
    fleet::home(
        &t.app,
        &t.tray(),
        &printer,
        HomeRequest {
            axes: vec![Axis::Z],
        },
    )
    .await
    .unwrap();
    assert!(
        matches!(client.command_of("printer.home").await.body(), CommandBody::PrinterHome(h) if h.axes == [Axis::Z])
    );

    // Busy, offline or in error: refused.
    for state in [
        PrinterState::Busy,
        PrinterState::Offline,
        PrinterState::Error {
            code: "E1".into(),
            message: "thermal runaway".into(),
        },
    ] {
        client.state(&printer, state.clone(), None).await;
        shadow(&t, &printer, |s| *s == state).await;
        let e = fleet::home(&t.app, &t.tray(), &printer, home_all())
            .await
            .unwrap_err();
        assert_eq!(code(&e), "printer_not_idle", "{state:?}");
    }
    // No axes, or an axis twice: a bad request.
    for axes in [vec![], vec![Axis::X, Axis::X]] {
        let e = fleet::home(&t.app, &t.tray(), &printer, HomeRequest { axes })
            .await
            .unwrap_err();
        assert_eq!(code(&e), "bad_request");
    }
    assert!(client.quiet(200).await);
    assert_eq!(t.activity("printer.home").await.len(), 2);
}

// --- Move ------------------------------------------------------------------------

fn jog(x_mm: Option<f64>, y_mm: Option<f64>, z_mm: Option<f64>, feed: Option<f64>) -> MoveRequest {
    MoveRequest {
        x_mm,
        y_mm,
        z_mm,
        feedrate_mm_min: feed,
    }
}

/// An agent with Full access jogs an idle printer: exactly one
/// `printer.move` with the values asked, an axis of 0 left out.
#[tokio::test]
async fn agent_moves_axes_once() {
    let t = T::new().await;
    t.set_access(AgentAccess::Full).await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let agent = t.assistant().await;
    let sent = fleet::move_axes(
        &t.app,
        &agent,
        &printer,
        jog(Some(10.0), Some(0.0), Some(-2.0), Some(3000.0)),
    )
    .await
    .unwrap();
    assert_eq!(
        sent,
        SentCommand::Move {
            x_mm: Some(10.0),
            y_mm: None,
            z_mm: Some(-2.0),
            feedrate_mm_min: Some(3000.0),
        }
    );
    let c = client.command_of("printer.move").await;
    match c.body() {
        CommandBody::PrinterMove(m) => {
            assert_eq!(
                (m.x_mm, m.y_mm, m.z_mm, m.feedrate_mm_min),
                (Some(10.0), None, Some(-2.0), Some(3000.0))
            );
        }
        other => panic!("not printer.move: {}", other.type_name()),
    }
    assert!(c.expires_at() > c.ts() && c.lifetime_secs() <= 600);
    assert!(client.quiet(200).await, "sent once");

    // Through the tool: the same, and no feed rate leaves it to the bridge.
    let out = crate::tools::call(
        &t.app,
        &agent_id(&agent),
        "move_axes",
        json!({"printer_id": printer, "z_mm": 5}),
    )
    .await
    .unwrap();
    assert_eq!(
        out.result,
        json!({"sent": {"type": "printer.move", "z_mm": 5.0}})
    );
    assert_eq!(
        out.summary,
        format!("Sent to printer {printer}: move Z +5 mm.")
    );
    let c = client.command_of("printer.move").await;
    assert!(
        matches!(c.body(), CommandBody::PrinterMove(m) if m.z_mm == Some(5.0) && m.x_mm.is_none() && m.feedrate_mm_min.is_none())
    );
    assert!(client.quiet(200).await, "sent once");
    let log = t.activity("printer.move").await;
    assert_eq!(log.len(), 2);
    assert!(log.iter().all(|(kind, ..)| kind == "agent"));
}

/// A move that does not fit is a bad request, and nothing is sent.
#[tokio::test]
async fn move_that_does_not_fit_is_bad_request() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let agent = t.assistant().await;
    for req in [
        jog(None, None, None, None),
        jog(Some(0.0), Some(0.0), Some(0.0), Some(1200.0)),
        jog(Some(f64::NAN), None, None, None),
        jog(None, None, Some(f64::INFINITY), None),
        // The Ender's build volume is 220 x 220 x 250.
        jog(Some(220.5), None, None, None),
        jog(None, Some(-221.0), None, None),
        jog(None, None, Some(-250.5), None),
        jog(Some(10.0), None, None, Some(12_000.5)),
        jog(Some(10.0), None, None, Some(0.0)),
        jog(Some(10.0), None, None, Some(-100.0)),
        jog(Some(10.0), None, None, Some(f64::NAN)),
    ] {
        for who in [t.tray(), agent.clone()] {
            let e = fleet::move_axes(&t.app, &who, &printer, req.clone())
                .await
                .unwrap_err();
            assert_eq!(code(&e), "bad_request", "{req:?}");
        }
    }
    for input in [
        json!({"printer_id": printer}),
        json!({"printer_id": printer, "x_mm": 0}),
        json!({"printer_id": printer, "x_mm": 300}),
        json!({"printer_id": printer, "x_mm": 1, "feedrate_mm_min": 12001}),
        json!({"printer_id": printer, "x_mm": 1, "feedrate_mm_min": 0}),
    ] {
        let e = crate::tools::call(&t.app, &agent_id(&agent), "move_axes", input.clone())
            .await
            .unwrap_err();
        assert_eq!(e.code, "bad_input", "{input}");
    }
    assert!(client.quiet(200).await, "nothing sent");
    assert!(t.activity("printer.move").await.is_empty());

    // At the limit: allowed.
    fleet::move_axes(
        &t.app,
        &t.tray(),
        &printer,
        jog(Some(-220.0), None, Some(250.0), Some(12_000.0)),
    )
    .await
    .unwrap();
    client.command_of("printer.move").await;

    // A printer with no build volume known: 500 mm at most.
    let mut settings = ender3();
    settings
        .as_object_mut()
        .unwrap()
        .remove("machine.build_volume_mm");
    let (_b2, other, mut client2) = t.setup(settings).await;
    let e = fleet::move_axes(
        &t.app,
        &t.tray(),
        &other,
        jog(Some(500.5), None, None, None),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&e), "bad_request");
    assert!(client2.quiet(200).await, "nothing sent");
    fleet::move_axes(
        &t.app,
        &t.tray(),
        &other,
        jog(Some(500.0), None, None, None),
    )
    .await
    .unwrap();
    client2.command_of("printer.move").await;
}

/// Under Limited access an agent may not move a printer (no `control`);
/// a person still can.
#[tokio::test]
async fn move_under_limited_refused() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    t.set_access(AgentAccess::Limited).await;
    let agent = t.assistant().await;
    let e = fleet::move_axes(&t.app, &agent, &printer, jog(Some(10.0), None, None, None))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "missing_scope");
    let e = crate::tools::call(
        &t.app,
        &agent_id(&agent),
        "move_axes",
        json!({"printer_id": printer, "x_mm": 10}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, "scope_missing");
    assert!(client.quiet(200).await, "nothing sent for the agent");

    fleet::move_axes(
        &t.app,
        &t.tray(),
        &printer,
        jog(Some(10.0), None, None, None),
    )
    .await
    .unwrap();
    client.command_of("printer.move").await;
}

/// Moving follows `move` in the allowed remote actions and the printer's
/// state, as homing does.
#[tokio::test]
async fn move_needs_move_allowed_and_idle_or_paused() {
    let t = T::new().await;
    let (_b, printer, mut client) = t
        .setup(ender3_with(
            "safety.allowed_remote_actions",
            json!(["start", "resume", "heat"]),
        ))
        .await;
    let e = fleet::move_axes(
        &t.app,
        &t.tray(),
        &printer,
        jog(None, None, Some(1.0), None),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&e), "action_not_allowed");
    assert!(client.quiet(200).await, "nothing sent");

    let (printer, mut client, _job) = printing(&t, ender3()).await;
    let e = fleet::move_axes(
        &t.app,
        &t.tray(),
        &printer,
        jog(None, None, Some(1.0), None),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&e), "printer_not_idle");
    assert!(client.quiet(200).await, "nothing sent while printing");
}

#[tokio::test]
async fn heat_and_move_off_in_allowed_remote_actions_refused() {
    let t = T::new().await;
    let (_b, printer, mut client) = t
        .setup(ender3_with(
            "safety.allowed_remote_actions",
            json!(["start", "resume", "camera"]),
        ))
        .await;
    let agent = t.assistant().await;
    for who in [t.tray(), t.phone().await.0, agent.clone()] {
        let e = fleet::set_temperature(&t.app, &who, &printer, heat(ManualHeater::Bed, 60.0))
            .await
            .unwrap_err();
        assert_eq!(code(&e), "action_not_allowed");
        assert!(e.to_string().contains("heat"), "{e}");
        let e = fleet::home(&t.app, &who, &printer, home_all())
            .await
            .unwrap_err();
        assert_eq!(code(&e), "action_not_allowed");
        assert!(e.to_string().contains("move"), "{e}");
    }
    for (tool, input) in [
        (
            "set_temperature",
            json!({"printer_id": printer, "heater": "bed", "target_c": 60}),
        ),
        ("home", json!({"printer_id": printer, "axes": ["x", "y"]})),
    ] {
        let e = crate::tools::call(&t.app, &agent_id(&agent), tool, input)
            .await
            .unwrap_err();
        assert_eq!(e.code, "action_not_allowed", "{tool}");
    }
    assert!(client.quiet(200).await, "nothing sent");

    // Heat allowed again, move still off.
    t.set_printer_layer(
        &printer,
        ender3_with("safety.allowed_remote_actions", json!(["start", "heat"])),
    )
    .await;
    fleet::set_temperature(&t.app, &t.tray(), &printer, heat(ManualHeater::Bed, 60.0))
        .await
        .unwrap();
    client.command_of("printer.set_temperature").await;
    let e = fleet::home(&t.app, &t.tray(), &printer, home_all())
        .await
        .unwrap_err();
    assert_eq!(code(&e), "action_not_allowed");
}

// --- Agents ------------------------------------------------------------------------

#[tokio::test]
async fn agent_fault_resume_needs_human() {
    let t = T::new().await;
    let (printer, mut client, job) = printing(&t, ender3()).await;
    let agent = agent_id(&t.assistant().await);
    let other = t.mcp_agent("Claude Desktop").await.agent_id;
    for reason in [PauseReason::Runout, PauseReason::Panel] {
        paused(&t, &mut client, &printer, &job, reason).await;
        for a in [&agent, &other] {
            let e = crate::tools::call(&t.app, a, "resume_job", json!({"job_id": job}))
                .await
                .unwrap_err();
            assert_eq!(e.code, "needs_human", "{reason:?}");
            assert!(client.quiet(100).await, "nothing sent for the agent");
        }
        // A person resumes it, with a human token.
        jobs::resume(&t.app, &t.tray(), &job).await.unwrap();
        let resume = client.command_of("job.resume").await;
        assert!(token_of(&resume).is_some());
        client.ack(&resume, AckStatus::Accepted).await;
        client
            .state(&printer, PrinterState::Printing, Some(&job))
            .await;
        t.wait(&job, JobState::Printing).await;
        shadow(&t, &printer, |s| *s == PrinterState::Printing).await;
    }

    // After its own plain pause, the agent may resume, with no token.
    let out = crate::tools::call(&t.app, &agent, "pause_job", json!({"job_id": job}))
        .await
        .unwrap();
    assert_eq!(out.result["job"]["job_id"], json!(job));
    let pause = client.command_of("job.pause").await;
    client.ack(&pause, AckStatus::Accepted).await;
    paused(&t, &mut client, &printer, &job, PauseReason::Command).await;
    let out = crate::tools::call(&t.app, &agent, "resume_job", json!({"job_id": job}))
        .await
        .unwrap();
    assert_eq!(out.result["job"]["state"], "paused");
    assert!(token_of(&client.command_of("job.resume").await).is_none());
    let pauses = t.activity("job.pause_sent").await;
    assert_eq!(pauses.len(), 1);
    assert_eq!(pauses[0].0, "agent");
}

#[tokio::test]
async fn kill_switch_refuses_agent_heat_and_home() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let assistant = t.assistant().await;
    let other = t.mcp_agent("Claude Desktop").await.agent_id;
    crate::kill_switch::engage(&t.app, &t.tray()).await.unwrap();

    for a in [agent_id(&assistant), other.clone()] {
        for (tool, input) in [
            (
                "set_temperature",
                json!({"printer_id": printer, "heater": "nozzle", "target_c": 200}),
            ),
            (
                "home",
                json!({"printer_id": printer, "axes": ["x", "y", "z"]}),
            ),
        ] {
            let e = crate::tools::call(&t.app, &a, tool, input)
                .await
                .unwrap_err();
            assert_eq!(e.code, "suspended_by_kill_switch", "{tool}");
        }
    }
    // The services refuse an agent too, whatever calls them.
    let assistant = t.assistant().await;
    let e = fleet::set_temperature(
        &t.app,
        &assistant,
        &printer,
        heat(ManualHeater::Nozzle, 200.0),
    )
    .await
    .unwrap_err();
    assert_eq!(code(&e), "suspended_by_kill_switch");
    let e = fleet::home(&t.app, &assistant, &printer, home_all())
        .await
        .unwrap_err();
    assert_eq!(code(&e), "suspended_by_kill_switch");
    assert!(client.quiet(200).await, "nothing sent for an agent");

    // A person still can: the kill switch stops agents, not the person's
    // own controls.
    fleet::home(&t.app, &t.tray(), &printer, home_all())
        .await
        .unwrap();
    client.command_of("printer.home").await;
}

// --- The routes ---------------------------------------------------------------------

/// The HTTP routes take a person; an agent's token gets `403 human_only`
/// and uses the tools instead.
#[tokio::test]
async fn control_routes_for_a_person_only() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let mut app = t.app.clone();
    let phones = Arc::new(crate::pairing::Phones::new(
        t.app.secrets.clone(),
        t.app.clock.clone(),
        Arc::new(crate::listen::conns::Connections::default()),
    ));
    let (creds, tray) = crate::auth::Credentials::with_tray(phones, t.app.secrets.clone());
    app.verifier = Arc::new(crate::auth::ListenerVerifier::new(
        crate::listen::Side::Loopback,
        Arc::new(creds),
    ));
    let router: Router =
        crate::http::router(app).layer(MockConnectInfo(LOOPBACK.parse::<SocketAddr>().unwrap()));
    let call = |path: &str, token: &str, body: Option<Value>| {
        let router = router.clone();
        let path = path.to_owned();
        let token = token.to_owned();
        async move {
            // Through the real Device Hub: no transaction is held while the
            // hub writes the command, so the answer never waits on the
            // database's busy timeout (10 s). The bound is well under that
            // but leaves room for a slow CI runner.
            let started = std::time::Instant::now();
            let out =
                crate::listen::testing::call(&router, Method::POST, &path, Some(&token), body)
                    .await;
            assert!(
                started.elapsed() < std::time::Duration::from_secs(2),
                "{path} took {:?}",
                started.elapsed()
            );
            out
        }
    };

    let temp = format!("/v1/printers/{printer}/temperature");
    let home = format!("/v1/printers/{printer}/home");
    let (status, res) = call(
        &temp,
        tray.expose(),
        Some(json!({"heater": "bed", "target_c": 60})),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{res}");
    assert_eq!(
        res,
        json!({"sent": {"type": "printer.set_temperature", "heater": "bed", "index": 0, "target_c": 60.0}})
    );
    client.command_of("printer.set_temperature").await;
    let (status, res) = call(&home, tray.expose(), Some(json!({"axes": ["x", "y"]}))).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{res}");
    assert_eq!(
        res,
        json!({"sent": {"type": "printer.home", "axes": ["x", "y"]}})
    );
    client.command_of("printer.home").await;

    // A refusal is the policy's code and message.
    let (status, res) = call(
        &temp,
        tray.expose(),
        Some(json!({"heater": "nozzle", "target_c": 999})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
    assert_eq!(res["error"]["code"], "over_cap");
    // A body that does not fit.
    for body in [
        json!({"heater": "chamber", "target_c": 40}),
        json!({"heater": "bed"}),
        json!({"heater": "bed", "target_c": 60, "access_code": "x"}),
    ] {
        let (status, res) = call(&temp, tray.expose(), Some(body)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{res}");
    }
    let (status, _) = call(&home, tray.expose(), Some(json!({"axes": []}))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Pause: a job not printing is a conflict.
    let job = t.queue(&t.tray(), &printer, PLA).await.job_id;
    let (status, res) = call(&format!("/v1/jobs/{job}/pause"), tray.expose(), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{res}");
    assert_eq!(res["error"]["code"], "job_not_printing");

    // An agent's token: human_only on every control route, nothing sent.
    let (status, res) = crate::listen::testing::call(
        &router,
        Method::POST,
        "/v1/grants",
        Some(tray.expose()),
        Some(json!({"name": "Claude Desktop", "scopes": ["view", "control"]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{res}");
    let agent = res["token"].as_str().unwrap().to_owned();
    for (path, body) in [
        (temp.clone(), Some(json!({"heater": "bed", "target_c": 60}))),
        (home.clone(), Some(json!({"axes": ["z"]}))),
        (format!("/v1/jobs/{job}/pause"), None),
    ] {
        let (status, res) = call(&path, &agent, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {res}");
        assert_eq!(res["error"]["code"], "human_only");
    }
    assert!(client.quiet(200).await);
}

// --- Heater off and the command lifetime (G-08) -----------------------------------

#[tokio::test]
async fn heater_off_allowed_while_printing() {
    let t = T::new().await;
    // `heat` is not even in the printer's allowed remote actions: turning a
    // heater off is stop-direction (jobs-api spec, "Printer controls").
    let (printer, mut client, _job) = printing(
        &t,
        ender3_with(
            "safety.allowed_remote_actions",
            json!(["start", "resume", "camera"]),
        ),
    )
    .await;
    let agent = t.assistant().await;
    for (who, heater) in [
        (t.tray(), ManualHeater::Nozzle),
        (t.phone().await.0, ManualHeater::Bed),
        (agent.clone(), ManualHeater::Nozzle),
    ] {
        let sent = fleet::set_temperature(&t.app, &who, &printer, heat(heater, 0.0))
            .await
            .unwrap();
        assert_eq!(
            sent,
            SentCommand::SetTemperature {
                heater,
                index: 0,
                target_c: 0.0
            }
        );
        let c = client.command_of("printer.set_temperature").await;
        assert_eq!(temperature_of(&c), (heater.into(), 0, 0.0));
        assert_eq!(c.printer_id(), Some(&printer));
    }
    // The same through the agent's tool.
    let out = crate::tools::call(
        &t.app,
        &agent_id(&agent),
        "set_temperature",
        json!({"printer_id": printer, "heater": "bed", "target_c": 0}),
    )
    .await
    .unwrap();
    assert_eq!(out.result["sent"]["target_c"], json!(0.0));
    assert_eq!(
        temperature_of(&client.command_of("printer.set_temperature").await),
        (Heater::Bed, 0, 0.0)
    );
    let log = t.activity("printer.set_temperature").await;
    assert_eq!(log.len(), 4);
    assert!(
        log.iter().all(|(_, _, _, d)| !d.contains("\"reason\"")),
        "{log:?}"
    );

    // A printer held for an identity check still gets a heater off (and no
    // heating) from the hub's backstop.
    let set = |target_c| {
        CommandBody::PrinterSetTemperature(refab_protocol::commands::SetTemperature {
            heater: Heater::Nozzle,
            index: 0,
            target_c,
        })
    };
    assert!(!crate::fleet::network::held_back(&set(0.0)));
    assert!(crate::fleet::network::held_back(&set(1.0)));

    // With the kill switch engaged an agent cannot; a person always can.
    crate::kill_switch::engage(&t.app, &t.tray()).await.unwrap();
    client.command_of("job.cancel").await;
    let e = crate::tools::call(
        &t.app,
        &agent_id(&t.assistant().await),
        "set_temperature",
        json!({"printer_id": printer, "heater": "bed", "target_c": 0}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, "suspended_by_kill_switch");
    fleet::set_temperature(&t.app, &t.tray(), &printer, heat(ManualHeater::Bed, 0.0))
        .await
        .unwrap();
    client.command_of("printer.set_temperature").await;
}

#[tokio::test]
async fn heating_while_printing_still_refused() {
    let t = T::new().await;
    let (printer, mut client, _job) = printing(&t, ender3()).await;
    let agent = t.assistant().await;
    for who in [t.tray(), t.phone().await.0, agent.clone()] {
        for target_c in [0.5, 1.0, 60.0] {
            let e =
                fleet::set_temperature(&t.app, &who, &printer, heat(ManualHeater::Bed, target_c))
                    .await
                    .unwrap_err();
            assert_eq!(code(&e), "printer_not_idle", "{target_c}");
        }
        let e = fleet::home(&t.app, &who, &printer, home_all())
            .await
            .unwrap_err();
        assert_eq!(code(&e), "printer_not_idle");
    }
    let e = crate::tools::call(
        &t.app,
        &agent_id(&agent),
        "set_temperature",
        json!({"printer_id": printer, "heater": "nozzle", "target_c": 1}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, "printer_not_idle");
    assert!(client.quiet(200).await, "nothing that heats was sent");
}

#[tokio::test]
async fn manual_commands_use_the_printers_command_lifetime() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3_with("command_expiry_s", json!(45))).await;
    let tray = Person::new(PersonVia::Tray, t.app.install.person_id.clone());
    let agent = t.assistant().await;

    fleet::set_temperature(&t.app, &t.tray(), &printer, heat(ManualHeater::Bed, 60.0))
        .await
        .unwrap();
    let c = client.command_of("printer.set_temperature").await;
    assert_eq!(c.lifetime_secs(), 45, "set_temperature");
    fleet::set_temperature(&t.app, &agent, &printer, heat(ManualHeater::Bed, 0.0))
        .await
        .unwrap();
    let c = client.command_of("printer.set_temperature").await;
    assert_eq!(c.lifetime_secs(), 45, "heater off");
    fleet::home(&t.app, &agent, &printer, home_all())
        .await
        .unwrap();
    let c = client.command_of("printer.home").await;
    assert_eq!(c.lifetime_secs(), 45, "home");
    fleet::stop_printer(&t.app, &tray, &printer).await.unwrap();
    let c = client.command_of("printer.emergency_stop").await;
    assert_eq!(c.lifetime_secs(), 45, "emergency stop");

    // The same lifetime as the job runtime's commands.
    let job = t.queued(&printer, PLA).await;
    let prepare = client.command_of("job.prepare").await;
    assert_eq!(prepare.lifetime_secs(), 45, "job.prepare");
    let start = t.to_printing_from(&mut client, &job, prepare).await;
    assert_eq!(start.lifetime_secs(), 45, "job.start");
    client
        .state(&printer, PrinterState::Printing, Some(&job))
        .await;
    shadow(&t, &printer, |s| *s == PrinterState::Printing).await;
    jobs::pause(&t.app, &t.tray(), &job).await.unwrap();
    assert_eq!(client.command_of("job.pause").await.lifetime_secs(), 45);

    // Removing the printer: `printer.remove` has its lifetime too.
    assert!(
        fleet::remove_printer(&t.app, &tray, &printer)
            .await
            .unwrap()
    );
    let c = loop {
        let c = client.next_command(5000).await.expect("printer.remove");
        if c.body().type_name() == "printer.remove" {
            break c;
        }
    };
    assert_eq!(c.lifetime_secs(), 45, "printer.remove");

    // Another printer with no setting: the default of 60 s.
    let (_b2, other, mut client2) = t.setup(ender3()).await;
    fleet::home(&t.app, &t.tray(), &other, home_all())
        .await
        .unwrap();
    assert_eq!(client2.command_of("printer.home").await.lifetime_secs(), 60);
}

// --- Printer queries --------------------------------------------------------------

fn ask(query: refab_protocol::commands::QueryName) -> fleet::query::QueryRequest {
    fleet::query::QueryRequest { query }
}

/// The bridge's side of one `printer.query`: accept it, send `answer` (if
/// any) with its lines, then end it with `outcome`.
async fn answer_query(
    client: &mut Client,
    want: refab_protocol::commands::QueryName,
    data: Value,
    outcome: refab_protocol::Outcome,
) {
    let c = client.command_of("printer.query").await;
    match c.body() {
        CommandBody::PrinterQuery(q) => assert_eq!(q.query, want),
        other => panic!("not printer.query: {}", other.type_name()),
    }
    assert!(c.expires_at() > c.ts() && c.lifetime_secs() <= 600);
    client.ack(&c, AckStatus::Accepted).await;
    if outcome == refab_protocol::Outcome::Ok {
        client
            .send(
                c.printer_id().cloned(),
                refab_protocol::BridgeBody::PrinterQueryAnswer(
                    refab_protocol::events::QueryAnswer {
                        command_id: c.id().clone(),
                        query: want,
                        data: refab_protocol::events::QueryData(data.as_object().cloned().unwrap()),
                        lines: vec![
                            "X:10.00 Y:20.00 Z:0.30 E:0.00 Count X:800 Y:1600 Z:120".into(),
                        ],
                        truncated: false,
                    },
                ),
            )
            .await;
    }
    client.result(&c, outcome).await;
}

/// An agent with only `view` (Limited) asks a named question and gets the
/// printer's answer: `printer.query` goes once, and the call is logged.
#[tokio::test]
async fn agent_queries_printer_with_view_only() {
    use refab_protocol::commands::QueryName;
    let t = T::new().await;
    t.set_access(AgentAccess::Limited).await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let agent = t.assistant().await;
    let data = json!({"x_mm": 10.0, "y_mm": 20.0, "z_mm": 0.3, "e_mm": 0.0});
    let (answer, ()) = tokio::join!(
        fleet::query::query_printer(&t.app, &agent, &printer, ask(QueryName::Position)),
        answer_query(
            &mut client,
            QueryName::Position,
            data.clone(),
            refab_protocol::Outcome::Ok
        ),
    );
    let answer = answer.unwrap();
    assert_eq!(answer.query, QueryName::Position);
    assert_eq!(Value::Object(answer.data), data);
    assert_eq!(answer.lines.len(), 1);
    assert!(!answer.truncated);
    assert!(client.quiet(200).await, "sent once");

    // Through the tool.
    let id = agent_id(&agent);
    let (out, ()) = tokio::join!(
        crate::tools::call(
            &t.app,
            &id,
            "query_printer",
            json!({"printer_id": printer, "query": "endstops"}),
        ),
        answer_query(
            &mut client,
            QueryName::Endstops,
            json!({"endstops": {"x_min": "open", "z_min": "triggered"}}),
            refab_protocol::Outcome::Ok
        ),
    );
    let out = out.unwrap();
    assert_eq!(out.result["query"], "endstops");
    assert_eq!(out.result["data"]["endstops"]["z_min"], "triggered");
    assert!(out.result.get("truncated").is_none(), "{}", out.result);
    assert_eq!(
        out.summary,
        format!("Printer {printer} answered the endstops query (1 line).")
    );
    // G-code text is not a question.
    let e = crate::tools::call(
        &t.app,
        &agent_id(&agent),
        "query_printer",
        json!({"printer_id": printer, "query": "M114"}),
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, "bad_input");
    assert!(client.quiet(200).await, "nothing sent for G-code text");
    let log = t.activity("printer.query").await;
    assert_eq!(log.len(), 2);
    assert!(log.iter().all(|(kind, ..)| kind == "agent"));
}

/// The bridge's gate refusing it is `query_refused` with the gate's reason;
/// a driver that cannot answer is `query_failed` with the bridge's code; no
/// answer in time is `query_failed` `timeout`.
#[tokio::test]
async fn query_refused_or_failed_says_why() {
    use refab_protocol::commands::QueryName;
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let who = t.tray();

    let bridge = async {
        let c = client.command_of("printer.query").await;
        client
            .ack(
                &c,
                AckStatus::Rejected {
                    reason: refab_protocol::RejectReason::PrinterNotIdle,
                },
            )
            .await;
    };
    let (e, ()) = tokio::join!(
        fleet::query::query_printer(&t.app, &who, &printer, ask(QueryName::Settings)),
        bridge
    );
    let e = e.unwrap_err();
    assert_eq!(code(&e), "query_refused");
    match &e {
        crate::error::ServiceError::Detailed { detail, .. } => {
            assert_eq!(detail.as_ref().unwrap()["reason"], "printer_not_idle");
        }
        other => panic!("{other:?}"),
    }

    for reason in ["unsupported", "no_power", "wrong_state"] {
        let (e, ()) = tokio::join!(
            fleet::query::query_printer(&t.app, &who, &printer, ask(QueryName::Endstops)),
            answer_query(
                &mut client,
                QueryName::Endstops,
                json!({}),
                refab_protocol::Outcome::Error {
                    code: reason.into(),
                    message: format!("{reason} for the test"),
                },
            ),
        );
        let e = e.unwrap_err();
        assert_eq!(code(&e), "query_failed", "{reason}");
        match &e {
            crate::error::ServiceError::Detailed { detail, .. } => {
                assert_eq!(detail.as_ref().unwrap()["reason"], reason);
            }
            other => panic!("{other:?}"),
        }
    }

    // Accepted, then nothing.
    let bridge = async {
        let c = client.command_of("printer.query").await;
        client.ack(&c, AckStatus::Accepted).await;
    };
    let (e, ()) = tokio::join!(
        fleet::query::query_within(
            &t.app,
            &who,
            &printer,
            ask(QueryName::BedMesh),
            Duration::from_millis(300),
        ),
        bridge
    );
    let e = e.unwrap_err();
    assert_eq!(code(&e), "query_failed");
    let log = t.activity("printer.query").await;
    assert_eq!(log.len(), 5);
    assert!(log[0].3.contains("query_refused"), "{:?}", log[0]);
    assert!(log[4].3.contains("timeout"), "{:?}", log[4]);
}

/// A query needs the printer idle or paused, not enabled and not any
/// allowed remote action; nothing is sent when the policy refuses.
#[tokio::test]
async fn query_needs_idle_or_paused_not_enabled() {
    use refab_protocol::commands::QueryName;
    let t = T::new().await;
    let (_b, printer, mut client) = t
        .setup(json!({
            "identity.enabled": false,
            "safety.allowed_remote_actions": [],
            "machine.build_volume_mm": {"x": 220.0, "y": 220.0, "z": 250.0},
        }))
        .await;
    let tray = t.tray();
    let (answer, ()) = tokio::join!(
        fleet::query::query_printer(&t.app, &tray, &printer, ask(QueryName::FirmwareInfo)),
        answer_query(
            &mut client,
            QueryName::FirmwareInfo,
            json!({"firmware_name": "Marlin"}),
            refab_protocol::Outcome::Ok
        ),
    );
    assert_eq!(answer.unwrap().data["firmware_name"], "Marlin");

    let (printer, mut client, _job) = printing(&t, ender3()).await;
    let agent = t.assistant().await;
    let e = fleet::query::query_printer(&t.app, &agent, &printer, ask(QueryName::Position))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "printer_not_idle");
    assert!(client.quiet(200).await, "nothing sent while printing");
}
