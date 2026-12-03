//! Auto-approve at the bridge (M2, ADR-0047): the bridge's own record of
//! the last interruption, reported in `printer.local_settings` and read by
//! the gate, one case per interruption kind, and an unreadable store.

use std::sync::Arc;
use std::time::Duration;

use refab_config::{ApprovalMode, BedClearAck};
use refab_driver::PrinterEvent;
use refab_protocol::commands::{Empty, PrinterUpdate};
use refab_protocol::events::{LocalSettings, PauseReason};
use refab_protocol::token::AutoApproveLimits;
use refab_protocol::{AgentId, BridgeBody, CommandBody, RejectReason};

use super::spy::{Spy, SpyDrivers};
use super::*;

fn agent() -> AgentId {
    AgentId::parse(&format!("agt_{}", ulid(1))).unwrap()
}

fn user() -> UserId {
    UserId::parse(&format!("usr_{}", ulid(1))).unwrap()
}

fn t(s: i64) -> Timestamp {
    Timestamp::from_unix_seconds(T0 + s).unwrap()
}

/// Move the bridge clock (in sync with the hub) to `T0 + s`.
fn set_time(h: &Harness, s: i64) {
    *h.time.now.lock().unwrap() = T0 + s;
}

fn local_reports(h: &Harness) -> Vec<LocalSettings> {
    h.sent(|b| match b {
        BridgeBody::PrinterLocalSettings(s) => Some(s),
        _ => None,
    })
}

fn last_interrupted_at(h: &Harness) -> Option<Timestamp> {
    local_reports(h).last().and_then(|r| r.interrupted_at)
}

/// A spy printer with auto-approve on at the hub (no acknowledgment yet)
/// and the local tick on.
async fn auto_harness() -> (Harness, Spy) {
    let drivers = SpyDrivers::default();
    let spy = drivers.0.clone();
    let h = Harness::ready(Arc::new(drivers)).await;
    h.core.set_allow_auto_approve(&h.printer, true).unwrap();
    (h, spy)
}

/// Sync an acknowledgment given at `T0 + ack_s`, then send a standing
/// `job.start` that carries it, for a freshly prepared job.
async fn standing_start(h: &mut Harness, ack_s: i64) -> Ack {
    h.printer_settings.approval_mode = ApprovalMode::AutoApprove;
    h.printer_settings.auto_approve.allowed_agents = vec![agent()];
    h.printer_settings.auto_approve.bed_clear_ack = Some(BedClearAck {
        user: user(),
        printer: h.printer.clone(),
        at: t(ack_s),
    });
    h.sync().await;
    let file = gcode(10);
    let job = h.prepare(&file).await;
    let mut claims = h.human_claims(&job, sha(&file));
    claims.approval = Approval::Standing {
        ack_by_user: user(),
        ack_at: t(ack_s),
        limits: AutoApproveLimits {
            agent_id: agent(),
            materials: vec!["PLA".into()],
            max_nozzle_c: 230,
            max_bed_c: 90,
            max_duration_s: 4 * 3600,
        },
    };
    claims.bed_clear = Some(BedClear::StandingAck {
        by_user: user(),
        at: t(ack_s),
    });
    claims.expires_at = claims.issued_at.checked_add_seconds(120).unwrap();
    let token = h.mint(claims);
    let start = h.cmd(CommandBody::JobStart(JobStart { job_id: job, token }));
    h.send(start).await
}

/// After the interruption at `T0 + 100` and a return to idle by `T0 + 200`
/// (which may itself be an interruption): an acknowledgment from `T0 + 50`
/// is refused, one given at `T0 + 250` starts.
async fn refused_then_renewed(h: &mut Harness, spy: &Spy) {
    if h.state() != PrinterState::Idle {
        spy.push_state(refab_driver::PrinterState::Idle);
        h.wait_state(PrinterState::Idle).await;
    }
    set_time(h, 250);
    Harness::rejected(
        &standing_start(h, 50).await,
        RejectReason::AutoApproveNotAllowedLocally,
    );
    set_time(h, 300);
    Harness::accepted(&standing_start(h, 250).await);
}

