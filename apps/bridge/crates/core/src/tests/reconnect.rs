//! A person's Reconnect from the tray, and why a printer stays offline
//! (`printer-driver-interface.md`, "Reconnecting (the bridge core)").

use std::sync::Arc;
use std::time::Duration;

use refab_protocol::events::PrinterState;

use super::*;
use crate::TrayError;

/// A board that keeps running when its port opens (an Ender-3 V2 Neo): a
/// halt carries over to the next connection until its reset button.
fn no_reset_on_connect() -> Arc<SimDrivers> {
    Arc::new(SimDrivers {
        device: FakeMarlinConfig {
            resets_on_connect: false,
            ..FakeMarlinConfig::default()
        },
        ..SimDrivers::default()
    })
}

fn error_code(state: &PrinterState) -> Option<String> {
    match state {
        PrinterState::Error { code, .. } => Some(code.clone()),
        _ => None,
    }
}

async fn halted(h: &Harness, device: &FakeMarlinHandle) {
    device.halt("Homing Failed");
    h.wait_until("the firmware halted", |h| {
        error_code(&h.state()).as_deref() == Some("firmware")
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn reconnect_recovers_a_halted_printer() {
    let drivers = Arc::new(SimDrivers::default());
    let h = Harness::ready(drivers.clone()).await;
    let device = drivers.device(&h.printer);
    halted(&h, &device).await;
    let before = device.connections();

    // Never on its own: a halted printer waits for a person.
    h.run_for(Duration::from_secs(60)).await;
    assert_eq!(error_code(&h.state()).as_deref(), Some("firmware"));
    assert_eq!(device.connections(), before);

    h.core
        .reconnect_printer(&h.printer)
        .await
        .expect("Reconnect is accepted on a halted printer");
    h.wait_state(PrinterState::Idle).await;
    assert_eq!(device.connections(), before + 1);
    assert!(!device.is_halted());
}

#[tokio::test(start_paused = true)]
async fn reconnect_is_refused_while_printing() {
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let device = drivers.device(&h.printer);
    let _job = h.print(&gcode(3000)).await;
    h.wait_state(PrinterState::Printing).await;
    let before = device.connections();

    assert!(matches!(
        h.core.reconnect_printer(&h.printer).await,
        Err(TrayError::PrinterActive)
    ));
    h.run_for(Duration::from_secs(1)).await;
    assert_eq!(h.state(), PrinterState::Printing);
    assert_eq!(device.connections(), before);
}

#[tokio::test(start_paused = true)]
async fn a_board_that_stays_halted_says_why() {
    let drivers = no_reset_on_connect();
    let h = Harness::ready(drivers.clone()).await;
    let device = drivers.device(&h.printer);
    halted(&h, &device).await;

    // Reconnecting reaches the port, but the halted board answers nothing:
    // the printer is `timeout` with words that say how to reset it.
    h.core.reconnect_printer(&h.printer).await.unwrap();
    h.wait_until("timeout, saying why", |h| match h.state() {
        PrinterState::Error { code, message } => {
            code == "timeout" && message.contains("reset button")
        }
        _ => false,
    })
    .await;
    assert!(device.is_halted());

    // Tries go on every 5 s; after the reset button the next one connects.
    device.reset();
    h.wait_state(PrinterState::Idle).await;
}

/// Which failed tries are logged at info. (Decided apart from the log
/// itself: a log capture here would race the other tests' threads over
/// tracing's shared callsite cache.)
#[test]
fn a_failed_try_is_logged_once() {
    let mut last = None;
    let silent = "its USB port opened, but nothing answered for 15 s".to_string();
    assert!(crate::printer::new_failure(&mut last, silent.clone()));
    for _ in 0..5 {
        assert!(!crate::printer::new_failure(&mut last, silent.clone()));
    }
    // A different reason is logged; so is the same one after a success or a
    // Reconnect clears it.
    assert!(crate::printer::new_failure(
        &mut last,
        "port not found".into()
    ));
    last = None;
    assert!(crate::printer::new_failure(
        &mut last,
        "port not found".into()
    ));
}

#[tokio::test(start_paused = true)]
async fn a_halted_board_is_tried_every_5_s() {
    let drivers = no_reset_on_connect();
    let h = Harness::ready(drivers.clone()).await;
    let device = drivers.device(&h.printer);
    halted(&h, &device).await;
    let before = device.connections();
    h.core.reconnect_printer(&h.printer).await.unwrap();

    // Each try waits 15 s for an answer, then 5 s until the next.
    h.run_for(Duration::from_secs(90)).await;
    assert!(
        device.connections() >= before + 3,
        "{}",
        device.connections()
    );
}
