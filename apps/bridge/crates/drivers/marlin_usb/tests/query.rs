//! Printer queries (`printer.query`) against the fake Marlin device, on
//! paused tokio time (spec `printer-driver-interface.md`, "Queries").

mod common;

use std::time::Duration;

use common::{Rig, connected, job_file, moves};
use refab_driver::serde_json::{self, json};
use refab_driver::{Axes, DriverError, PrinterDriver, PrinterQuery, PrinterState};
use refab_driver_marlin_usb::MarlinConfig;
use refab_driver_marlin_usb::query::QUERY_LINES;
use refab_driver_marlin_usb::sim::{FakeMarlinConfig, Firmware};

fn allow_all(_: &str) -> bool {
    true
}

async fn bltouch_rig() -> Rig {
    connected(
        FakeMarlinConfig {
            firmware: Firmware::ender3_bltouch(),
            ..FakeMarlinConfig::default()
        },
        MarlinConfig::default(),
    )
    .await
}

fn count(rig: &Rig, line: &str) -> usize {
    rig.device.executed().iter().filter(|l| *l == line).count()
}

fn is_no_power(e: &DriverError) -> bool {
    matches!(e, DriverError::Printer { code, .. } if code == "no_power")
}

#[tokio::test(start_paused = true)]
async fn every_query_is_answered_with_fields_and_lines() {
    let mut rig = bltouch_rig().await;

    let fw = rig
        .driver
        .query(PrinterQuery::FirmwareInfo, &allow_all)
        .await
        .unwrap();
    assert_eq!(fw.data["firmware_name"], "Marlin");
    assert_eq!(fw.data["capabilities"]["AUTOLEVEL"], true);
    assert!(fw.lines[0].starts_with("FIRMWARE_NAME:"), "{:?}", fw.lines);

    let pos = rig
        .driver
        .query(PrinterQuery::Position, &allow_all)
        .await
        .unwrap();
    assert_eq!(
        serde_json::Value::Object(pos.data),
        json!({"x_mm": 0.0, "y_mm": 0.0, "z_mm": 0.0, "e_mm": 0.0})
    );

    let ends = rig
        .driver
        .query(PrinterQuery::Endstops, &allow_all)
        .await
        .unwrap();
    assert_eq!(
        ends.data["endstops"],
        json!({"x_min": "open", "y_min": "open", "z_min": "triggered"})
    );
    assert_eq!(ends.lines[0], "Reporting endstop status");

    let temps = rig
        .driver
        .query(PrinterQuery::Temperatures, &allow_all)
        .await
        .unwrap();
    assert_eq!(temps.data["temps"][0]["heater"], "nozzle");
    assert!(temps.data["temps"][0]["actual_c"].is_number());
    assert_eq!(temps.lines.len(), 1);
    assert!(temps.lines[0].starts_with("ok T:"), "{:?}", temps.lines);

    let settings = rig
        .driver
        .query(PrinterQuery::Settings, &allow_all)
        .await
        .unwrap();
    assert_eq!(settings.data["steps_per_mm"]["z"], 400.0);
    assert_eq!(settings.data["probe_offset_mm"]["z"], -2.05);

    let mesh = rig
        .driver
        .query(PrinterQuery::BedMesh, &allow_all)
        .await
        .unwrap();
    assert_eq!(mesh.data["leveling_on"], true);
    assert_eq!(mesh.data["mesh"][2][2], -0.11);

    // Each query sent its one line once, and nothing else was sent for it.
    for line in QUERY_LINES {
        assert!(count(&rig, line) >= 1, "{line} not sent");
    }
    assert_eq!(count(&rig, "M114"), 1);
    assert_eq!(count(&rig, "M119"), 1);
    assert_eq!(count(&rig, "M420 V"), 1);
    // Nothing moved or heated.
    let executed = rig.device.executed();
    assert!(
        !executed
            .iter()
            .any(|l| l.starts_with("G28") || l.starts_with("G1") || l.starts_with("M104")),
        "{executed:?}"
    );
    assert_eq!(rig.driver.state().await.unwrap(), PrinterState::Idle);
}

