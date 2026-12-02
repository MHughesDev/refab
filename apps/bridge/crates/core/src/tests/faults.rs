//! Failure behaviour: fault pauses and their reasons, a lost printer, a
//! restart or sleep mid-print, and the cloud going away.

use std::sync::Arc;
use std::time::Duration;

use refab_config::{FaultResponse, OnServerDisconnect};
use refab_driver::PrinterEvent;
use refab_protocol::events::{PauseReason, PrinterState};
use refab_protocol::{BridgeBody, Outcome, RejectReason};

use super::spy::SpyDrivers;
use super::*;
use crate::PowerEvent;

fn paused(reason: PauseReason) -> PrinterState {
    PrinterState::Paused { reason }
}

fn job_failures(h: &Harness) -> Vec<(JobId, String)> {
    h.sent(|b| match b {
        BridgeBody::JobFailed(f) => Some((f.job_id, f.code)),
        _ => None,
    })
}

#[tokio::test(start_paused = true)]
async fn runout_is_fault_pause_with_reason() {
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let device = drivers.device(&h.printer);
    let file = gcode(3000);
    let job = h.print(&file).await;

    device.runout();
    h.wait_state(paused(PauseReason::Runout)).await;
    assert!(h.notices().iter().any(|m| m.contains("filament runout")));
    // The print stopped streaming.
    let streamed = device.executed().len();
    h.run_for(Duration::from_secs(5)).await;
    assert_eq!(h.state(), paused(PauseReason::Runout));
    assert!(device.executed().len() <= streamed + 1);

    // Resuming after a fault needs a person: no token, or a standing one,
    // is refused.
    let resume = h.resume_cmd(&job, None);
    Harness::rejected(&h.send(resume).await, RejectReason::TokenInvalid);
    assert_eq!(h.state(), paused(PauseReason::Runout));
    // A person's approval resumes it.
    let token = h.human_resume_token(&job, &file);
    let resume = h.resume_cmd(&job, Some(token));
    let id = resume.id().clone();
    Harness::accepted(&h.send(resume).await);
    assert_eq!(h.result(&id).await, Outcome::Ok);
    h.wait_state(PrinterState::Printing).await;
}

#[tokio::test(start_paused = true)]
async fn fault_events_pause_when_the_printer_does_not() {
    // A driver that reports a fault but keeps printing: the core pauses it
    // (default `pause_and_notify`), and the pause carries the fault reason.
    let drivers = SpyDrivers::default();
    let spy = drivers.0.clone();
    let mut h = Harness::ready(Arc::new(drivers)).await;
    let file = gcode(10);
    let job = h.print(&file).await;
    spy.push(PrinterEvent::ThermalWarning {
        heater: Some(refab_driver::Heater::Bed),
        message: "bed heating slowly".into(),
    });
    h.wait_state(paused(PauseReason::Thermal)).await;
    assert_eq!(spy.calls().last().map(String::as_str), Some("pause"));
    let resume = h.resume_cmd(&job, None);
    Harness::rejected(&h.send(resume).await, RejectReason::TokenInvalid);

    // `on_error: notify`: only a notice.
    let token = h.human_resume_token(&job, &file);
    let resume = h.resume_cmd(&job, Some(token));
    Harness::accepted(&h.send(resume).await);
    h.wait_state(PrinterState::Printing).await;
    h.printer_settings.safety.on_error = FaultResponse::Notify;
    h.sync().await;
    let calls = spy.calls().len();
    spy.push(PrinterEvent::PrinterError {
        code: "firmware".into(),
        message: "probing failed".into(),
    });
    h.run_for(Duration::from_secs(1)).await;
    assert_eq!(h.state(), PrinterState::Printing);
    assert_eq!(spy.calls().len(), calls, "no pause sent");
    assert!(h.notices().iter().any(|m| m.contains("probing failed")));
    // A later commanded pause is `command`, not tainted by that fault.
    let pause = h.pause_cmd(&job);
    Harness::accepted(&h.send(pause).await);
    h.wait_state(paused(PauseReason::Command)).await;
}

#[tokio::test(start_paused = true)]
async fn uncommanded_pause_is_fault() {
    // A `Paused` with no preceding event: the printer's own screen, as far
    // as the bridge can tell (`panel`, a fault).
    let drivers = SpyDrivers::default();
    let spy = drivers.0.clone();
    let mut h = Harness::ready(Arc::new(drivers)).await;
    let file = gcode(10);
    let job = h.print(&file).await;
    spy.push_state(refab_driver::PrinterState::Paused);
    h.wait_state(paused(PauseReason::Panel)).await;
    let resume = h.resume_cmd(&job, None);
    Harness::rejected(&h.send(resume).await, RejectReason::TokenInvalid);

    // The printer's `printer_paused` error (Marlin's host action): `panel`.
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    h.print(&gcode(3000)).await;
    drivers.device(&h.printer).send_line("//action:paused");
    h.wait_state(paused(PauseReason::Panel)).await;

    // Only a pause the core commanded is `command`.
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let job = h.print(&gcode(3000)).await;
    let pause = h.pause_cmd(&job);
    let id = pause.id().clone();
    Harness::accepted(&h.send(pause).await);
    assert_eq!(h.result(&id).await, Outcome::Ok);
    h.wait_state(paused(PauseReason::Command)).await;
    // After a plain pause no token is needed.
    let resume = h.resume_cmd(&job, None);
    Harness::accepted(&h.send(resume).await);
    h.wait_state(PrinterState::Printing).await;
}

