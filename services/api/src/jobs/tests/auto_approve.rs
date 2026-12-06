//! Auto-approve at the server (M2; ADR-0047; safety-policy spec, "Approval
//! modes"; jobs-api spec, "Auto-approve (M2)"): the standing decision, the
//! 7-day acknowledgment, the standing token minted only at idle after the
//! policy is checked again, and every event that ends it.

use refab_protocol::events::{JobFailed, JobFinished, LocalSettings, PauseReason, PrinterState};
use refab_protocol::token::{Approval, BedClear};
use refab_protocol::{AckStatus, BridgeBody, Outcome};
use serde_json::json;

use super::*;
use crate::approvals;
use crate::config::{ChangeRequest, Target};
use crate::jobs::{self, EndReason};

fn person(t: &T) -> Person {
    Person::new(PersonVia::Tray, t.app.install.person_id.clone())
}

fn agent_id(p: &Principal) -> String {
    match p {
        Principal::Agent(a) => a.agent_id().to_string(),
        Principal::Person(_) => unreachable!(),
    }
}

/// A person turns auto-approve on for `agent` (PLA, the default limits)
/// with the acknowledgment, in the app or the tray; `extra` adds keys.
pub(super) async fn turn_on(t: &T, printer: &PrinterId, agent: &Principal, extra: Value) {
    let mut set = json!({
        "approval_mode": "auto_approve",
        "auto_approve.allowed_agents": [agent_id(agent)],
        "auto_approve.materials": ["PLA"],
        "auto_approve.bed_clear_ack": true,
    });
    for (k, v) in extra.as_object().unwrap() {
        set[k] = v.clone();
    }
    crate::config::change_as_person(
        &t.app,
        &person(t),
        &Target::Printer(printer.clone()),
        &ChangeRequest {
            set: serde_json::from_value(set).unwrap(),
            ..ChangeRequest::default()
        },
    )
    .await
    .unwrap();
}

/// The bridge reports the tray's tick (and its last interruption).
pub(super) async fn report_local(
    t: &T,
    client: &mut Client,
    printer: &PrinterId,
    tick: bool,
    interrupted_at: Option<Timestamp>,
) {
    let local = LocalSettings {
        allow_auto_approve: tick,
        interrupted_at,
    };
    client
        .send(
            Some(printer.clone()),
            BridgeBody::PrinterLocalSettings(local.clone()),
        )
        .await;
    let want = serde_json::to_value(&local).unwrap();
    until(async || {
        let row: Option<(Option<String>,)> =
            sqlx::query_as("SELECT local_settings FROM printer_shadow WHERE printer_id = ?")
                .bind(printer.as_str())
                .fetch_optional(t.app.db.pool())
                .await
                .unwrap();
        matches!(row, Some((Some(s),)) if serde_json::from_str::<Value>(&s).ok() == Some(want.clone()))
    })
    .await;
}

/// Auto-approve on for the Assistant, ticked on the PC.
async fn auto_on(t: &T, client: &mut Client, printer: &PrinterId, extra: Value) -> Principal {
    let agent = t.assistant().await;
    turn_on(t, printer, &agent, extra).await;
    report_local(t, client, printer, true, None).await;
    agent
}

async fn mode(t: &T, printer: &PrinterId) -> Value {
    t.printer_layer(printer).await["approval_mode"].clone()
}

/// Wait until the system has turned auto-approve off for `reason`.
async fn wait_off(t: &T, printer: &PrinterId, reason: &str) {
    until(async || mode(t, printer).await == json!("always_ask")).await;
    let layer = t.printer_layer(printer).await;
    assert!(layer.get("auto_approve.bed_clear_ack").is_none(), "{layer}");
    let log = t.activity("auto_approve.turned_off").await;
    let (kind, _, _, detail) = log.last().expect("logged");
    assert_eq!(kind, "system");
    let detail: Value = serde_json::from_str(detail).unwrap();
    assert_eq!(detail["reason"], reason);
    // The version is the system's.
    let (actor,): (String,) = sqlx::query_as(
        "SELECT actor_kind FROM settings_versions WHERE scope = 'printer' AND scope_id = ?
         ORDER BY version DESC LIMIT 1",
    )
    .bind(printer.as_str())
    .fetch_one(t.app.db.pool())
    .await
    .unwrap();
    assert_eq!(actor, "system");
    // The app and the PC are told (published just after the commit).
    until(async || {
        t.events()
            .await
            .iter()
            .any(|e| e.kind.name() == "auto_approve.off" && e.printer_id.as_ref() == Some(printer))
    })
    .await;
}

