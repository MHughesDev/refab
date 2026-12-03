//! The job lifecycle against a fake bridge: queue order, acks, results,
//! retries, faults and reconnects (job-lifecycle spec; scenarios S7, S8,
//! S9, S13).

use refab_protocol::events::{JobFailed, JobFinished, JobProgress, PauseReason, PrinterState};
use refab_protocol::token::Approval;
use refab_protocol::{AckStatus, BridgeBody, Outcome, RejectReason};
use serde_json::json;

use super::*;
use crate::files::{FileKind, NewFile};
use crate::jobs::{self, ListJobs};

#[tokio::test]
async fn every_transition_logged_with_actor() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let job = t.queued(&printer, PLA).await;
    t.to_printing(&mut client, &job).await;
    client
        .send(
            Some(printer.clone()),
            BridgeBody::JobFinished(JobFinished {
                job_id: job.clone(),
            }),
        )
        .await;
    t.wait(&job, JobState::Completed).await;

    let log = t.transitions(&job).await;
    let chain: Vec<&str> = log.iter().map(|r| r.to_state.as_str()).collect();
    assert_eq!(
        chain,
        [
            "draft",
            "ready",
            "queued",
            "delivering",
            "starting",
            "printing",
            "completed"
        ]
    );
    // Each starts where the one before ended, and names who did it.
    assert_eq!(log[0].from_state, None);
    for pair in log.windows(2) {
        assert_eq!(
            pair[1].from_state.as_deref(),
            Some(pair[0].to_state.as_str())
        );
    }
    for r in &log {
        assert!(
            ["person", "agent", "bridge", "system"].contains(&r.actor_kind.as_str()),
            "{r:?}"
        );
        if r.actor_kind != "system" {
            assert!(r.actor_id.is_some(), "{r:?}");
        }
    }
    assert_eq!(log[2].actor_kind, "person");
    assert_eq!(log[2].actor_id.as_deref(), Some("tray"));
    assert_eq!(log[6].actor_kind, "bridge");
    // And each is in the activity log too.
    let activity = t.activity("job.transition").await;
    let for_job = activity
        .iter()
        .filter(|(_, _, subject, _)| subject.as_deref() == Some(job.as_str()))
        .count();
    assert_eq!(for_job, log.len() - 1, "every change after creation");
}

#[tokio::test]
async fn one_job_per_printer_in_queue_order() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let first = t.queued(&printer, PLA).await;
    let second = t.queued(&printer, PLA_190).await;

    let prepare = client.command_of("job.prepare").await;
    assert_eq!(job_of(&prepare), first);
    t.to_printing_from(&mut client, &first, prepare).await;
    // The printer is busy with the first: nothing for the second.
    assert!(client.quiet(300).await);
    assert_eq!(t.state(&second).await, JobState::Queued);
    assert_eq!(t.view(&second).await.queue_position, Some(1));

    client
        .send(
            Some(printer.clone()),
            BridgeBody::JobFinished(JobFinished {
                job_id: first.clone(),
            }),
        )
        .await;
    t.wait(&first, JobState::Completed).await;
    client.state(&printer, PrinterState::Idle, None).await;
    let prepare = client.command_of("job.prepare").await;
    assert_eq!(job_of(&prepare), second);
}

#[tokio::test]
async fn not_delivered_never_retried() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3_with("command_expiry_s", json!(1))).await;
    let job = t.queued(&printer, PLA).await;
    let prepare = client.command_of("job.prepare").await;
    assert_eq!(job_of(&prepare), job);
    // No ack: the hub expires it after 1 s.
    t.wait(&job, JobState::NotDelivered).await;
    t.wait_event("job.failed", &job).await;
    // Never sent again, even when the printer reports idle.
    client.state(&printer, PrinterState::Idle, None).await;
    assert!(client.quiet(1500).await);
    assert_eq!(t.state(&job).await, JobState::NotDelivered);
}

