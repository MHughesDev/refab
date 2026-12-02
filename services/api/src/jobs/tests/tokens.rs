//! Approval tokens: minted only when the file is delivered and the printer
//! idle, bound to device, printer, job and G-code hash, at most 10 minutes,
//! never logged (ADR-0003, ADR-0016; safety rules 1, 2 and 5).

use refab_protocol::events::PrinterState;
use refab_protocol::token::{Approval, BedClear};
use refab_protocol::{AckStatus, Outcome};
use serde_json::json;

use super::*;
use crate::approvals::{self, Approve};
use crate::jobs;

#[tokio::test]
async fn start_never_sent_without_minted_token() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    // An agent's request waits for a person: nothing reaches the printer.
    let agent = t.assistant().await;
    let job = t.queue(&agent, &printer, PLA).await.job_id;
    jobs::request_print(&t.app, &agent, &job).await.unwrap();
    assert_eq!(t.state(&job).await, JobState::AwaitingApproval);
    assert!(client.quiet(300).await);
    assert!(t.activity("job.token_minted").await.is_empty());

    let apr = jobs::record(&t.app, t.view(&job).await)
        .await
        .unwrap()
        .approval_request_id
        .unwrap();
    approvals::approve(
        &t.app,
        &t.tray(),
        &job,
        Approve {
            approval_request_id: apr,
            bed_clear_confirmed: false,
        },
    )
    .await
    .unwrap();
    let start = t.to_printing(&mut client, &job).await;
    let token = token_of(&start).unwrap();
    // The start carries the token the server minted and logged (by ID).
    let minted = t.activity("job.token_minted").await;
    assert_eq!(minted.len(), 1);
    let detail: Value = serde_json::from_str(&minted[0].3).unwrap();
    assert_eq!(
        detail["token_id"],
        json!(token.unverified_claims().token_id)
    );
    assert_eq!(detail["command_id"], json!(start.id()));
    assert!(matches!(
        token.unverified_claims().approval,
        Approval::Human { .. }
    ));
}

#[tokio::test]
async fn token_bound_to_device_printer_job_hash() {
    let t = T::new().await;
    let (bridge, printer, mut client) = t.setup(ender3()).await;
    let (file_id, sha) = t.upload(PLA).await;
    let view = jobs::queue(
        &t.app,
        &t.tray(),
        QueueJob {
            printer_id: printer.clone(),
            file_id,
            name: None,
        },
    )
    .await
    .unwrap();
    jobs::request_print(&t.app, &t.tray(), &view.job_id)
        .await
        .unwrap();
    let start = t.to_printing(&mut client, &view.job_id).await;
    let token = token_of(&start).unwrap();
    let c = token.unverified_claims();
    assert_eq!(c.device_id, bridge.device_id);
    assert_eq!(c.printer_id, printer);
    assert_eq!(c.job_id, view.job_id);
    assert_eq!(c.gcode_sha256.as_str(), sha);
    assert_eq!(&c.account_id, t.hub.account_id());
    assert!(
        matches!(&c.approval, Approval::Human { by_user, .. } if *by_user == t.app.install.person_id)
    );
    // Signed with the hub's key, which the bridge pins.
    let keys = crate::hub::TokenKeySource::token_keys(t.hub.as_ref());
    let verifier = keys.verifier().unwrap();
    token.verify(&verifier).unwrap();
}

#[tokio::test]
async fn token_life_at_most_10_min() {
    for (expiry, want) in [(json!(60), 60), (json!(600), 600), (json!(3600), 600)] {
        let t = T::new().await;
        let (_b, printer, mut client) = t
            .setup(ender3_with("command_expiry_s", expiry.clone()))
            .await;
        let job = t.queued(&printer, PLA).await;
        let start = t.to_printing(&mut client, &job).await;
        let c = token_of(&start).unwrap().unverified_claims().clone();
        let life = c.expires_at.unix_seconds() - c.issued_at.unix_seconds();
        assert_eq!(life, want, "command_expiry_s {expiry}");
        assert!(life <= 600);
        assert_eq!(c.issued_at, t.clock.now());
    }
}