/// An agent's job asked for: its view.
async fn agent_request(t: &T, agent: &Principal, printer: &PrinterId, gcode: &str) -> JobView {
    let job = t.queue(agent, printer, gcode).await.job_id;
    jobs::request_print(&t.app, agent, &job).await.unwrap()
}

fn approval_code(view: &JobView) -> String {
    view.approval
        .as_ref()
        .expect("an approval need")
        .code
        .clone()
}

/// An agent's job under auto-approve, started with no person: printing.
async fn standing_print(
    t: &T,
    client: &mut Client,
    agent: &Principal,
    printer: &PrinterId,
) -> JobId {
    let view = agent_request(t, agent, printer, PLA).await;
    assert_eq!(view.state, JobState::Queued, "{view:?}");
    assert!(view.approval.is_none());
    let start = t.to_printing(client, &view.job_id).await;
    assert!(matches!(
        token_of(&start).unwrap().unverified_claims().approval,
        Approval::Standing { .. }
    ));
    view.job_id
}

#[tokio::test]
async fn auto_approve_needs_mode_ack_and_tick() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let agent = t.assistant().await;

    // The mode off (`always_ask`): a person is asked.
    let view = agent_request(&t, &agent, &printer, PLA).await;
    assert_eq!(view.state, JobState::AwaitingApproval);
    assert_eq!(approval_code(&view), "approval_required");

    // The mode needs the acknowledgment in the same change.
    let e = crate::config::change_as_person(
        &t.app,
        &person(&t),
        &Target::Printer(printer.clone()),
        &ChangeRequest {
            set: serde_json::from_value(json!({"approval_mode": "auto_approve"})).unwrap(),
            ..ChangeRequest::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(&e), "bed_clear_ack_required");

    // Mode and acknowledgment, the tick off on the PC: asked.
    turn_on(&t, &printer, &agent, json!({})).await;
    let ack = t.printer_layer(&printer).await["auto_approve.bed_clear_ack"].clone();
    assert_eq!(ack["user"], json!(t.app.install.person_id));
    assert_eq!(ack["printer"], json!(printer));
    assert_eq!(ack["at"], json!(t.clock.now()), "the server's clock");
    let view = agent_request(&t, &agent, &printer, PLA).await;
    assert_eq!(view.state, JobState::AwaitingApproval);
    assert_eq!(approval_code(&view), "auto_approve_off_on_pc");
    let pending = view.job_id;
    jobs::cancel(&t.app, &t.tray(), &pending).await.unwrap();

    // All three: queued with no approval request, started with no person.
    report_local(&t, &mut client, &printer, true, None).await;
    let job = standing_print(&t, &mut client, &agent, &printer).await;
    assert_eq!(t.state(&job).await, JobState::Printing);
    let minted = t.activity("job.token_minted").await;
    let detail: Value = serde_json::from_str(&minted.last().unwrap().3).unwrap();
    assert_eq!(detail["approval"], "standing");
}

#[tokio::test]
async fn auto_approve_agent_not_on_list_needs_human() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    auto_on(&t, &mut client, &printer, json!({})).await;
    let other = Principal::Agent(
        crate::grants::GrantRecord {
            grant: t.mcp_agent("Claude Desktop").await,
            kind: "mcp",
            last_used_at: None,
            access: Default::default(),
        }
        .principal(),
    );
    let view = agent_request(&t, &other, &printer, PLA).await;
    assert_eq!(view.state, JobState::AwaitingApproval);
    assert_eq!(approval_code(&view), "agent_not_auto_approved");
    assert!(client.quiet(200).await);
    // Auto-approve stays on for the next job.
    assert_eq!(mode(&t, &printer).await, json!("auto_approve"));
}

