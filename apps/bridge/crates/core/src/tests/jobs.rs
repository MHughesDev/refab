//! Jobs: prepare into the hash-checked cache, start through the gate,
//! stream, finish, after-print; updates wait for idle printers.

use std::sync::Arc;
use std::time::Duration;

use refab_protocol::commands::{UpdateAvailable, UpdateChannel};
use refab_protocol::events::PrinterState;
use refab_protocol::{BridgeBody, CommandBody, Outcome, RejectReason};

use super::*;

#[tokio::test(start_paused = true)]
async fn prepare_downloads_and_verifies_hash() {
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let file = gcode(20);
    let job = h.prepare(&file).await;

    // Downloaded once, into the cache, byte for byte.
    assert_eq!(h.downloader.requests(), 1);
    let cached = h
        .dir
        .path()
        .join("job_cache")
        .join(format!("{job}-{}.gcode", sha(&file)));
    assert_eq!(std::fs::read(&cached).unwrap(), file);
    // The printer has it prepared; nothing was sent to the printer yet.
    assert!(
        !drivers
            .device(&h.printer)
            .executed()
            .iter()
            .any(|l| l.starts_with("G1 X")),
        "preparing never prints"
    );

    // A second prepare of the same file reuses the verified cache.
    let again = h.prepare_as(&job, &file, &file).await;
    assert_eq!(h.result(&again).await, Outcome::Ok);
    assert_eq!(h.downloader.requests(), 1);

    // Prepared survives a restart, so the job can still be started.
    h.restart().await;
    h.sync().await;
    h.wait_state(PrinterState::Idle).await;
    let start = h.start_cmd(&job, &file);
    let id = start.id().clone();
    Harness::accepted(&h.send(start).await);
    assert_eq!(h.result(&id).await, Outcome::Ok);
}