#[tokio::test]
async fn cancel_from_every_active_state() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let states = [
        ("ready", false),
        ("awaiting_approval", false),
        ("queued", false),
        ("delivering", true),
        ("awaiting_bed_clear", true),
        ("starting", true),
        ("printing", true),
        ("paused", true),
    ];
    for (state, on_printer) in states {
        let job = t.queue(&t.tray(), &printer, PLA).await.job_id;
        sqlx::query("UPDATE jobs SET state = ? WHERE job_id = ?")
            .bind(state)
            .bind(job.as_str())
            .execute(t.app.db.pool())
            .await
            .unwrap();
        let view = jobs::cancel(&t.app, &t.tray(), &job).await.unwrap();
        assert_eq!(view.state, JobState::Cancelled, "from {state}");
        if on_printer {
            let c = client.command_of("job.cancel").await;
            assert_eq!(job_of(&c), job, "from {state}");
        } else {
            assert!(client.quiet(100).await, "from {state}");
        }
        t.wait_event("job.cancelled", &job).await;
        // A final job cannot be cancelled again.
        let e = jobs::cancel(&t.app, &t.tray(), &job).await.unwrap_err();
        assert_eq!(code(&e), "job_final");
    }
    // An agent cancels with `control`.
    let job = t.queue(&t.tray(), &printer, PLA).await.job_id;
    let view = jobs::cancel(&t.app, &t.assistant().await, &job)
        .await
        .unwrap();
    assert_eq!(view.state, JobState::Cancelled);
}

#[tokio::test]
async fn job_events_drive_state() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;

    // Progress moves a start the ack has not confirmed yet to `printing`.
    let job = t.queued(&printer, PLA).await;
    let prepare = client.command_of("job.prepare").await;
    client.ack(&prepare, AckStatus::Accepted).await;
    client.result(&prepare, Outcome::Ok).await;
    client.command_of("job.start").await;
    t.wait(&job, JobState::Starting).await;
    client
        .send(
            Some(printer.clone()),
            BridgeBody::JobProgress(JobProgress {
                job_id: job.clone(),
                progress_pct: 1.0,
                layer: Some(1),
                eta_s: None,
            }),
        )
        .await;
    t.wait(&job, JobState::Printing).await;
    t.wait_event("job.started", &job).await;

    // A plain pause and back.
    client
        .state(
            &printer,
            PrinterState::Paused {
                reason: PauseReason::Command,
            },
            Some(&job),
        )
        .await;
    t.wait(&job, JobState::Paused).await;
    assert_eq!(t.view(&job).await.pause_reason.as_deref(), Some("command"));
    client
        .state(&printer, PrinterState::Printing, Some(&job))
        .await;
    t.wait(&job, JobState::Printing).await;

    // Finished.
    client
        .send(
            Some(printer.clone()),
            BridgeBody::JobFinished(JobFinished {
                job_id: job.clone(),
            }),
        )
        .await;
    t.wait(&job, JobState::Completed).await;
    t.wait_event("job.completed", &job).await;

    // A second job fails on the printer.
    client.state(&printer, PrinterState::Idle, None).await;
    let job = t.queued(&printer, PLA).await;
    t.to_printing(&mut client, &job).await;
    client
        .send(
            Some(printer.clone()),
            BridgeBody::JobFailed(JobFailed {
                job_id: job.clone(),
                code: "thermal_runaway".into(),
                message: "the hotend did not heat".into(),
            }),
        )
        .await;
    t.wait(&job, JobState::Failed).await;
    let e = t.wait_event("job.failed", &job).await;
    assert!(e.detail.unwrap().contains("thermal_runaway"));
}

/// S7: a start the bridge refuses because the printer is not idle goes back
/// to the queue and later runs with a new command and a new token.
#[tokio::test]
async fn rejected_not_idle_requeues_and_retries_with_fresh_command() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let job = t.queued(&printer, PLA).await;
    let prepare = client.command_of("job.prepare").await;
    client.ack(&prepare, AckStatus::Accepted).await;
    client.result(&prepare, Outcome::Ok).await;
    let start = client.command_of("job.start").await;
    client
        .ack(
            &start,
            AckStatus::Rejected {
                reason: RejectReason::PrinterNotIdle,
            },
        )
        .await;
    t.wait(&job, JobState::Queued).await;
    // It waits for the printer, and the old command is never resent.
    assert!(client.quiet(300).await);

    client.state(&printer, PrinterState::Idle, None).await;
    let prepare2 = client.command_of("job.prepare").await;
    assert_eq!(job_of(&prepare2), job);
    assert_ne!(prepare2.id(), prepare.id());
    client.ack(&prepare2, AckStatus::Accepted).await;
    client.result(&prepare2, Outcome::Ok).await;
    let start2 = client.command_of("job.start").await;
    assert_ne!(start2.id(), start.id());
    let (a, b) = (token_of(&start).unwrap(), token_of(&start2).unwrap());
    assert_ne!(
        a.unverified_claims().token_id,
        b.unverified_claims().token_id,
        "a fresh token"
    );
    assert!(start2.expires_at() > t.clock.now());
    client.ack(&start2, AckStatus::Accepted).await;
    t.wait(&job, JobState::Printing).await;
}