#[tokio::test]
async fn token_minted_only_when_delivered_and_idle() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let job = t.queued(&printer, PLA).await;
    let prepare = client.command_of("job.prepare").await;
    // Accepted but not yet fetched and checked: no start.
    client.ack(&prepare, AckStatus::Accepted).await;
    assert!(client.quiet(300).await);
    assert!(t.activity("job.token_minted").await.is_empty());

    // The printer got busy meanwhile: delivered, but not idle. No token; the
    // job goes back to the queue.
    client.state(&printer, PrinterState::Busy, None).await;
    until(async || {
        crate::jobs::ctx_of(&t.app, &printer)
            .await
            .unwrap()
            .unwrap()
            .state
            == PrinterState::Busy
    })
    .await;
    client.result(&prepare, Outcome::Ok).await;
    t.wait(&job, JobState::Queued).await;
    assert!(client.quiet(300).await);
    assert!(t.activity("job.token_minted").await.is_empty());

    // Idle again: a fresh delivery, then the token.
    client.state(&printer, PrinterState::Idle, None).await;
    let prepare2 = client.command_of("job.prepare").await;
    assert_ne!(prepare2.id(), prepare.id());
    t.to_printing_from(&mut client, &job, prepare2).await;
    assert_eq!(t.activity("job.token_minted").await.len(), 1);
}

#[tokio::test]
async fn bed_clear_requested_when_required() {
    let t = T::new().await;
    let (_b, printer, mut client) = t
        .setup(ender3_with("safety.require_bed_clear", json!(true)))
        .await;
    let (phone, _, user) = t.phone().await;

    // A person's own start: after delivery it waits for the bed.
    let job = t.queue(&phone, &printer, PLA).await.job_id;
    jobs::request_print(&t.app, &phone, &job).await.unwrap();
    let prepare = client.command_of("job.prepare").await;
    client.ack(&prepare, AckStatus::Accepted).await;
    client.result(&prepare, Outcome::Ok).await;
    t.wait(&job, JobState::AwaitingBedClear).await;
    t.wait_event("job.awaiting_bed_clear", &job).await;
    assert!(client.quiet(300).await, "no start without a confirmation");

    approvals::confirm_bed_clear(&t.app, &phone, &job)
        .await
        .unwrap();
    let start = client.command_of("job.start").await;
    let c = token_of(&start).unwrap().unverified_claims().clone();
    assert!(
        matches!(&c.bed_clear, Some(BedClear::Confirmed { by_user, at }) if by_user.as_str() == user && *at == t.clock.now())
    );
    client.ack(&start, AckStatus::Accepted).await;
    t.wait(&job, JobState::Printing).await;
    // The confirmation was used by that start only.
    let row = crate::jobs::load(&t.app, &job).await.unwrap();
    assert!(row.bed_clear_at.is_none());
    client
        .send(
            Some(printer.clone()),
            BridgeBody::JobFinished(refab_protocol::events::JobFinished {
                job_id: job.clone(),
            }),
        )
        .await;
    t.wait(&job, JobState::Completed).await;
    client.state(&printer, PrinterState::Idle, None).await;

    // A tick on the approval card counts within 120 s...
    let agent = t.assistant().await;
    let job = t.queue(&agent, &printer, PLA).await.job_id;
    jobs::request_print(&t.app, &agent, &job).await.unwrap();
    let apr = jobs::record(&t.app, t.view(&job).await)
        .await
        .unwrap()
        .approval_request_id
        .unwrap();
    approvals::approve(
        &t.app,
        &phone,
        &job,
        Approve {
            approval_request_id: apr,
            bed_clear_confirmed: true,
        },
    )
    .await
    .unwrap();
    let start = t.to_printing(&mut client, &job).await;
    assert!(matches!(
        token_of(&start).unwrap().unverified_claims().bed_clear,
        Some(BedClear::Confirmed { .. })
    ));
    client
        .send(
            Some(printer.clone()),
            BridgeBody::JobFinished(refab_protocol::events::JobFinished {
                job_id: job.clone(),
            }),
        )
        .await;
    t.wait(&job, JobState::Completed).await;

    // ...but not after it.
    let job = t.queue(&agent, &printer, PLA).await.job_id;
    jobs::request_print(&t.app, &agent, &job).await.unwrap();
    let apr = jobs::record(&t.app, t.view(&job).await)
        .await
        .unwrap()
        .approval_request_id
        .unwrap();
    approvals::approve(
        &t.app,
        &phone,
        &job,
        Approve {
            approval_request_id: apr,
            bed_clear_confirmed: true,
        },
    )
    .await
    .unwrap();
    let prepare = client.command_of("job.prepare").await;
    t.clock.advance(121);
    client.ack(&prepare, AckStatus::Accepted).await;
    client.result(&prepare, Outcome::Ok).await;
    t.wait(&job, JobState::AwaitingBedClear).await;
    assert!(client.quiet(300).await);
}

