//! Routing through the real services (M2-05; ADR-0046; jobs-api spec,
//! "Routing (M2)"; job-lifecycle spec, "Routing (M2)"): `printer: "best"`
//! for a model, approvals bound to a printer and a G-code, and re-routing
//! a job whose printer can no longer run it. The pure router's own rules
//! are in `jobs/routing_tests.rs`.

use refab_protocol::token::Approval;

use super::auto_approve::{report_local, turn_on};
use super::*;
use crate::approvals::{self, Approve};
use crate::files::FileKind;
use crate::jobs::{self, Best, QueueRequest, route};
use crate::slicing::tests::{FakeRunner, binary_stl, upload, use_runner};
use crate::slicing::{self, SliceRequest};

/// One bridge with `n` Ender 3s, all online and idle, and the stand-in
/// slicer.
async fn fleet(t: &T, n: usize) -> (Vec<PrinterId>, Client) {
    use_runner(t, FakeRunner::new(&[]));
    let bridge = t.pair().await;
    let mut printers = Vec::new();
    for _ in 0..n {
        printers.push(t.add_printer(&bridge.device_id, ender3()).await);
    }
    let client = t.online(&bridge, &printers).await;
    (printers, client)
}

/// Set one key of a printer's layer, keeping the rest (as a person would).
async fn patch(t: &T, printer: &PrinterId, key: &str, value: Value) {
    let mut layer = t.printer_layer(printer).await;
    layer[key] = value;
    t.set_printer_layer(printer, layer).await;
}

async fn enabled(t: &T, printer: &PrinterId, on: bool) {
    patch(t, printer, "identity.enabled", json!(on)).await;
}