#[tokio::test]
async fn auto_approve_daily_limit_needs_human() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let agent = auto_on(
        &t,
        &mut client,
        &printer,
        json!({"auto_approve.max_jobs_per_day": 1}),
    )
    .await;
    let first = standing_print(&t, &mut client, &agent, &printer).await;
    client
        .send(
            Some(printer.clone()),
            BridgeBody::JobFinished(JobFinished {
                job_id: first.clone(),
            }),
        )
        .await;
    t.wait(&first, JobState::Completed).await;

    // One standing start in the last 24 hours: the next one asks.
    let view = agent_request(&t, &agent, &printer, PLA).await;
    assert_eq!(view.state, JobState::AwaitingApproval);
    assert_eq!(approval_code(&view), "daily_limit_reached");
    jobs::cancel(&t.app, &t.tray(), &view.job_id).await.unwrap();

    // A person's job does not count, and is not limited.
    let mine = t.queued(&printer, PLA).await;
    t.to_printing(&mut client, &mine).await;
    client
        .send(
            Some(printer.clone()),
            BridgeBody::JobFinished(JobFinished {
                job_id: mine.clone(),
            }),
        )
        .await;
    t.wait(&mine, JobState::Completed).await;

    // 24 hours after the first start, it no longer counts.
    t.clock.advance(24 * 3600);
    // (A fresh acknowledgment: the first is a day old, still current.)
    // Auto-approved: queued, or already on its way to the idle printer.
    let view = agent_request(&t, &agent, &printer, PLA).await;
    assert!(
        matches!(view.state, JobState::Queued | JobState::Delivering),
        "{view:?}"
    );
    assert!(view.approval.is_none(), "{view:?}");
}

#[tokio::test]
async fn auto_approve_unknown_estimate_needs_human() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let agent = auto_on(&t, &mut client, &printer, json!({})).await;
    // No `;TIME:` in the file: the estimate is unknown.
    let no_time = ";MATERIAL:PLA\n; nozzle_diameter = 0.4\nM140 S60\nM104 S210\nG1 X100 Y100 Z50\n";
    let view = agent_request(&t, &agent, &printer, no_time).await;
    assert_eq!(view.state, JobState::AwaitingApproval);
    assert_eq!(approval_code(&view), "duration_over_limit");
    assert!(client.quiet(200).await);
}

#[tokio::test]
async fn auto_approve_ack_lasts_seven_days() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let agent = auto_on(&t, &mut client, &printer, json!({})).await;

    // A second short of 7 days: still on.
    t.clock.advance(7 * 86_400 - 1);
    jobs::wake(&t.app, &printer);
    let view = agent_request(&t, &agent, &printer, PLA).await;
    assert_eq!(view.state, JobState::Queued, "{view:?}");
    jobs::cancel(&t.app, &t.tray(), &view.job_id).await.unwrap();
    assert_eq!(mode(&t, &printer).await, json!("auto_approve"));

    // 7 days: the system turns it off, and the next start asks.
    t.clock.advance(1);
    jobs::wake(&t.app, &printer);
    wait_off(&t, &printer, "ack_expired").await;
    let view = agent_request(&t, &agent, &printer, PLA).await;
    assert_eq!(view.state, JobState::AwaitingApproval);
    assert_eq!(approval_code(&view), "approval_required");

    // Renewing: the same tick and save, a new time.
    turn_on(&t, &printer, &agent, json!({})).await;
    let ack = t.printer_layer(&printer).await["auto_approve.bed_clear_ack"].clone();
    assert_eq!(ack["at"], json!(t.clock.now()));
}

#[tokio::test]
async fn auto_approve_ended_by_fault_pause() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let agent = auto_on(&t, &mut client, &printer, json!({})).await;
    let job = standing_print(&t, &mut client, &agent, &printer).await;
    // A second agent job waits in the queue under the standing approval.
    let waiting = agent_request(&t, &agent, &printer, PLA).await;
    assert_eq!(waiting.state, JobState::Queued);
    client
        .state(
            &printer,
            PrinterState::Paused {
                reason: PauseReason::Runout,
            },
            Some(&job),
        )
        .await;
    wait_off(&t, &printer, "fault_pause").await;
    // The queued job now waits for a person.
    t.wait(&waiting.job_id, JobState::AwaitingApproval).await;
}

