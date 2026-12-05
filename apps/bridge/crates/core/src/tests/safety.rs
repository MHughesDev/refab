//! Nothing reaches a driver without an accepted gate verdict.

use std::sync::Arc;

use refab_protocol::commands::{Axis, Empty, Home, JobRef, Move, RawGcode, SetTemperature};
use refab_protocol::events::Heater;
use refab_protocol::{AckStatus, CommandBody, GcodeLine, RejectReason};

use super::spy::SpyDrivers;
use super::*;

fn heat(c: f64) -> CommandBody {
    CommandBody::PrinterSetTemperature(SetTemperature {
        heater: Heater::Nozzle,
        index: 0,
        target_c: c,
    })
}

fn raw(line: &str) -> CommandBody {
    CommandBody::PrinterGcode(RawGcode {
        line: GcodeLine::parse(line).unwrap(),
    })
}

fn home() -> CommandBody {
    CommandBody::PrinterHome(Home {
        axes: vec![Axis::X],
    })
}

#[tokio::test(start_paused = true)]
async fn no_command_reaches_driver_without_gate() {
    let drivers = SpyDrivers::default();
    let spy = drivers.0.clone();
    let mut h = Harness::new(Arc::new(drivers));
    h.add_printer(None).await;
    assert_eq!(spy.calls(), vec!["connect"]);
    let file = gcode(10);

    // Each of these is refused, and the driver sees nothing.
    let mut refused = Vec::new();
    // Before any config.sync: physical commands are refused.
    let c = h.cmd(heat(200.0));
    refused.push((h.send(c).await, RejectReason::SettingsNotSynced));
    h.sync().await;
    // Expired.
    let mut c = h.cmd(home());
    let now = h.time.now();
    c = Command::new(
        c.id().clone(),
        Timestamp::from_unix_seconds(now.unix_seconds() - 120).unwrap(),
        Timestamp::from_unix_seconds(now.unix_seconds() - 60).unwrap(),
        c.printer_id().cloned(),
        c.into_body(),
    )
    .unwrap();
    assert_eq!(h.send(c).await.status, AckStatus::Expired);
    // Over the temperature cap.
    let c = h.cmd(heat(255.0));
    refused.push((h.send(c).await, RejectReason::OverCap));
    // Raw G-code is off by default.
    let c = h.cmd(raw("G28"));
    refused.push((h.send(c).await, RejectReason::NotAllowed));
    // A start with no prepared job.
    let job = h.job_id();
    let c = h.start_cmd(&job, &file);
    refused.push((h.send(c).await, RejectReason::TokenInvalid));
    // Resume with nothing paused.
    let c = h.resume_cmd(&job, None);
    refused.push((h.send(c).await, RejectReason::PrinterNotIdle));
    // A printer the bridge does not know: the gate has no settings for it.
    let mut c = h.cmd(home());
    let unknown = PrinterId::parse(&format!("prn_{}", ulid(77))).unwrap();
    c = Command::new(
        c.id().clone(),
        c.ts(),
        c.expires_at(),
        Some(unknown.clone()),
        c.into_body(),
    )
    .unwrap();
    refused.push((h.send(c).await, RejectReason::NotAllowed));
    // Stop-class commands for an unknown printer pass the gate but are
    // refused by the core.
    let mut c = h.cmd(CommandBody::PrinterEmergencyStop(Empty {}));
    c = Command::new(
        c.id().clone(),
        c.ts(),
        c.expires_at(),
        Some(unknown),
        c.into_body(),
    )
    .unwrap();
    refused.push((h.send(c).await, RejectReason::NotAllowed));
    for (ack, reason) in &refused {
        Harness::rejected(ack, *reason);
    }
    assert_eq!(
        spy.calls(),
        vec!["connect"],
        "no refused command reached it"
    );

    // Pause and cancel must name the running job.
    let job = h.print(&file).await;
    let calls = spy.calls().len();
    let other = h.job_id();
    for c in [h.pause_cmd(&other), h.cancel_cmd(&other)] {
        Harness::rejected(&h.send(c).await, RejectReason::NotAllowed);
    }
    // Heat and move while printing are refused (printer not idle).
    let c = h.cmd(heat(200.0));
    Harness::rejected(&h.send(c).await, RejectReason::PrinterNotIdle);
    let c = h.cmd(CommandBody::PrinterMove(Move {
        x_mm: Some(10.0),
        y_mm: None,
        z_mm: None,
        feedrate_mm_min: None,
    }));
    Harness::rejected(&h.send(c).await, RejectReason::PrinterNotIdle);
    // A replayed start.
    let start = h.start_cmd(&job, &file);
    let replay = start.clone();
    let _ = h.send(start).await;
    assert_eq!(h.send(replay).await.status, AckStatus::Duplicate);
    h.run_for(std::time::Duration::from_secs(1)).await;
    assert_eq!(spy.calls().len(), calls, "{:?}", spy.calls());

    // Not paired: everything is refused.
    h.identity.clear().unwrap();
    h.core.reload_identity();
    let c = h.cmd(CommandBody::JobPause(JobRef {
        job_id: job.clone(),
    }));
    Harness::rejected(&h.send(c).await, RejectReason::NotAllowed);
    assert_eq!(spy.calls().len(), calls);

    // The accepted path does reach it: the gate is the only way in.
    h.identity
        .save(&DeviceIdentity {
            device_id: h.device_id.clone(),
            key: DeviceKey::from_secret_bytes(&[3; 32]),
            token_keys: TokenKeySet {
                keys: vec![h.signer.public_key()],
            },
        })
        .unwrap();
    h.core.reload_identity();
    let c = h.pause_cmd(&job);
    Harness::accepted(&h.send(c).await);
    h.run_for(std::time::Duration::from_millis(100)).await;
    assert_eq!(spy.calls().last().map(String::as_str), Some("pause"));
}

#[tokio::test(start_paused = true)]
async fn emergency_stop_interrupts_and_never_waits() {
    let drivers = SpyDrivers::default();
    let spy = drivers.0.clone();
    let mut h = Harness::ready(Arc::new(drivers)).await;
    let job = h.print(&gcode(10)).await;
    let c = h.cmd(CommandBody::PrinterEmergencyStop(Empty {}));
    let id = c.id().clone();
    Harness::accepted(&h.send(c).await);
    assert_eq!(h.result(&id).await, Outcome::Ok);
    assert_eq!(
        spy.calls().last().map(String::as_str),
        Some("emergency_stop")
    );
    let failed = h.sent(|b| match b {
        BridgeBody::JobFailed(f) => Some((f.job_id, f.code)),
        _ => None,
    });
    assert_eq!(failed, vec![(job, "emergency_stop".to_owned())]);
    // No after-print sequence to a halted board.
    assert!(!spy.calls().iter().any(|c| c.starts_with("set_temperature")));
}

// `secrets_never_logged` is an integration test of its own
// (`tests/secrets_never_logged.rs`): a TRACE capture needs a test binary
// where no other test registers log callsites concurrently.