#[tokio::test(start_paused = true)]
async fn standing_token_ack_before_last_interruption_rejected() {
    // Fault pause.
    let (mut h, spy) = auto_harness().await;
    let job = h.print(&gcode(10)).await;
    set_time(&h, 100);
    spy.push(PrinterEvent::FilamentRunout);
    h.wait_state(PrinterState::Paused {
        reason: PauseReason::Runout,
    })
    .await;
    assert_eq!(last_interrupted_at(&h), Some(t(100)), "fault pause");
    set_time(&h, 200);
    let cancel = h.cancel_cmd(&job);
    h.run_ok_cmd(cancel).await;
    refused_then_renewed(&mut h, &spy).await;

    // An error while a job is on the printer.
    let (mut h, spy) = auto_harness().await;
    h.print(&gcode(10)).await;
    set_time(&h, 100);
    spy.push_state(refab_driver::PrinterState::error(
        "thermal_runaway",
        "runaway",
    ));
    h.wait_until("the error recorded", |h| {
        last_interrupted_at(h) == Some(t(100))
    })
    .await;
    set_time(&h, 200);
    refused_then_renewed(&mut h, &spy).await;

    // A job the bridge reports failed.
    let (mut h, spy) = auto_harness().await;
    h.print(&gcode(10)).await;
    set_time(&h, 100);
    spy.push(PrinterEvent::JobFailed {
        reason: "firmware".into(),
    });
    h.wait_until("the failure recorded", |h| {
        last_interrupted_at(h) == Some(t(100))
    })
    .await;
    refused_then_renewed(&mut h, &spy).await;

    // An emergency stop.
    let (mut h, spy) = auto_harness().await;
    set_time(&h, 100);
    h.run_ok(CommandBody::PrinterEmergencyStop(Empty {})).await;
    assert_eq!(last_interrupted_at(&h), Some(t(100)), "emergency stop");
    refused_then_renewed(&mut h, &spy).await;

    // A cancel of a print that had started.
    let (mut h, spy) = auto_harness().await;
    let job = h.print(&gcode(10)).await;
    set_time(&h, 100);
    let cancel = h.cancel_cmd(&job);
    h.run_ok_cmd(cancel).await;
    assert_eq!(last_interrupted_at(&h), Some(t(100)), "cancel");
    refused_then_renewed(&mut h, &spy).await;

    // A change of the printer's connection.
    let (mut h, spy) = auto_harness().await;
    set_time(&h, 100);
    h.run_ok(CommandBody::PrinterUpdate(PrinterUpdate {
        name: None,
        connection: Some(Connection::Usb {
            port: "COM4".into(),
            baud: None,
        }),
        access_code: None,
    }))
    .await;
    h.wait_state(PrinterState::Idle).await;
    assert_eq!(last_interrupted_at(&h), Some(t(100)), "connection");
    refused_then_renewed(&mut h, &spy).await;

    // A record that cannot be read: an interruption at the bridge's start.
    let (mut h, spy) = auto_harness().await;
    set_time(&h, 100);
    h.core.shutdown().await;
    std::fs::write(h.dir.path().join("standing.v1.json"), b"{not json").unwrap();
    h.restart().await;
    h.sync().await;
    h.wait_state(PrinterState::Idle).await;
    assert_eq!(h.snapshot().local_settings.interrupted_at, Some(t(100)));
    set_time(&h, 250);
    Harness::rejected(
        &standing_start(&mut h, 50).await,
        RejectReason::AutoApproveNotAllowedLocally,
    );
    // The count is unknown too, for the next 24 hours: still refused with
    // a fresh acknowledgment, until then.
    set_time(&h, 300);
    Harness::rejected(
        &standing_start(&mut h, 250).await,
        RejectReason::AutoApproveNotAllowedLocally,
    );
    let _ = spy;
}

#[tokio::test(start_paused = true)]
async fn interruption_reported_in_local_settings() {
    let (mut h, spy) = auto_harness().await;
    // Nothing yet.
    assert_eq!(h.snapshot().local_settings.interrupted_at, None);
    assert!(local_reports(&h).iter().all(|r| r.interrupted_at.is_none()));

    // A fault pause: reported right after the state, and in the snapshot.
    h.print(&gcode(10)).await;
    set_time(&h, 100);
    spy.push(PrinterEvent::FilamentRunout);
    h.wait_until("the interruption reported", |h| {
        last_interrupted_at(h) == Some(t(100))
    })
    .await;
    assert_eq!(h.snapshot().local_settings.interrupted_at, Some(t(100)));
    // The tick is reported with it, unchanged.
    assert!(local_reports(&h).last().unwrap().allow_auto_approve);

    // Kept across a restart.
    h.restart().await;
    h.sync().await;
    assert_eq!(h.snapshot().local_settings.interrupted_at, Some(t(100)));

    // In hub time: the bridge clock runs 30 s behind the hub.
    *h.time.offset.lock().unwrap() = Some(30);
    set_time(&h, 200);
    h.run_ok(CommandBody::PrinterEmergencyStop(Empty {})).await;
    assert_eq!(last_interrupted_at(&h), Some(t(230)));
    h.run_for(Duration::from_millis(10)).await;
}