#[tokio::test]
async fn auto_approve_ended_by_cancel_of_started_job() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let agent = auto_on(&t, &mut client, &printer, json!({})).await;
    // Cancelling a job that never started does not end it.
    client.state(&printer, PrinterState::Printing, None).await;
    let queued = agent_request(&t, &agent, &printer, PLA).await;
    assert_eq!(queued.state, JobState::Queued);
    jobs::cancel(&t.app, &t.tray(), &queued.job_id)
        .await
        .unwrap();
    assert_eq!(mode(&t, &printer).await, json!("auto_approve"));
    client.state(&printer, PrinterState::Idle, None).await;

    let job = standing_print(&t, &mut client, &agent, &printer).await;
    jobs::cancel(&t.app, &t.tray(), &job).await.unwrap();
    wait_off(&t, &printer, "job_cancelled").await;
}

#[tokio::test]
async fn auto_approve_ended_by_failed_job() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let agent = auto_on(&t, &mut client, &printer, json!({})).await;
    let job = standing_print(&t, &mut client, &agent, &printer).await;
    client
        .send(
            Some(printer.clone()),
            BridgeBody::JobFailed(JobFailed {
                job_id: job.clone(),
                code: "firmware".into(),
                message: "thermal runaway".into(),
            }),
        )
        .await;
    t.wait(&job, JobState::Failed).await;
    wait_off(&t, &printer, "job_failed").await;
}

#[tokio::test]
async fn auto_approve_ended_by_stop_printer() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    auto_on(&t, &mut client, &printer, json!({})).await;
    crate::fleet::stop_printer(&t.app, &person(&t), &printer)
        .await
        .unwrap();
    client.command_of("printer.emergency_stop").await;
    wait_off(&t, &printer, "stopped").await;
}

#[tokio::test]
async fn auto_approve_ended_by_connection_change() {
    // What a person's connection change (and a network printer's identity
    // check, M2-04) calls.
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let agent = auto_on(&t, &mut client, &printer, json!({})).await;
    client.state(&printer, PrinterState::Printing, None).await;
    let waiting = agent_request(&t, &agent, &printer, PLA).await;
    assert_eq!(waiting.state, JobState::Queued);
    assert!(
        jobs::auto_approve::end(&t.app, &printer, EndReason::ConnectionChanged)
            .await
            .unwrap()
    );
    wait_off(&t, &printer, "connection_changed").await;
    t.wait(&waiting.job_id, JobState::AwaitingApproval).await;
    // Already off: nothing more is written.
    assert!(
        !jobs::auto_approve::end(&t.app, &printer, EndReason::ConnectionChanged)
            .await
            .unwrap()
    );
    assert_eq!(t.activity("auto_approve.turned_off").await.len(), 1);
}

#[tokio::test]
async fn auto_approve_ended_by_bridge_interruption_report() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    auto_on(&t, &mut client, &printer, json!({})).await;
    // An interruption before the acknowledgment: still on.
    let before = t0().checked_add_seconds(-86_400).unwrap();
    report_local(&t, &mut client, &printer, true, Some(before)).await;
    assert!(client.quiet(200).await);
    assert_eq!(mode(&t, &printer).await, json!("auto_approve"));
    // One at or after it, whatever the server saw: off.
    t.clock.advance(60);
    report_local(&t, &mut client, &printer, true, Some(t.clock.now())).await;
    wait_off(&t, &printer, "bridge_interruption").await;
}

#[tokio::test]
async fn completed_print_keeps_auto_approve() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let agent = auto_on(&t, &mut client, &printer, json!({})).await;
    let job = standing_print(&t, &mut client, &agent, &printer).await;
    client
        .send(
            Some(printer.clone()),
            BridgeBody::JobFinished(JobFinished {
                job_id: job.clone(),
            }),
        )
        .await;
    t.wait(&job, JobState::Completed).await;
    client.state(&printer, PrinterState::Idle, None).await;
    assert!(client.quiet(200).await);
    assert_eq!(mode(&t, &printer).await, json!("auto_approve"));
    assert!(t.activity("auto_approve.turned_off").await.is_empty());
    // And the next agent job starts with no person.
    standing_print(&t, &mut client, &agent, &printer).await;
}

