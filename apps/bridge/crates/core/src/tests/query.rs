//! Printer queries (`printer.query`; bridge-hub protocol, "Printer
//! queries") through the bridge core: the gate first, then the one line the
//! driver sends, checked again; the answer, then the result.

use std::sync::Arc;
use std::time::Duration;

use refab_protocol::commands::{Axis, Home, PrinterQuery, QueryName};
use refab_protocol::events::{PrinterState, QueryAnswer};
use refab_protocol::{BridgeBody, CommandBody, RejectReason};

use super::spy::SpyDrivers;
use super::*;

fn query(q: QueryName) -> CommandBody {
    CommandBody::PrinterQuery(PrinterQuery { query: q })
}

fn answers(h: &Harness) -> Vec<QueryAnswer> {
    h.sent(|b| match b {
        BridgeBody::PrinterQueryAnswer(a) => Some(a),
        _ => None,
    })
}

fn error_code(outcome: Outcome) -> String {
    match outcome {
        Outcome::Error { code, .. } => code,
        Outcome::Ok => panic!("not an error"),
    }
}

#[tokio::test(start_paused = true)]
async fn every_query_is_answered_then_ok() {
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let device = drivers.device(&h.printer);
    for q in [
        QueryName::FirmwareInfo,
        QueryName::Position,
        QueryName::Endstops,
        QueryName::Temperatures,
        QueryName::Settings,
        QueryName::BedMesh,
    ] {
        let c = h.cmd(query(q));
        let id = c.id().clone();
        Harness::accepted(&h.send(c).await);
        assert_eq!(h.result(&id).await, Outcome::Ok, "{q}");
        let answer = answers(&h)
            .into_iter()
            .find(|a| a.command_id == id)
            .unwrap_or_else(|| panic!("no answer to {q}"));
        assert_eq!(answer.query, q);
        assert!(!answer.lines.is_empty(), "{q}");
    }
    let all = answers(&h);
    let pos = all.iter().find(|a| a.query == QueryName::Position).unwrap();
    assert!(pos.data.0.contains_key("x_mm"), "{:?}", pos.data);
    let ends = all.iter().find(|a| a.query == QueryName::Endstops).unwrap();
    assert_eq!(ends.data.0["endstops"]["z_min"], "triggered");
    // Each sent its one line, and nothing moved or heated.
    let executed = device.executed();
    for line in ["M115", "M114", "M119", "M503", "M420 V"] {
        assert!(executed.iter().any(|l| l == line), "{line}: {executed:?}");
    }
    assert!(
        !executed
            .iter()
            .any(|l| l.starts_with("G28") || l.starts_with("G1 ") || l.starts_with("M104")),
        "{executed:?}"
    );
    assert_eq!(h.state(), PrinterState::Idle);
}

#[tokio::test(start_paused = true)]
async fn a_query_while_printing_or_halted_is_refused_by_the_gate() {
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let device = drivers.device(&h.printer);
    let file = gcode(3000);
    let _job = h.print(&file).await;
    let c = h.cmd(query(QueryName::Position));
    Harness::rejected(&h.send(c).await, RejectReason::PrinterNotIdle);
    assert!(!device.executed().iter().any(|l| l == "M114"));
    assert!(answers(&h).is_empty());

    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let device = drivers.device(&h.printer);
    device.halt("Printer halted. kill() called!");
    h.wait_until("in error", |h| {
        matches!(h.state(), PrinterState::Error { .. })
    })
    .await;
    let c = h.cmd(query(QueryName::FirmwareInfo));
    Harness::rejected(&h.send(c).await, RejectReason::PrinterNotIdle);
    assert!(answers(&h).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_printer_without_power_answers_no_power() {
    let drivers = Arc::new(SimDrivers::default());
    let mut h = Harness::ready(drivers.clone()).await;
    let device = drivers.device(&h.printer);
    device.power_supply(false);
    let home = h.cmd(CommandBody::PrinterHome(Home {
        axes: vec![Axis::X, Axis::Y, Axis::Z],
    }));
    let id = home.id().clone();
    Harness::accepted(&h.send(home).await);
    assert_eq!(error_code(h.result(&id).await), "printer_error");

    let c = h.cmd(query(QueryName::Endstops));
    let id = c.id().clone();
    Harness::accepted(&h.send(c).await);
    match h.result(&id).await {
        Outcome::Error { code, message } => {
            assert_eq!(code, "no_power");
            assert!(message.contains("USB cable's power only"), "{message}");
        }
        other => panic!("{other:?}"),
    }
    assert!(!device.executed().iter().any(|l| l == "M119"));
    assert!(answers(&h).is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_driver_without_queries_answers_unsupported_and_a_silent_one_times_out() {
    let drivers = SpyDrivers::default();
    let spy = drivers.0.clone();
    let mut h = Harness::ready(Arc::new(drivers)).await;
    let c = h.cmd(query(QueryName::Settings));
    let id = c.id().clone();
    Harness::accepted(&h.send(c).await);
    assert_eq!(error_code(h.result(&id).await), "unsupported");
    assert!(spy.calls().contains(&"query settings".to_owned()));

    spy.hold_query(true);
    let c = h.cmd(query(QueryName::Position));
    let id = c.id().clone();
    Harness::accepted(&h.send(c).await);
    h.run_for(Duration::from_secs(9)).await;
    assert!(h.result_of(&id).is_none(), "answered before 10 s");
    h.run_for(Duration::from_secs(2)).await;
    assert_eq!(error_code(h.result(&id).await), "timeout");
    assert!(answers(&h).is_empty());
    // The printer task goes on: the next command is run.
    spy.hold_query(false);
    let c = h.cmd(query(QueryName::BedMesh));
    let id = c.id().clone();
    Harness::accepted(&h.send(c).await);
    assert_eq!(error_code(h.result(&id).await), "unsupported");
}