#[tokio::test]
async fn gcode_scan_rejection_fails_job_and_notifies() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let job = t.queued(&printer, PLA).await;
    let prepare = client.command_of("job.prepare").await;
    client.ack(&prepare, AckStatus::Accepted).await;
    client.result(&prepare, Outcome::Ok).await;
    let start = client.command_of("job.start").await;
    client
        .ack(
            &start,
            AckStatus::Rejected {
                reason: RejectReason::GcodeScan,
            },
        )
        .await;
    t.wait(&job, JobState::Failed).await;
    let e = t.wait_event("job.failed", &job).await;
    assert!(e.detail.unwrap().contains("gcode_scan"));
    assert!(t.view(&job).await.reason.unwrap().contains("gcode_scan"));
    // Final: never retried.
    client.state(&printer, PrinterState::Idle, None).await;
    assert!(client.quiet(300).await);
}

/// S8: a fault pause tells the user why.
#[tokio::test]
async fn fault_pause_notifies_with_reason() {
    let t = T::new().await;
    let mut tray = t.app.notifier.subscribe_tray();
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let job = t.queued(&printer, PLA).await;
    t.to_printing(&mut client, &job).await;
    client
        .state(
            &printer,
            PrinterState::Paused {
                reason: PauseReason::Runout,
            },
            Some(&job),
        )
        .await;
    t.wait(&job, JobState::Paused).await;
    assert_eq!(
        t.view(&job).await.pause_reason.as_deref(),
        Some("fault:runout")
    );
    let e = t.wait_event("job.needs_attention", &job).await;
    assert!(e.title.contains("filament ran out"), "{}", e.title);
    assert!(e.detail.unwrap().contains("needs a person"));
    // And on the PC (notifications.windows lists needs_attention by default).
    let n = loop {
        let n = tokio::time::timeout(Duration::from_secs(5), tray.recv())
            .await
            .unwrap()
            .unwrap();
        if n.event_id == e.event_id {
            break n;
        }
    };
    assert_eq!(n.message()["type"], "notification");
    assert_eq!(n.message()["kind"], "needs_attention");
}

/// S8: only a person resumes after a fault, with a `human` token; after a
/// plain pause, an agent's `control` is enough and no token is sent.
#[tokio::test]
async fn fault_resume_requires_human_token() {
    let t = T::new().await;
    let (bridge, printer, mut client) = t.setup(ender3()).await;
    let job = t.queued(&printer, PLA).await;
    t.to_printing(&mut client, &job).await;
    client
        .state(
            &printer,
            PrinterState::Paused {
                reason: PauseReason::Runout,
            },
            Some(&job),
        )
        .await;
    t.wait(&job, JobState::Paused).await;

    let agent = t.assistant().await;
    let e = jobs::resume(&t.app, &agent, &job).await.unwrap_err();
    assert_eq!(code(&e), "needs_human");
    assert!(client.quiet(200).await, "nothing sent for the agent");

    let (phone, _, user) = t.phone().await;
    jobs::resume(&t.app, &phone, &job).await.unwrap();
    let resume = client.command_of("job.resume").await;
    let token = token_of(&resume).expect("a human token after a fault");
    let claims = token.unverified_claims();
    assert!(
        matches!(&claims.approval, Approval::Human { by_user, .. } if by_user.as_str() == user)
    );
    assert_eq!(claims.job_id, job);
    assert_eq!(claims.printer_id, printer);
    assert_eq!(claims.device_id, bridge.device_id);
    assert!(claims.bed_clear.is_none());
    assert!((claims.expires_at.unix_seconds() - claims.issued_at.unix_seconds()) <= 600);
    client.ack(&resume, AckStatus::Accepted).await;
    client
        .state(&printer, PrinterState::Printing, Some(&job))
        .await;
    t.wait(&job, JobState::Printing).await;

    // A plain pause: the agent may resume, without a token.
    client
        .state(
            &printer,
            PrinterState::Paused {
                reason: PauseReason::Command,
            },
            Some(&job),
        )
        .await;
    t.wait(&job, JobState::Paused).await;
    until(async || {
        matches!(
            crate::jobs::ctx_of(&t.app, &printer)
                .await
                .unwrap()
                .unwrap()
                .state,
            PrinterState::Paused { .. }
        )
    })
    .await;
    jobs::resume(&t.app, &agent, &job).await.unwrap();
    let resume = client.command_of("job.resume").await;
    assert!(token_of(&resume).is_none());
}