#[tokio::test]
async fn standing_token_minted_only_at_idle_for_one_job() {
    let t = T::new().await;
    let (bridge, printer, mut client) = t
        .setup(ender3_with("safety.require_bed_clear", json!(true)))
        .await;
    let agent = auto_on(&t, &mut client, &printer, json!({})).await;
    // The printer is busy: nothing is delivered or minted.
    client.state(&printer, PrinterState::Printing, None).await;
    let first = agent_request(&t, &agent, &printer, PLA).await.job_id;
    let second = agent_request(&t, &agent, &printer, PLA).await.job_id;
    assert!(client.quiet(300).await);
    assert!(t.activity("job.token_minted").await.is_empty());

    // Idle: the first job only.
    client.state(&printer, PrinterState::Idle, None).await;
    let prepare = client.command_of("job.prepare").await;
    assert_eq!(job_of(&prepare), first);
    client.ack(&prepare, AckStatus::Accepted).await;
    client.result(&prepare, Outcome::Ok).await;
    let start = client.command_of("job.start").await;
    let claims = token_of(&start).unwrap().unverified_claims().clone();
    assert_eq!(claims.job_id, first);
    assert_eq!(claims.printer_id, printer);
    assert_eq!(claims.device_id, bridge.device_id);
    assert_eq!(claims.issued_at, t.clock.now());
    assert!(claims.lifetime_secs() <= 120, "{}", claims.lifetime_secs());
    let Approval::Standing {
        ack_by_user,
        ack_at,
        limits,
    } = &claims.approval
    else {
        panic!("{:?}", claims.approval)
    };
    assert_eq!(ack_by_user.as_str(), t.app.install.person_id.as_str());
    assert_eq!(limits.agent_id.to_string(), agent_id(&agent));
    // No `awaiting_bed_clear`: the acknowledgment stands in for it.
    assert_eq!(
        claims.bed_clear,
        Some(BedClear::StandingAck {
            by_user: ack_by_user.clone(),
            at: *ack_at,
        })
    );
    assert!(
        !t.transitions(&first)
            .await
            .iter()
            .any(|r| r.to_state == "awaiting_bed_clear")
    );
    client.ack(&start, AckStatus::Accepted).await;
    t.wait(&first, JobState::Printing).await;
    // The second waits while the first prints.
    assert!(client.quiet(300).await);
    assert_eq!(t.state(&second).await, JobState::Queued);
}

#[tokio::test]
async fn standing_recheck_at_mint_falls_back_to_asking() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let agent = auto_on(&t, &mut client, &printer, json!({})).await;
    let job = agent_request(&t, &agent, &printer, PLA).await.job_id;
    let prepare = client.command_of("job.prepare").await;
    client.ack(&prepare, AckStatus::Accepted).await;
    // Before the file is in the cache, the tick goes off on the PC.
    report_local(&t, &mut client, &printer, false, None).await;
    client.result(&prepare, Outcome::Ok).await;
    t.wait(&job, JobState::AwaitingApproval).await;
    assert_eq!(approval_code(&t.view(&job).await), "auto_approve_off_on_pc");
    assert!(client.quiet(300).await, "no job.start");
    assert!(t.activity("job.token_minted").await.is_empty());
}

#[tokio::test]
async fn person_job_under_auto_approve_still_confirms_bed_clear() {
    let t = T::new().await;
    let (_b, printer, mut client) = t
        .setup(ender3_with("safety.require_bed_clear", json!(true)))
        .await;
    auto_on(&t, &mut client, &printer, json!({})).await;
    let job = t.queued(&printer, PLA).await;
    let prepare = client.command_of("job.prepare").await;
    client.ack(&prepare, AckStatus::Accepted).await;
    client.result(&prepare, Outcome::Ok).await;
    t.wait(&job, JobState::AwaitingBedClear).await;
    assert!(client.quiet(200).await);
    approvals::confirm_bed_clear(&t.app, &t.tray(), &job)
        .await
        .unwrap();
    let start = client.command_of("job.start").await;
    let claims = token_of(&start).unwrap().unverified_claims().clone();
    assert!(matches!(claims.approval, Approval::Human { .. }));
    assert!(matches!(claims.bed_clear, Some(BedClear::Confirmed { .. })));
}