#[tokio::test(start_paused = true)]
async fn prepare_hash_mismatch_fails() {
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let file = gcode(20);
    let mut tampered = file.clone();
    tampered[3] = b'X';

    let job = h.job_id();
    let id = h.prepare_as(&job, &tampered, &file).await;
    match h.result(&id).await {
        Outcome::Error { code, .. } => assert_eq!(code, "hash_mismatch"),
        other => panic!("expected hash_mismatch, got {other:?}"),
    }
    // Nothing is left in the cache, nothing is prepared.
    let leftovers: Vec<_> = std::fs::read_dir(h.dir.path().join("job_cache"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "gcode"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");

    // A start of that job, even with a token for the real file's hash, is
    // refused by the gate (no prepared job), and nothing is streamed.
    let start = h.start_cmd(&job, &file);
    Harness::rejected(&h.send(start).await, RejectReason::TokenInvalid);
    h.run_for(Duration::from_secs(1)).await;
    assert_eq!(h.state(), PrinterState::Idle);
    assert!(
        !drivers
            .device(&h.printer)
            .executed()
            .iter()
            .any(|l| l.starts_with("G1 X")),
    );

    // A wrong size fails too.
    let job = h.job_id();
    let id = h.prepare_as(&job, &file[..file.len() - 1], &file).await;
    match h.result(&id).await {
        Outcome::Error { code, .. } => {
            assert!(code == "size_mismatch" || code == "hash_mismatch", "{code}")
        }
        other => panic!("expected a failure, got {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn start_passes_gate_then_streams() {
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let device = drivers.device(&h.printer);
    let file = gcode(200);
    let job = h.prepare(&file).await;

    // A token for another file is refused by the gate: nothing streams.
    let other = gcode(201);
    let wrong = h.start_cmd(&job, &other);
    Harness::rejected(&h.send(wrong).await, RejectReason::TokenInvalid);
    // A token signed by a key that is not pinned, likewise.
    let claims = h.human_claims(&job, sha(&file));
    let rogue = refab_protocol::token::TokenSigner::from_secret_bytes(
        refab_protocol::ids::KeyId::parse("test-only-rogue").unwrap(),
        &[9; 32],
    );
    let token = refab_protocol::token::ApprovalToken::mint(claims, &rogue).unwrap();
    let forged = h.cmd(CommandBody::JobStart(refab_protocol::commands::JobStart {
        job_id: job.clone(),
        token,
    }));
    Harness::rejected(&h.send(forged).await, RejectReason::TokenInvalid);
    h.run_for(Duration::from_secs(1)).await;
    assert!(!device.executed().iter().any(|l| l.starts_with("G1 X")));
    assert!(!h.core.keeping_awake());

    // The real start: accepted, streamed, kept awake while it runs.
    let start = h.start_cmd(&job, &file);
    let id = start.id().clone();
    let replay = start.clone();
    Harness::accepted(&h.send(start).await);
    assert_eq!(h.result(&id).await, Outcome::Ok);
    h.wait_state(PrinterState::Printing).await;
    assert_eq!(h.snapshot().job_id, Some(job.clone()));
    assert!(h.core.keeping_awake(), "a USB print keeps the PC awake");

    // The same command again is a duplicate and never runs twice.
    assert_eq!(
        h.send(replay).await.status,
        refab_protocol::AckStatus::Duplicate
    );

    h.wait_until("job.finished", |h| {
        !h.sent(|b| match b {
            BridgeBody::JobFinished(f) => Some(f.job_id),
            _ => None,
        })
        .is_empty()
    })
    .await;
    let streamed: Vec<String> = device
        .executed()
        .into_iter()
        .filter(|l| l.starts_with("G1 X"))
        .collect();
    assert_eq!(streamed.len(), 200, "every move streamed once");
    let progress = h.sent(|b| match b {
        BridgeBody::JobProgress(p) => Some(p.progress_pct),
        _ => None,
    });
    assert!(
        progress.iter().any(|p| *p > 0.0 && *p < 100.0),
        "{progress:?}"
    );
    h.wait_state(PrinterState::Idle).await;
    assert_eq!(h.snapshot().job_id, None);
    assert!(!h.core.keeping_awake(), "released after the print");
    assert!(
        h.power.calls().ends_with(&[true, false]),
        "{:?}",
        h.power.calls()
    );
}

#[tokio::test(start_paused = true)]
async fn after_print_cools_and_motors_off() {
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let device = drivers.device(&h.printer);
    let file = gcode(30);
    h.print(&file).await;
    h.wait_until("the after-print sequence", |_| {
        device.executed().iter().any(|l| l == "M84")
    })
    .await;
    let executed = device.executed();
    let last_move = executed
        .iter()
        .rposition(|l| l.starts_with("G1 X"))
        .unwrap();
    let after = &executed[last_move..];
    assert!(after.iter().any(|l| l == "M104 T0 S0"), "{after:?}");
    assert!(after.iter().any(|l| l == "M140 S0"), "{after:?}");
    assert!(after.iter().any(|l| l == "M84"), "{after:?}");

    // With both off in the printer's settings, nothing is sent after it.
    h.printer_settings.safety.after_print.cool_down = false;
    h.printer_settings.safety.after_print.motors_off = false;
    h.sync().await;
    h.print(&file).await;
    let from = device.executed().len();
    h.wait_state(PrinterState::Idle).await;
    h.run_for(Duration::from_secs(5)).await;
    let tail = executed_since(&device, from);
    assert!(
        !tail.iter().any(|l| l == "M84" || l == "M104 T0 S0"),
        "{tail:?}"
    );

    // A cancel ends with the after-print sequence too.
    h.printer_settings.safety.after_print.cool_down = true;
    h.printer_settings.safety.after_print.motors_off = true;
    h.sync().await;
    let job = h.print(&gcode(3000)).await;
    let from = device.executed().len();
    let cancel = h.cancel_cmd(&job);
    let id = cancel.id().clone();
    Harness::accepted(&h.send(cancel).await);
    assert_eq!(h.result(&id).await, Outcome::Ok);
    h.wait_until("motors off after the cancel", |_| {
        executed_since(&device, from).iter().any(|l| l == "M84")
    })
    .await;
    assert!(
        executed_since(&device, from)
            .iter()
            .any(|l| l == "M104 T0 S0")
    );
    assert_eq!(h.state(), PrinterState::Idle);
}

#[tokio::test(start_paused = true)]
async fn update_never_applied_while_printing() {
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let file = gcode(2000);
    let job = h.print(&file).await;

    h.run_ok(CommandBody::BridgeUpdateAvailable(UpdateAvailable {
        version: "1.2.3".into(),
        channel: UpdateChannel::Stable,
        notes_url: None,
    }))
    .await;
    assert_eq!(h.core.pending_update().unwrap().version, "1.2.3");
    assert!(h.core.update_ready().is_none(), "printing: no update");

    // Paused by a person: still a job on the printer, still no update.
    let pause = h.pause_cmd(&job);
    Harness::accepted(&h.send(pause).await);
    h.wait_state(PrinterState::Paused {
        reason: refab_protocol::events::PauseReason::Command,
    })
    .await;
    assert!(h.core.update_ready().is_none(), "paused: no update");

    let cancel = h.cancel_cmd(&job);
    Harness::accepted(&h.send(cancel).await);
    h.wait_state(PrinterState::Idle).await;
    assert_eq!(h.core.update_ready().unwrap().version, "1.2.3");
}

#[tokio::test(start_paused = true)]
async fn start_runs_only_the_gated_file() {
    let drivers = super::spy::SpyDrivers::default();
    let spy = drivers.0.clone();
    let mut h = Harness::ready(Arc::new(drivers)).await;
    let file_a = gcode(10);
    let file_b = gcode(11);
    let job = h.prepare(&file_a).await;
    let cache = h.dir.path().join("job_cache");
    let path_b = cache
        .join(format!("{job}-{}.gcode", sha(&file_b)))
        .display()
        .to_string();

    // The same job ID is prepared again with another file. Its download
    // is done and the printer task is having the driver check it, so the
    // core still holds file A as prepared ...
    spy.hold_prepare(true);
    let reprepare = h.prepare_as(&job, &file_b, &file_b).await;
    h.wait_until("the second prepare at the driver", |_| {
        spy.calls()
            .iter()
            .filter(|c| c.starts_with("prepare_job"))
            .count()
            == 2
    })
    .await;
    // ... when a start for file A passes the gate, which scans file A.
    let start = h.start_cmd(&job, &file_a);
    let start_id = start.id().clone();
    Harness::accepted(&h.send(start).await);
    // File B becomes the prepared one before the task gets to the start.
    spy.hold_prepare(false);
    assert_eq!(h.result(&reprepare).await, Outcome::Ok);
    match h.result(&start_id).await {
        Outcome::Error { code, .. } => assert_eq!(code, "not_prepared"),
        other => panic!("expected not_prepared, got {other:?}"),
    }
    // Nothing was started: not B, which the gate never scanned.
    assert!(
        !spy.calls().iter().any(|c| c.starts_with("start_job")),
        "{:?}",
        spy.calls()
    );
    assert_eq!(h.state(), PrinterState::Idle);

    // A start gated against file B runs exactly file B.
    let start = h.start_cmd(&job, &file_b);
    let id = start.id().clone();
    Harness::accepted(&h.send(start).await);
    assert_eq!(h.result(&id).await, Outcome::Ok);
    let started: Vec<String> = spy
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("start_job"))
        .collect();
    assert_eq!(started, vec![format!("start_job {job} {path_b}")]);
}