#[tokio::test(start_paused = true)]
async fn printer_unplug_pauses_and_notifies() {
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let device = drivers.device(&h.printer);
    let file = gcode(3000);
    let job = h.print(&file).await;

    device.unplug();
    h.wait_state(paused(PauseReason::Error)).await;
    assert_eq!(h.snapshot().job_id, Some(job.clone()));
    assert!(h.notices().iter().any(|m| m.contains("lost the printer")));
    assert!(job_failures(&h).is_empty(), "held, not failed");
    assert!(!h.core.keeping_awake());

    // Plugged back in: reconnected, still held for a person, heaters off.
    let from = device.executed().len();
    device.replug();
    h.wait_until("heaters off after the reconnect", |_| {
        executed_since(&device, from)
            .iter()
            .any(|l| l == "M104 T0 S0")
    })
    .await;
    assert_eq!(h.state(), paused(PauseReason::Error));
    assert!(device.connections() >= 2);

    // The stream is gone: a person's resume fails the job.
    let token = h.human_resume_token(&job, &file);
    let resume = h.resume_cmd(&job, Some(token));
    let id = resume.id().clone();
    Harness::accepted(&h.send(resume).await);
    match h.result(&id).await {
        Outcome::Error { code, .. } => assert_eq!(code, "cannot_resume"),
        other => panic!("expected cannot_resume, got {other:?}"),
    }
    assert_eq!(job_failures(&h), vec![(job, "interrupted".to_owned())]);
    h.wait_state(PrinterState::Idle).await;
    assert_eq!(h.snapshot().job_id, None);
}

#[tokio::test(start_paused = true)]
async fn interrupted_usb_print_is_fault_pause() {
    // A bridge restart mid-print.
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let file = gcode(3000);
    let job = h.print(&file).await;
    h.restart().await;
    assert_eq!(h.state(), paused(PauseReason::Interrupted));
    assert_eq!(h.snapshot().job_id, Some(job.clone()));
    h.wait_until("the restart notice", |h| {
        h.notices().iter().any(|m| m.contains("bridge restart"))
    })
    .await;
    h.sync().await;
    // Still held once the printer is back.
    h.run_for(Duration::from_secs(10)).await;
    assert_eq!(h.state(), paused(PauseReason::Interrupted));
    // Resuming needs a person.
    let resume = h.resume_cmd(&job, None);
    Harness::rejected(&h.send(resume).await, RejectReason::TokenInvalid);
    // A cancel ends it.
    let cancel = h.cancel_cmd(&job);
    let id = cancel.id().clone();
    Harness::accepted(&h.send(cancel).await);
    assert_eq!(h.result(&id).await, Outcome::Ok);
    h.wait_state(PrinterState::Idle).await;
    // And it stays ended across another restart.
    h.restart().await;
    h.sync().await;
    h.wait_state(PrinterState::Idle).await;

    // The PC going to sleep mid-print.
    let job = h.print(&file).await;
    h.core.power_event(PowerEvent::Suspend);
    drivers.device(&h.printer).unplug();
    h.wait_state(paused(PauseReason::Interrupted)).await;
    h.core.power_event(PowerEvent::Resume);
    drivers.device(&h.printer).replug();
    h.run_for(Duration::from_secs(10)).await;
    assert_eq!(h.state(), paused(PauseReason::Interrupted));
    assert_eq!(h.snapshot().job_id, Some(job));
}

#[tokio::test(start_paused = true)]
async fn fault_pause_reported_in_snapshot() {
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let job = h.print(&gcode(3000)).await;
    drivers.device(&h.printer).runout();
    h.wait_state(paused(PauseReason::Runout)).await;
    let snap = h.snapshot();
    assert_eq!(snap.state, paused(PauseReason::Runout));
    assert_eq!(snap.job_id, Some(job.clone()));
    // A `printer.state` with the reason went out too.
    assert!(
        h.sent(|b| match b {
            BridgeBody::PrinterState(s) => Some(s.state),
            _ => None,
        })
        .contains(&paused(PauseReason::Runout))
    );

    // The reason is kept across a restart, never weakened.
    h.restart().await;
    let snap = h.snapshot();
    assert_eq!(snap.state, paused(PauseReason::Runout));
    assert_eq!(snap.job_id, Some(job));
    h.run_for(Duration::from_secs(10)).await;
    assert_eq!(h.state(), paused(PauseReason::Runout));
}

#[tokio::test(start_paused = true)]
async fn cloud_disconnect_mid_print_continues() {
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    h.core.set_cloud_connected(true);
    let job = h.print(&gcode(400)).await;
    h.core.set_cloud_connected(false);
    h.run_for(Duration::from_millis(200)).await;
    assert_eq!(h.state(), PrinterState::Printing);
    h.wait_until("job.finished", |h| {
        h.sent(|b| match b {
            BridgeBody::JobFinished(f) => Some(f.job_id),
            _ => None,
        })
        .contains(&job)
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn cloud_disconnect_with_pause_setting_pauses() {
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    h.bridge_settings.on_server_disconnect = OnServerDisconnect::Pause;
    h.sync().await;
    let (tx, rx) = tokio::sync::watch::channel(refab_link::LinkStatus::Connected);
    let watcher = h.core.watch_link(rx);
    let job = h.print(&gcode(3000)).await;
    tx.send(refab_link::LinkStatus::Waiting {
        retry_in: Duration::from_secs(1),
    })
    .unwrap();
    // The core's own pause: `command`, so no person is needed to resume.
    h.wait_state(paused(PauseReason::Command)).await;
    assert_eq!(h.snapshot().job_id, Some(job.clone()));
    tx.send(refab_link::LinkStatus::Connected).unwrap();
    let resume = h.resume_cmd(&job, None);
    Harness::accepted(&h.send(resume).await);
    h.wait_state(PrinterState::Printing).await;
    watcher.abort();
}