#[tokio::test]
async fn bed_clear_never_from_rule() {
    let t = T::new().await;
    let bridge = t.pair().await;
    let agent = t.assistant().await;
    let Principal::Agent(a) = &agent else {
        unreachable!()
    };
    let printer = crate::ids::printer();
    // Auto-approve on, with the standing acknowledgment, the bridge's local
    // opt-in ticked: still a person confirms each start.
    let mut settings = ender3_with("safety.require_bed_clear", json!(true));
    settings["approval_mode"] = json!("auto_approve");
    settings["auto_approve.allowed_agents"] = json!([a.agent_id()]);
    settings["auto_approve.materials"] = json!(["PLA"]);
    settings["auto_approve.max_nozzle_c"] = json!(250);
    settings["auto_approve.max_bed_c"] = json!(70);
    settings["auto_approve.max_duration_s"] = json!(28800);
    settings["auto_approve.bed_clear_ack"] = json!({
        "user": t.app.install.person_id,
        "printer": printer,
        "at": "2026-12-01T09:00:00Z",
    });
    let printer = {
        let p = t.add_printer(&bridge.device_id, settings).await;
        // Re-key the acknowledgment to the printer's real ID.
        let mut layer = t.printer_layer(&p).await;
        layer["auto_approve.bed_clear_ack"]["printer"] = json!(p);
        t.set_printer_layer(&p, layer).await;
        p
    };
    let mut client = t.online(&bridge, std::slice::from_ref(&printer)).await;
    client
        .send(
            Some(printer.clone()),
            BridgeBody::PrinterLocalSettings(refab_protocol::events::LocalSettings {
                allow_auto_approve: true,
            }),
        )
        .await;

    // An agent's start the rule would allow: a person is asked (M1).
    let job = t.queue(&agent, &printer, PLA).await.job_id;
    let view = jobs::request_print(&t.app, &agent, &job).await.unwrap();
    assert_eq!(view.state, JobState::AwaitingApproval);
    assert!(client.quiet(300).await);

    // A person's start: no standing acknowledgment stands in for the bed.
    let job = t.queued(&printer, PLA).await;
    let prepare = client.command_of("job.prepare").await;
    client.ack(&prepare, AckStatus::Accepted).await;
    client.result(&prepare, Outcome::Ok).await;
    t.wait(&job, JobState::AwaitingBedClear).await;
    assert!(client.quiet(300).await);
    // And an agent cannot confirm it.
    let e = approvals::confirm_bed_clear(&t.app, &agent, &job)
        .await
        .unwrap_err();
    assert_eq!(code(&e), "human_only");
    assert!(client.quiet(200).await);
    assert_eq!(t.state(&job).await, JobState::AwaitingBedClear);
}

#[tokio::test]
async fn token_never_logged() {
    let capture = crate::auth::test_logs::capture();
    let t = T::new().await;
    let (_b, printer, mut client) = t
        .setup(ender3_with("safety.require_bed_clear", json!(true)))
        .await;
    let job = t.queued(&printer, PLA).await;
    let prepare = client.command_of("job.prepare").await;
    let url = match prepare.body() {
        CommandBody::JobPrepare(p) => p.gcode_url.expose().to_owned(),
        _ => unreachable!(),
    };
    client.ack(&prepare, AckStatus::Accepted).await;
    client.result(&prepare, Outcome::Ok).await;
    t.wait(&job, JobState::AwaitingBedClear).await;
    approvals::confirm_bed_clear(&t.app, &t.tray(), &job)
        .await
        .unwrap();
    let start = client.command_of("job.start").await;
    client.ack(&start, AckStatus::Accepted).await;
    t.wait(&job, JobState::Printing).await;
    let token = token_of(&start).unwrap();
    let sig: String = token
        .signature_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let whole = serde_json::to_string(&token).unwrap();
    let sig_field = serde_json::to_value(&token).unwrap()["sig"]
        .as_str()
        .unwrap()
        .to_owned();
    capture.assert_none(&[&sig, &sig_field, &whole, &url]);
    // The logs did see the job run.
    assert!(capture.text().contains(job.as_str()) || !capture.text().is_empty());
}