/// S9: jobs queued while the bridge was away get new commands when it is
/// back, each checked against the policy as it stands then.
#[tokio::test]
async fn queued_jobs_get_fresh_commands_after_reconnect() {
    let t = T::new().await;
    let bridge = t.pair().await;
    let printer = t.add_printer(&bridge.device_id, ender3()).await;
    let hot = t.queued(&printer, PLA).await;
    let cool = t.queued(&printer, PLA_190).await;
    // While it is away, a person lowers the nozzle cap under the first job.
    t.set_printer_layer(&printer, ender3_with("safety.max_nozzle_c", json!(200)))
        .await;
    t.clock.advance(3600);

    let mut client = t.online(&bridge, std::slice::from_ref(&printer)).await;
    let prepare = client.command_of("job.prepare").await;
    assert_eq!(job_of(&prepare), cool, "the over-cap job is never sent");
    assert_eq!(
        prepare.expires_at().unix_seconds(),
        t.clock.now().unix_seconds() + 60
    );
    t.wait(&hot, JobState::Failed).await;
    assert!(t.view(&hot).await.reason.unwrap().contains("refused"));
    client.ack(&prepare, AckStatus::Accepted).await;
    client.result(&prepare, Outcome::Ok).await;
    let start = client.command_of("job.start").await;
    let claims = token_of(&start).unwrap().unverified_claims().clone();
    assert_eq!(claims.issued_at, t.clock.now(), "minted now, not before");
}

/// The tool interface: an agent queues and asks; a person is asked.
#[tokio::test]
async fn queue_via_tool_interface_round_trip() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let agent = t.assistant().await;
    let (file_id, _) = t.upload(PLA).await;
    let view = jobs::queue(
        &t.app,
        &agent,
        QueueJob {
            printer_id: printer.clone(),
            file_id,
            name: Some("Bracket".into()),
        },
    )
    .await
    .unwrap();
    assert_eq!(view.state, JobState::Ready);
    assert_eq!(view.name, "Bracket");
    assert_eq!(view.queued_by.kind, "agent");

    let view = jobs::request_print(&t.app, &agent, &view.job_id)
        .await
        .unwrap();
    assert_eq!(view.state, JobState::AwaitingApproval);
    let need = view.approval.clone().unwrap();
    assert_eq!(need.code, "approval_required");
    assert!(client.quiet(200).await, "nothing reaches the printer");

    let got = jobs::get(&t.app, &agent, &view.job_id).await.unwrap();
    assert_eq!(got, view);
    let listed = jobs::list(
        &t.app,
        &agent,
        ListJobs {
            active_only: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(listed, vec![view.clone()]);
    let record = jobs::record(&t.app, view.clone()).await.unwrap();
    let apr = record.approval_request_id.clone().unwrap();
    let card = crate::approvals::get(&t.app, &agent, &apr).await.unwrap();
    assert_eq!(card.requested_by.kind, "agent");
    assert_eq!(card.requested_by.name, "Refab Assistant");
    assert_eq!(card.material, "PLA");
    assert_eq!((card.nozzle_c, card.bed_c), (210, 60));
    t.wait_event("job.awaiting_approval", &view.job_id).await;
    // Asking twice is a conflict, not a second request.
    let e = jobs::request_print(&t.app, &agent, &view.job_id)
        .await
        .unwrap_err();
    assert_eq!(code(&e), "job_not_ready");
}

/// A model file is sliced first (P1-10; `slicing::tests` covers it); with
/// no slicer installed it is refused and no job is made.
#[tokio::test]
async fn a_model_file_needs_a_slicer() {
    let t = T::new().await;
    crate::slicing::register(
        &t.app.install.install_id.to_string(),
        crate::slicing::SlicerConfig {
            path: None,
            search: false,
            ..Default::default()
        },
    );
    let (_b, printer, _client) = t.setup(ender3()).await;
    let rec = crate::files::store(
        &t.app,
        &t.tray(),
        &NewFile {
            kind: FileKind::Mesh,
            name: "bracket.stl".into(),
            content_type: None,
        },
        bytes::Bytes::from_static(b"solid x\nendsolid x\n"),
    )
    .await
    .unwrap();
    let e = jobs::queue(
        &t.app,
        &t.tray(),
        QueueJob {
            printer_id: printer,
            file_id: rec.file_id,
            name: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(&e), "slicer_missing");
}