#[tokio::test]
async fn agent_cannot_write_ack_or_daily_limit() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let assistant = t.assistant().await;
    let outside = Principal::Agent(
        crate::grants::GrantRecord {
            grant: t.mcp_agent("Claude Desktop").await,
            kind: "mcp",
            last_used_at: None,
            access: Default::default(),
        }
        .principal(),
    );
    let attempts = [
        json!({"approval_mode": "auto_approve", "auto_approve.bed_clear_ack": true}),
        json!({"auto_approve.bed_clear_ack": {
            "user": t.app.install.person_id, "printer": printer, "at": t.clock.now()
        }}),
        json!({"auto_approve.max_jobs_per_day": 100}),
        json!({"approval_mode": "auto_approve"}),
    ];
    let check = async |who: &Principal| {
        for set in &attempts {
            let before = t.printer_layer(&printer).await;
            let e = crate::config::change(
                &t.app,
                who,
                &Target::Printer(printer.clone()),
                &ChangeRequest {
                    set: serde_json::from_value(set.clone()).unwrap(),
                    ..ChangeRequest::default()
                },
            )
            .await;
            assert!(e.is_err(), "{set}");
            assert_eq!(t.printer_layer(&printer).await, before);
        }
    };
    check(&assistant).await;
    check(&outside).await;

    // Nor while it is on: no renewing, no raising the limit, no
    // acknowledgment from the past.
    auto_on(&t, &mut client, &printer, json!({})).await;
    check(&assistant).await;
    check(&outside).await;

    // A person's acknowledgment naming another time is refused too.
    let e = crate::config::change_as_person(
        &t.app,
        &person(&t),
        &Target::Printer(printer.clone()),
        &ChangeRequest {
            set: serde_json::from_value(json!({"auto_approve.bed_clear_ack": {
                "at": t.clock.now().checked_add_seconds(-3600).unwrap()
            }}))
            .unwrap(),
            ..ChangeRequest::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(&e), "bed_clear_ack_required");
}

/// A person's change of a USB printer's connection setting ends it
/// (safety-policy.md, "What ends it").
#[tokio::test]
async fn auto_approve_ended_by_persons_connection_setting() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    auto_on(&t, &mut client, &printer, json!({})).await;
    crate::config::change_as_person(
        &t.app,
        &person(&t),
        &Target::Printer(printer.clone()),
        &ChangeRequest {
            set: serde_json::from_value(json!({"connection.serial_port": "COM9"})).unwrap(),
            ..ChangeRequest::default()
        },
    )
    .await
    .unwrap();
    wait_off(&t, &printer, "connection_changed").await;
}

/// A capabilities report that holds a network printer for an identity check
/// ends it (safety-policy.md, "What ends it"; printers-api.md, "Network
/// printers (M2)").
#[tokio::test]
async fn auto_approve_ended_by_identity_hold() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    // An OctoPrint is known by its address alone: its reports can hold it.
    sqlx::query("UPDATE printers SET driver = 'octoprint' WHERE printer_id = ?")
        .bind(printer.as_str())
        .execute(t.app.db.pool())
        .await
        .unwrap();
    auto_on(&t, &mut client, &printer, json!({})).await;
    let report = |firmware: &str, x: f64| {
        serde_json::from_value::<refab_protocol::events::CapabilitiesReport>(json!({
            "firmware": firmware,
            "machine_type": "Prusa MK3S",
            "build_volume_mm": {"x": x, "y": 210.0, "z": 210.0},
            "sd_upload": true,
            "auto_temp_report": true,
            "filament_sensor": false,
            "abl": true,
            "camera": false,
            "material_slots": 1,
        }))
        .unwrap()
    };
    // The baseline report holds nothing; auto-approve stays on.
    client
        .send(
            Some(printer.clone()),
            BridgeBody::PrinterCapabilities(Box::new(report("Prusa-Firmware", 250.0))),
        )
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(mode(&t, &printer).await, json!("auto_approve"));
    // Another machine at the address: held, and auto-approve ends.
    client
        .send(
            Some(printer.clone()),
            BridgeBody::PrinterCapabilities(Box::new(report("Marlin", 220.0))),
        )
        .await;
    wait_off(&t, &printer, "identity_check").await;
}