/// A 40 × 20 × 10 mm model sliced by `who` with `printer: "best"`: ready.
async fn best_model_job(t: &T, who: &Principal) -> JobView {
    let model = upload(
        t,
        FileKind::Mesh,
        "bracket.stl",
        binary_stl(40.0, 20.0, 10.0),
    )
    .await;
    let view = slicing::slice(
        &t.app,
        who,
        SliceRequest {
            printer: Some(Best::Best),
            file_id: Some(model),
            ..SliceRequest::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(view.routing, jobs::Routing::Best);
    assert_eq!(view.routed.as_ref().unwrap().reason, "picked");
    t.wait(&view.job_id, JobState::Ready).await;
    t.view(&view.job_id).await
}

/// A tray person's G-code job, driven to `printing` on `printer`.
async fn busy(t: &T, client: &mut Client, printer: &PrinterId) -> JobId {
    let job = t.queued(printer, PLA).await;
    t.to_printing(client, &job).await;
    job
}

async fn pending_request(t: &T, job: &JobId) -> approvals::ApprovalRequestView {
    let id = jobs::record(&t.app, t.view(job).await)
        .await
        .unwrap()
        .approval_request_id
        .expect("a pending approval request");
    approvals::get(&t.app, &t.tray(), &id).await.unwrap()
}

async fn approve(t: &T, job: &JobId) {
    let id = pending_request(t, job).await.approval_request_id;
    approvals::approve(
        &t.app,
        &t.tray(),
        job,
        Approve {
            approval_request_id: id,
            bed_clear_confirmed: false,
        },
    )
    .await
    .unwrap();
}

async fn row(t: &T, job: &JobId) -> store::JobRow {
    jobs::load(&t.app, job).await.unwrap()
}

async fn jobs_count(t: &T) -> i64 {
    let (n,): (i64,) = sqlx::query_as("SELECT count(*) FROM jobs")
        .fetch_one(t.app.db.pool())
        .await
        .unwrap();
    n
}

async fn request_statuses(t: &T, job: &JobId) -> Vec<(String, Option<String>, Option<String>)> {
    sqlx::query_as(
        "SELECT status, printer_id, expired_reason FROM approval_requests
         WHERE job_id = ? ORDER BY created_at, rowid",
    )
    .bind(job.as_str())
    .fetch_all(t.app.db.pool())
    .await
    .unwrap()
}

/// An assistant's model job on `printers[0]` (the others turned off while
/// it is routed), approved by a person and queued behind a print there.
async fn approved_behind_a_print(t: &T, client: &mut Client, printers: &[PrinterId]) -> JobId {
    let a = &printers[0];
    busy(t, client, a).await;
    for p in &printers[1..] {
        enabled(t, p, false).await;
    }
    let agent = t.assistant().await;
    let job = best_model_job(t, &agent).await;
    assert_eq!(&job.printer_id, a);
    let view = jobs::request_print(&t.app, &agent, &job.job_id)
        .await
        .unwrap();
    assert_eq!(view.state, JobState::AwaitingApproval);
    approve(t, &job.job_id).await;
    assert_eq!(t.state(&job.job_id).await, JobState::Queued);
    let r = row(t, &job.job_id).await;
    assert_eq!(r.approved_printer_id.as_deref(), Some(a.as_str()));
    assert!(r.approval_bound_here());
    job.job_id
}

#[tokio::test]
async fn uploaded_gcode_is_never_routed() {
    let t = T::new().await;
    let (printers, _client) = fleet(&t, 2).await;
    let (a, b) = (&printers[0], &printers[1]);
    let (file_id, _) = t.upload(PLA).await;

    // Queued with `best`: refused, nothing made.
    let e = jobs::queue_request(
        &t.app,
        &t.tray(),
        QueueRequest {
            printer_id: None,
            printer: Some(Best::Best),
            file_id: file_id.clone(),
            name: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(code(&e), "routing_needs_a_model");
    assert_eq!(jobs_count(&t).await, 0);
    // Nor ranked as a model.
    let e = route::for_file(&t.app, &t.tray(), &file_id)
        .await
        .unwrap_err();
    assert_eq!(code(&e), "routing_needs_a_model");

    // Queued on its printer, `request_print` with `best` does not move it.
    let agent = t.assistant().await;
    let job = t.queue(&agent, a, PLA).await.job_id;
    let e = jobs::request_print_with(&t.app, &agent, &job, Some(Best::Best))
        .await
        .unwrap_err();
    assert_eq!(code(&e), "routing_needs_a_model");
    let v = t.view(&job).await;
    assert_eq!((&v.printer_id, v.state), (a, JobState::Ready));
    assert_eq!(v.routing, jobs::Routing::Fixed);
    assert_eq!(v.slice_profile_sha256, None);

    // Its printer turned off while it waits: it is never moved, even if it
    // were marked `best`.
    jobs::request_print(&t.app, &agent, &job).await.unwrap();
    sqlx::query("UPDATE jobs SET routing = 'best' WHERE job_id = ?")
        .bind(job.as_str())
        .execute(t.app.db.pool())
        .await
        .unwrap();
    enabled(&t, a, false).await;
    route::sweep(&t.app).await.unwrap();
    let moved = route::reroute_one(&t.app, &row(&t, &job).await)
        .await
        .unwrap();
    assert_eq!(moved, None);
    assert_eq!(&t.view(&job).await.printer_id, a);
    assert_ne!(&t.view(&job).await.printer_id, b);
}

#[tokio::test]
async fn no_printer_available_makes_nothing() {
    let t = T::new().await;
    let (printers, _client) = fleet(&t, 2).await;
    let model = upload(
        &t,
        FileKind::Mesh,
        "tower.stl",
        binary_stl(300.0, 300.0, 300.0),
    )
    .await;
    for who in [t.tray(), t.assistant().await] {
        let e = jobs::queue_request(
            &t.app,
            &who,
            QueueRequest {
                printer_id: None,
                printer: Some(Best::Best),
                file_id: model.clone(),
                name: None,
            },
        )
        .await
        .unwrap_err();
        assert_eq!(code(&e), "no_printer_available");
        let crate::error::ServiceError::Detailed {
            detail: Some(detail),
            ..
        } = &e
        else {
            panic!("{e:?}");
        };
        let listed: Vec<(&str, &str)> = detail["printers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    p["printer_id"].as_str().unwrap(),
                    p["reason"].as_str().unwrap(),
                )
            })
            .collect();
        assert_eq!(listed.len(), 2, "{detail}");
        for p in &printers {
            assert!(listed.contains(&(p.as_str(), "too_large")), "{detail}");
        }
        let e = slicing::slice(
            &t.app,
            &who,
            SliceRequest {
                printer: Some(Best::Best),
                file_id: Some(model.clone()),
                ..SliceRequest::default()
            },
        )
        .await
        .unwrap_err();
        assert_eq!(code(&e), "no_printer_available");
    }
    assert_eq!(jobs_count(&t).await, 0);
    assert!(t.activity("job.routed").await.is_empty());
}

#[tokio::test]
async fn approval_names_routed_printer_and_gcode() {
    let t = T::new().await;
    let (printers, mut client) = fleet(&t, 2).await;
    let (a, b) = (&printers[0], &printers[1]);
    busy(&t, &mut client, a).await;

    // The router picks the idle printer.
    let agent = t.assistant().await;
    let job = best_model_job(&t, &agent).await;
    assert_eq!(&job.printer_id, b);
    let r = row(&t, &job.job_id).await;
    assert!(r.slice_profile_sha256.is_some());
    assert_eq!(t.activity("job.routed").await.len(), 1);

    let view = jobs::request_print(&t.app, &agent, &job.job_id)
        .await
        .unwrap();
    assert_eq!(view.state, JobState::AwaitingApproval);
    let req = pending_request(&t, &job.job_id).await;
    assert_eq!(&req.printer_id, b);
    assert_eq!(
        req.gcode_sha256.as_ref().map(|h| h.as_str()),
        Some(r.gcode_sha256.as_str())
    );
    assert!(req.routed, "the card says Picked for you");

    approve(&t, &job.job_id).await;
    let r = row(&t, &job.job_id).await;
    assert_eq!(r.approved_printer_id.as_deref(), Some(b.as_str()));
    assert_eq!(
        r.approved_gcode_sha256.as_deref(),
        Some(r.gcode_sha256.as_str())
    );
    let start = t.to_printing(&mut client, &job.job_id).await;
    let claims = token_of(&start).unwrap().unverified_claims().clone();
    assert_eq!(&claims.printer_id, b);
    assert_eq!(claims.gcode_sha256, r.gcode_sha256);
}

#[tokio::test]
async fn reroute_after_approval_needs_new_approval() {
    let t = T::new().await;
    let (printers, mut client) = fleet(&t, 2).await;
    let (a, b) = (&printers[0], &printers[1]);
    let job = approved_behind_a_print(&t, &mut client, &printers).await;

    // A is turned off; B is back: the job moves, and needs a new approval.
    enabled(&t, b, true).await;
    enabled(&t, a, false).await;
    route::sweep(&t.app).await.unwrap();
    let v = t.view(&job).await;
    assert_eq!(&v.printer_id, b);
    assert_eq!(v.state, JobState::AwaitingApproval);
    assert_eq!(
        v.approval.as_ref().unwrap().code,
        "approval_printer_changed"
    );
    let routed = v.routed.unwrap();
    assert_eq!(routed.from_printer_id.as_ref(), Some(a));
    assert_eq!(routed.reason, "printer_disabled");
    // The app says `Moved from <printer>`.
    let rec = jobs::record(&t.app, t.view(&job).await).await.unwrap();
    assert_eq!(rec.routed_from_name.as_deref(), Some("Ender 3"));
    let r = row(&t, &job).await;
    assert_eq!(r.approved_printer_id, None);
    assert!(!r.approval_bound_here());
    // The old request was approved and stays so; the new one names B.
    let reqs = request_statuses(&t, &job).await;
    assert_eq!(reqs.len(), 2, "{reqs:?}");
    assert_eq!(reqs[0].0, "approved");
    assert_eq!(reqs[0].1.as_deref(), Some(a.as_str()));
    assert_eq!(reqs[1].0, "pending");
    assert_eq!(reqs[1].1.as_deref(), Some(b.as_str()));
    let e = t.wait_event("job.rerouted", &job).await;
    assert_eq!(e.printer_id.as_ref(), Some(b));
    assert_eq!(t.activity("job.routed").await.len(), 2);

    // Nothing starts on B until a person approves it there.
    assert!(client.quiet(300).await);
    approve(&t, &job).await;
    let start = t.to_printing(&mut client, &job).await;
    assert_eq!(&token_of(&start).unwrap().unverified_claims().printer_id, b);
}

#[tokio::test]
async fn token_never_minted_for_another_printer_than_approved() {
    let t = T::new().await;
    let (printers, mut client) = fleet(&t, 2).await;
    let (a, b) = (&printers[0], &printers[1]);
    let job = approved_behind_a_print(&t, &mut client, &printers).await;
    enabled(&t, b, true).await;

    // The job lands on B without a new approval (a fault, not a re-route):
    // B's queue asks again and sends nothing.
    sqlx::query("UPDATE jobs SET printer_id = ? WHERE job_id = ?")
        .bind(b.as_str())
        .bind(job.as_str())
        .execute(t.app.db.pool())
        .await
        .unwrap();
    jobs::wake(&t.app, b);
    t.wait(&job, JobState::AwaitingApproval).await;
    assert_eq!(
        t.view(&job).await.approval.unwrap().code,
        "approval_printer_changed"
    );
    assert!(client.quiet(300).await, "no job.prepare or job.start");
    let req = pending_request(&t, &job).await;
    assert_eq!(&req.printer_id, b);
    assert_ne!(&req.printer_id, a);

    // Approved for B, the token names B.
    approve(&t, &job).await;
    let start = t.to_printing(&mut client, &job).await;
    let claims = token_of(&start).unwrap().unverified_claims().clone();
    assert_eq!(&claims.printer_id, b);
    assert_eq!(claims.gcode_sha256, row(&t, &job).await.gcode_sha256);
}

#[tokio::test]
async fn reroute_only_to_same_slicing_profile() {
    let t = T::new().await;
    let (printers, mut client) = fleet(&t, 3).await;
    let (a, b, c) = (&printers[0], &printers[1], &printers[2]);
    // B's bed is smaller: the job still fits, but B's profile differs.
    patch(
        &t,
        b,
        "machine.build_volume_mm",
        json!({"x": 200.0, "y": 200.0, "z": 200.0}),
    )
    .await;
    let job = approved_behind_a_print(&t, &mut client, &printers).await;

    enabled(&t, b, true).await;
    enabled(&t, a, false).await;
    let ranked = route::for_job(&t.app, &t.tray(), &job).await.unwrap();
    let rb = ranked
        .candidates
        .iter()
        .find(|x| &x.printer_id == b)
        .unwrap();
    assert_eq!(rb.reason, Some("not_same_profile"));
    route::sweep(&t.app).await.unwrap();
    let v = t.view(&job).await;
    assert_eq!(
        &v.printer_id, a,
        "never to another profile, never re-sliced"
    );
    assert_eq!(v.state, JobState::Queued);
    assert_eq!(v.waiting_for.as_deref(), Some("printer"));

    // C has the same profile: there it goes.
    enabled(&t, c, true).await;
    route::sweep(&t.app).await.unwrap();
    let v = t.view(&job).await;
    assert_eq!(&v.printer_id, c);
    assert_eq!(v.waiting_for, None);
    assert_eq!(v.state, JobState::AwaitingApproval);
}

#[tokio::test]
async fn reroute_under_auto_approve_decides_again() {
    let t = T::new().await;
    let (printers, mut client) = fleet(&t, 2).await;
    let (a, b) = (&printers[0], &printers[1]);
    let agent = t.assistant().await;
    turn_on(&t, a, &agent, json!({})).await;
    report_local(&t, &mut client, a, true, None).await;
    busy(&t, &mut client, a).await;
    enabled(&t, b, false).await;

    // Under auto-approve on A the job is queued on the standing decision.
    let job = best_model_job(&t, &agent).await;
    assert_eq!(&job.printer_id, a);
    let view = jobs::request_print(&t.app, &agent, &job.job_id)
        .await
        .unwrap();
    assert_eq!(view.state, JobState::Queued, "{view:?}");
    let r = row(&t, &job.job_id).await;
    assert_eq!(r.approved_printer_id.as_deref(), Some(a.as_str()));
    assert_eq!(r.approved_by_user, None, "no person approved it");

    // Moved to B, where the policy is always ask: decided again, it needs
    // a person.
    enabled(&t, b, true).await;
    enabled(&t, a, false).await;
    route::sweep(&t.app).await.unwrap();
    let v = t.view(&job.job_id).await;
    assert_eq!(&v.printer_id, b);
    assert_eq!(v.state, JobState::AwaitingApproval);
    assert_eq!(v.approval.unwrap().code, "approval_printer_changed");
    let r = row(&t, &job.job_id).await;
    assert_eq!(r.approved_printer_id, None);
    let req = pending_request(&t, &job.job_id).await;
    assert_eq!(&req.printer_id, b);
    assert!(client.quiet(300).await);

    // With auto-approve on B as well, the standing decision is taken
    // again there: the job stays queued, bound to B, and starts on a
    // standing token for B.
    approvals::deny(
        &t.app,
        &t.tray(),
        &job.job_id,
        approvals::Deny {
            approval_request_id: req.approval_request_id,
        },
    )
    .await
    .unwrap();
    turn_on(&t, b, &agent, json!({})).await;
    report_local(&t, &mut client, b, true, None).await;
    let second = {
        enabled(&t, a, true).await;
        enabled(&t, b, false).await;
        let j = best_model_job(&t, &agent).await;
        assert_eq!(&j.printer_id, a);
        let v = jobs::request_print(&t.app, &agent, &j.job_id)
            .await
            .unwrap();
        assert_eq!(v.state, JobState::Queued, "{v:?}");
        j.job_id
    };
    enabled(&t, b, true).await;
    enabled(&t, a, false).await;
    route::sweep(&t.app).await.unwrap();
    let start = {
        let prepare = client.command_of("job.prepare").await;
        t.to_printing_from(&mut client, &second, prepare).await
    };
    let claims = token_of(&start).unwrap().unverified_claims().clone();
    assert_eq!(&claims.printer_id, b);
    assert!(matches!(claims.approval, Approval::Standing { .. }));
    let r = row(&t, &second).await;
    assert_eq!(r.approved_printer_id.as_deref(), Some(b.as_str()));
}

#[tokio::test]
async fn held_or_delivering_job_never_rerouted() {
    let t = T::new().await;
    let (printers, mut client) = fleet(&t, 2).await;
    let (a, b) = (&printers[0], &printers[1]);
    enabled(&t, b, false).await;

    // A person's two model jobs on A: the first is delivering (its
    // job.prepare not acknowledged), the second queued behind it, held.
    let first = best_model_job(&t, &t.tray()).await.job_id;
    let second = best_model_job(&t, &t.tray()).await.job_id;
    assert_eq!(&t.view(&first).await.printer_id, a);
    assert_eq!(&t.view(&second).await.printer_id, a);
    jobs::request_print(&t.app, &t.tray(), &first)
        .await
        .unwrap();
    let prepare = client.command_of("job.prepare").await;
    assert_eq!(job_of(&prepare), first);
    t.wait(&first, JobState::Delivering).await;
    jobs::request_print(&t.app, &t.tray(), &second)
        .await
        .unwrap();
    assert_eq!(t.state(&second).await, JobState::Queued);
    sqlx::query("UPDATE jobs SET held = 1 WHERE job_id = ?")
        .bind(second.as_str())
        .execute(t.app.db.pool())
        .await
        .unwrap();

    enabled(&t, b, true).await;
    enabled(&t, a, false).await;
    route::sweep(&t.app).await.unwrap();
    for job in [&first, &second] {
        assert_eq!(
            route::reroute_one(&t.app, &row(&t, job).await)
                .await
                .unwrap(),
            None
        );
        assert_eq!(&t.view(job).await.printer_id, a);
    }
    assert_eq!(t.state(&first).await, JobState::Delivering);
    assert_eq!(t.state(&second).await, JobState::Queued);
    assert!(
        t.activity("job.routed").await.iter().all(|(_, _, _, d)| {
            serde_json::from_str::<Value>(d).unwrap()["reason"] == "picked"
        })
    );
}
