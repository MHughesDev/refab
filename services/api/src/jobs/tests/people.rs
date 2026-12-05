//! Human-only job actions: approve, deny, bed-clear, fault resume and the
//! kill switch are a person's (safety rule 6; ADR-0021, ADR-0022).

use refab_protocol::events::{PauseReason, PrinterState};

use super::*;
use crate::approvals::{self, Approve, Deny};
use crate::jobs;

/// A job an agent asked for, waiting for a person: (job, request ID).
async fn awaiting(t: &T, printer: &PrinterId) -> (JobId, String) {
    let agent = t.assistant().await;
    let job = t.queue(&agent, printer, PLA).await.job_id;
    jobs::request_print(&t.app, &agent, &job).await.unwrap();
    let apr = jobs::record(&t.app, t.view(&job).await)
        .await
        .unwrap()
        .approval_request_id
        .unwrap();
    (job, apr)
}

#[tokio::test]
async fn approval_by_agent_refused() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let (job, apr) = awaiting(&t, &printer).await;
    for agent in [
        t.assistant().await,
        Principal::Agent(
            crate::grants::GrantRecord {
                grant: t.mcp_agent("Claude Desktop").await,
                kind: "mcp",
                last_used_at: None,
                access: Default::default(),
            }
            .principal(),
        ),
    ] {
        let e = approvals::approve(
            &t.app,
            &agent,
            &job,
            Approve {
                approval_request_id: apr.clone(),
                bed_clear_confirmed: true,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(code(&e), "human_only");
    }
    assert_eq!(t.state(&job).await, JobState::AwaitingApproval);
    assert!(client.quiet(200).await);
    // The refusal is in the activity log, by the agent.
    let refused: Vec<_> = t
        .activity("policy.decision")
        .await
        .into_iter()
        .filter(|(kind, _, _, detail)| kind == "agent" && detail.contains("human_only"))
        .collect();
    assert_eq!(refused.len(), 2);
}

#[tokio::test]
async fn agent_cannot_approve_or_bed_clear_or_resume_fault() {
    let t = T::new().await;
    let (_b, printer, mut client) = t
        .setup(ender3_with("safety.require_bed_clear", json!(true)))
        .await;
    let agent = t.assistant().await;

    // Approve and deny.
    let (job, apr) = awaiting(&t, &printer).await;
    let e = approvals::approve(
        &t.app,
        &agent,
        &job,
        Approve {
            approval_request_id: apr.clone(),
            bed_clear_confirmed: false,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(&e), "human_only");
    let e = approvals::deny(
        &t.app,
        &agent,
        &job,
        Deny {
            approval_request_id: apr.clone(),
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(&e), "human_only");
    assert_eq!(t.state(&job).await, JobState::AwaitingApproval);

    // A person approves; the agent cannot confirm the bed.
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
    let prepare = client.command_of("job.prepare").await;
    client.ack(&prepare, AckStatus::Accepted).await;
    client.result(&prepare, Outcome::Ok).await;
    t.wait(&job, JobState::AwaitingBedClear).await;
    let e = approvals::confirm_bed_clear(&t.app, &agent, &job)
        .await
        .unwrap_err();
    assert_eq!(code(&e), "human_only");
    assert!(client.quiet(200).await);

    // A person confirms; it prints; a fault pause; the agent cannot resume.
    approvals::confirm_bed_clear(&t.app, &t.tray(), &job)
        .await
        .unwrap();
    let start = client.command_of("job.start").await;
    client.ack(&start, AckStatus::Accepted).await;
    t.wait(&job, JobState::Printing).await;
    client
        .state(
            &printer,
            PrinterState::Paused {
                reason: PauseReason::Thermal,
            },
            Some(&job),
        )
        .await;
    t.wait(&job, JobState::Paused).await;
    let e = jobs::resume(&t.app, &agent, &job).await.unwrap_err();
    assert_eq!(code(&e), "needs_human");
    assert!(client.quiet(200).await);

    // Nor press the kill switch.
    let e = crate::kill_switch::engage(&t.app, &agent)
        .await
        .unwrap_err();
    assert_eq!(code(&e), "human_only");
    let e = crate::kill_switch::release(&t.app, &agent)
        .await
        .unwrap_err();
    assert_eq!(code(&e), "human_only");
}

#[tokio::test]
async fn removed_phone_cannot_approve() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let (phone, phone_id, _) = t.phone().await;
    let (job, apr) = awaiting(&t, &printer).await;
    t.remove_phone(&phone_id).await;
    let e = approvals::approve(
        &t.app,
        &phone,
        &job,
        Approve {
            approval_request_id: apr.clone(),
            bed_clear_confirmed: false,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(&e), "phone_removed");
    assert_eq!(t.state(&job).await, JobState::AwaitingApproval);
    assert!(client.quiet(200).await);
}

#[tokio::test]
async fn a_phone_approves_as_its_own_person() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let (phone, phone_id, user) = t.phone().await;
    let (job, apr) = awaiting(&t, &printer).await;

    // A request that is not the job's pending one is refused.
    let e = approvals::approve(
        &t.app,
        &phone,
        &job,
        Approve {
            approval_request_id: "apr_nope".into(),
            bed_clear_confirmed: false,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(&e), "approval_not_pending");

    let view = approvals::approve(
        &t.app,
        &phone,
        &job,
        Approve {
            approval_request_id: apr.clone(),
            bed_clear_confirmed: false,
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        view.state,
        JobState::Queued | JobState::Delivering
    ));
    let card = approvals::get(&t.app, &t.tray(), &apr).await.unwrap();
    assert_eq!(card.status, "approved");
    let log = t.transitions(&job).await;
    let approved = log.iter().find(|r| r.to_state == "queued").unwrap();
    assert_eq!(approved.actor_kind, "person");
    assert_eq!(
        approved.actor_id.as_deref(),
        Some(format!("phone:{phone_id}").as_str())
    );
    let start = t.to_printing(&mut client, &job).await;
    assert!(matches!(
        &token_of(&start).unwrap().unverified_claims().approval,
        refab_protocol::token::Approval::Human { by_user, .. } if by_user.as_str() == user
    ));
    // Approving twice is not possible.
    let e = approvals::approve(
        &t.app,
        &phone,
        &job,
        Approve {
            approval_request_id: apr,
            bed_clear_confirmed: false,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(&e), "approval_not_pending");
}

#[tokio::test]
async fn deny_cancels_the_job() {
    let t = T::new().await;
    let (_b, printer, mut client) = t.setup(ender3()).await;
    let (job, apr) = awaiting(&t, &printer).await;
    let view = approvals::deny(
        &t.app,
        &t.tray(),
        &job,
        Deny {
            approval_request_id: apr.clone(),
        },
    )
    .await
    .unwrap();
    assert_eq!(view.state, JobState::Cancelled);
    assert!(view.reason.unwrap().contains("denied"));
    let card = approvals::get(&t.app, &t.tray(), &apr).await.unwrap();
    assert_eq!(card.status, "denied");
    assert!(client.quiet(200).await);
}

/// The job is back with a person, `approver_removed`, with a new pending
/// request; one `job.approval_withdrawn` per withdrawal is logged.
async fn withdrawn(t: &T, job: &JobId, times: usize) -> String {
    t.wait(job, JobState::AwaitingApproval).await;
    let view = t.view(job).await;
    let need = view.approval.as_ref().expect("an approval need");
    assert_eq!(need.code, "approver_removed");
    assert!(need.message.contains("removed"), "{}", need.message);
    let log = t.activity("job.approval_withdrawn").await;
    assert_eq!(log.len(), times, "{log:?}");
    let (kind, _, subject, _) = log.last().unwrap();
    assert_eq!(kind, "system");
    assert_eq!(subject.as_deref(), Some(job.as_str()));
    jobs::record(&t.app, view)
        .await
        .unwrap()
        .approval_request_id
        .expect("a new pending request")
}

#[tokio::test]
async fn approval_from_a_removed_phone_is_refused_at_start() {
    let t = T::new().await;

    // 1. Approved while the bridge is offline, the phone removed before the
    //    job reaches the printer: nothing is delivered.
    let bridge = t.pair().await;
    let printer = t.add_printer(&bridge.device_id, ender3()).await;
    let (phone, phone_id, _) = t.phone().await;
    let (job, apr) = awaiting(&t, &printer).await;
    approvals::approve(
        &t.app,
        &phone,
        &job,
        Approve {
            approval_request_id: apr.clone(),
            bed_clear_confirmed: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(t.state(&job).await, JobState::Queued);
    t.remove_phone(&phone_id).await;
    let mut client = t.online(&bridge, std::slice::from_ref(&printer)).await;
    let apr2 = withdrawn(&t, &job, 1).await;
    assert_ne!(apr2, apr);
    assert!(client.quiet(300).await, "no job.prepare, no job.start");

    // A person approves again (the tray): the token names the tray.
    approvals::approve(
        &t.app,
        &t.tray(),
        &job,
        Approve {
            approval_request_id: apr2,
            bed_clear_confirmed: false,
        },
    )
    .await
    .unwrap();
    let start = t.to_printing(&mut client, &job).await;
    assert!(matches!(
        &token_of(&start).unwrap().unverified_claims().approval,
        refab_protocol::token::Approval::Human { by_user, .. } if *by_user == t.app.install.person_id
    ));

    // 2. At mint: delivered and waiting for bed-clear, then the phone that
    //    approved it is removed. The bed-clear confirmation mints nothing.
    let t = T::new().await;
    let (_b, printer, mut client) = t
        .setup(ender3_with("safety.require_bed_clear", json!(true)))
        .await;
    let (phone, phone_id, _) = t.phone().await;
    let (job, apr) = awaiting(&t, &printer).await;
    approvals::approve(
        &t.app,
        &phone,
        &job,
        Approve {
            approval_request_id: apr,
            bed_clear_confirmed: false,
        },
    )
    .await
    .unwrap();
    let prepare = client.command_of("job.prepare").await;
    client.ack(&prepare, AckStatus::Accepted).await;
    client.result(&prepare, Outcome::Ok).await;
    t.wait(&job, JobState::AwaitingBedClear).await;
    t.remove_phone(&phone_id).await;
    approvals::confirm_bed_clear(&t.app, &t.tray(), &job)
        .await
        .unwrap();
    let apr2 = withdrawn(&t, &job, 1).await;
    assert!(client.quiet(300).await, "no token minted, no job.start");
    let log = t.transitions(&job).await;
    assert!(
        log.iter().any(|r| r.to_state == "queued"
            && r.reason.as_deref() == Some("the phone that approved it was removed")),
        "{log:?}"
    );

    // A still-paired phone's approval goes ahead.
    let (phone2, _, user2) = t.phone().await;
    approvals::approve(
        &t.app,
        &phone2,
        &job,
        Approve {
            approval_request_id: apr2,
            bed_clear_confirmed: true,
        },
    )
    .await
    .unwrap();
    let prepare = client.command_of("job.prepare").await;
    let start = t.to_printing_from(&mut client, &job, prepare).await;
    assert!(matches!(
        &token_of(&start).unwrap().unverified_claims().approval,
        refab_protocol::token::Approval::Human { by_user, .. } if by_user.as_str() == user2
    ));
}

/// A bed-clear confirmation from a phone removed before the start is
/// withdrawn, as its approval would be: no token, `job.bed_clear_withdrawn`
/// logged, and a person confirms again.
#[tokio::test]
async fn bed_clear_from_a_removed_phone_is_withdrawn() {
    let t = T::new().await;
    let (_b, printer, mut client) = t
        .setup(ender3_with("safety.require_bed_clear", json!(true)))
        .await;
    let (phone, phone_id, _) = t.phone().await;
    let (job, apr) = awaiting(&t, &printer).await;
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
    let prepare = client.command_of("job.prepare").await;
    client.ack(&prepare, AckStatus::Accepted).await;
    client.result(&prepare, Outcome::Ok).await;
    t.wait(&job, JobState::AwaitingBedClear).await;

    // The printer reports busy, so the phone's confirmation waits; the phone
    // is removed before the printer is idle again.
    client
        .send(
            None,
            BridgeBody::StateSnapshot(snapshot(std::slice::from_ref(&printer), PrinterState::Busy)),
        )
        .await;
    until(async || {
        crate::jobs::ctx_of(&t.app, &printer)
            .await
            .unwrap()
            .is_some_and(|c| c.state == PrinterState::Busy)
    })
    .await;
    approvals::confirm_bed_clear(&t.app, &phone, &job)
        .await
        .unwrap();
    t.remove_phone(&phone_id).await;
    client
        .send(
            None,
            BridgeBody::StateSnapshot(snapshot(std::slice::from_ref(&printer), PrinterState::Idle)),
        )
        .await;
    until(async || !t.activity("job.bed_clear_withdrawn").await.is_empty()).await;
    assert!(client.quiet(300).await, "no token minted, no job.start");
    assert_eq!(t.state(&job).await, JobState::AwaitingBedClear);
    let log = t.activity("job.bed_clear_withdrawn").await;
    assert_eq!(log.len(), 1, "{log:?}");
    assert_eq!(log[0].0, "system");
    assert_eq!(log[0].2.as_deref(), Some(job.as_str()));

    // The tray confirms: the token's bed-clear names the tray.
    approvals::confirm_bed_clear(&t.app, &t.tray(), &job)
        .await
        .unwrap();
    let start = client.command_of("job.start").await;
    assert!(matches!(
        &token_of(&start).unwrap().unverified_claims().bed_clear,
        Some(refab_protocol::token::BedClear::Confirmed { by_user, .. }) if *by_user == t.app.install.person_id
    ));
}
