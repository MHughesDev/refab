//! A USB printer's power check (`printer-driver-interface.md`, "Power check
//! (USB power only)") as the bridge core sees it: a refusal leaves the
//! printer connected, and a job that is still starting can be cancelled.

use std::sync::Arc;
use std::time::Duration;

use refab_protocol::commands::{Axis, Home};
use refab_protocol::events::PrinterState;
use refab_protocol::{AckStatus, CommandBody};

use super::*;

#[tokio::test(start_paused = true)]
async fn a_printer_without_power_refuses_home_and_stays_connected() {
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let device = drivers.device(&h.printer);
    device.power_supply(false);
    let before = device.connections();

    let home = h.cmd(CommandBody::PrinterHome(Home {
        axes: vec![Axis::X, Axis::Y, Axis::Z],
    }));
    let id = home.id().clone();
    Harness::accepted(&h.send(home).await);
    match h.result(&id).await {
        Outcome::Error { code, message } => {
            assert_eq!(code, "printer_error");
            assert!(message.contains("no_power"), "{message}");
            assert!(message.contains("power cord"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    // Not lost, not halted: the same connection, still idle.
    h.run_for(Duration::from_secs(60)).await;
    assert_eq!(h.state(), PrinterState::Idle);
    assert_eq!(device.connections(), before);
    assert!(!device.is_halted());
}

#[tokio::test(start_paused = true)]
async fn a_cancel_while_the_job_starts_is_for_that_job() {
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let file = gcode(3000);
    let job = h.prepare(&file).await;
    let start = h.start_cmd(&job, &file);
    let start_id = start.id().clone();
    Harness::accepted(&h.send(start).await);
    // The start is in the driver's power check (seconds on a USB printer).
    h.run_for(Duration::from_millis(200)).await;
    assert!(h.result_of(&start_id).is_none());

    let cancel = h.cancel_cmd(&job);
    let cancel_id = cancel.id().clone();
    let ack = h.send(cancel).await;
    assert_eq!(ack.status, AckStatus::Accepted, "{ack:?}");
    assert_eq!(h.result(&start_id).await, Outcome::Ok);
    assert_eq!(h.result(&cancel_id).await, Outcome::Ok);
    h.wait_state(PrinterState::Idle).await;
}