#[tokio::test(start_paused = true)]
async fn a_query_leaves_temperature_polling_running() {
    // No automatic reports: the driver polls with M105.
    let mut rig = connected(
        FakeMarlinConfig {
            firmware: Firmware::ender3_marlin_1_1().with_cap("AUTOREPORT_TEMP", false),
            ..FakeMarlinConfig::default()
        },
        MarlinConfig::default(),
    )
    .await;
    rig.run_for(Duration::from_secs(10)).await;
    let before = count(&rig, "M105");
    assert!(before >= 3, "polling before: {before}");
    for q in PrinterQuery::ALL {
        rig.driver.query(q, &allow_all).await.unwrap();
    }
    let after_queries = count(&rig, "M105");
    rig.run_for(Duration::from_secs(10)).await;
    // The `temperatures` query sent one M105 of its own; the polls went on.
    assert!(
        count(&rig, "M105") >= after_queries + 3,
        "polling stopped: {after_queries} → {}",
        count(&rig, "M105")
    );
}

#[tokio::test(start_paused = true)]
async fn a_query_the_gate_refuses_is_not_sent() {
    let mut rig = bltouch_rig().await;
    let err = rig
        .driver
        .query(PrinterQuery::Position, &|_: &str| false)
        .await
        .unwrap_err();
    assert!(matches!(err, DriverError::WrongState { .. }), "{err}");
    assert_eq!(count(&rig, "M114"), 0);
}

#[tokio::test(start_paused = true)]
async fn a_printer_without_power_refuses_queries() {
    let mut rig = bltouch_rig().await;
    rig.device.power_supply(false);
    let err = rig.driver.home(Axes::ALL).await.unwrap_err();
    assert!(is_no_power(&err), "{err}");

    let err = rig
        .driver
        .query(PrinterQuery::Endstops, &allow_all)
        .await
        .unwrap_err();
    assert!(is_no_power(&err), "{err}");
    assert!(err.to_string().contains("USB cable's power only"), "{err}");
    assert_eq!(count(&rig, "M119"), 0);

    // Switched on and checked again, queries are answered.
    rig.run_for(Duration::from_secs(60)).await;
    rig.device.power_supply(true);
    rig.driver.home(Axes::ALL).await.unwrap();
    rig.driver
        .query(PrinterQuery::Endstops, &allow_all)
        .await
        .unwrap();
    assert_eq!(count(&rig, "M119"), 1);
}

#[tokio::test(start_paused = true)]
async fn a_query_runs_while_paused_but_not_while_printing() {
    let mut rig = bltouch_rig().await;
    let file = job_file(&moves(200));
    rig.start(&file).await;
    let err = rig
        .driver
        .query(PrinterQuery::Position, &allow_all)
        .await
        .unwrap_err();
    assert!(matches!(err, DriverError::WrongState { .. }), "{err}");

    rig.driver.pause().await.unwrap();
    assert_eq!(rig.driver.state().await.unwrap(), PrinterState::Paused);
    let pos = rig
        .driver
        .query(PrinterQuery::Position, &allow_all)
        .await
        .unwrap();
    assert!(pos.data.contains_key("x_mm"));
    assert_eq!(rig.driver.state().await.unwrap(), PrinterState::Paused);
}

#[tokio::test(start_paused = true)]
async fn a_halted_printer_refuses_queries() {
    let mut rig = bltouch_rig().await;
    rig.device.halt("Printer halted. kill() called!");
    rig.run_for(Duration::from_secs(5)).await;
    let err = rig
        .driver
        .query(PrinterQuery::FirmwareInfo, &allow_all)
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            DriverError::WrongState { .. } | DriverError::NotConnected
        ),
        "{err}"
    );
}
