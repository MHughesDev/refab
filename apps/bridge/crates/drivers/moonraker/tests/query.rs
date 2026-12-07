//! Printer queries (`printer.query`) against the fake Moonraker (spec
//! `printer-driver-interface.md`, "Queries").

mod common;

use common::{JobFile, progressed, wait_for, wait_state};
use refab_driver::{DriverError, PrinterDriver, PrinterQuery, PrinterState};
use refab_driver_moonraker::sim::{FakeMoonraker, FakeMoonrakerConfig, SimModel};
use refab_driver_moonraker::{MoonrakerConfig, MoonrakerDriver, QUERY_REQUESTS};

fn allow_all(_: &str) -> bool {
    true
}

async fn connected() -> (
    MoonrakerDriver,
    FakeMoonraker,
    refab_driver_moonraker::sim::SimCable,
) {
    let sim = FakeMoonraker::new(FakeMoonrakerConfig {
        model: SimModel::Voron,
        ..FakeMoonrakerConfig::default()
    });
    let (mut driver, cable) = sim.driver(MoonrakerConfig::default());
    driver.connect().await.unwrap();
    wait_state(&driver, "Idle", |s| *s == PrinterState::Idle).await;
    (driver, sim, cable)
}

#[tokio::test(start_paused = true)]
async fn every_query_is_answered_through_read_only_requests() {
    let (mut driver, sim, _cable) = connected().await;
    let before = sim.requests().len();

    let fw = driver
        .query(PrinterQuery::FirmwareInfo, &allow_all)
        .await
        .unwrap();
    assert_eq!(fw.data["firmware_name"], "Klipper");
    assert!(fw.data["firmware_version"].is_string(), "{:?}", fw.data);

    let pos = driver
        .query(PrinterQuery::Position, &allow_all)
        .await
        .unwrap();
    assert_eq!(pos.data["x_mm"], 0.0);
    assert_eq!(pos.data["homed_axes"], "xyz");

    let ends = driver
        .query(PrinterQuery::Endstops, &allow_all)
        .await
        .unwrap();
    assert_eq!(ends.data["endstops"]["z"], "triggered");

    let temps = driver
        .query(PrinterQuery::Temperatures, &allow_all)
        .await
        .unwrap();
    assert_eq!(temps.data["temps"][0]["heater"], "nozzle");
    assert_eq!(temps.data["temps"][1]["heater"], "bed");

    let settings = driver
        .query(PrinterQuery::Settings, &allow_all)
        .await
        .unwrap();
    assert!(settings.data["max_accel_mm_s2"]["x"].is_number());

    let mesh = driver
        .query(PrinterQuery::BedMesh, &allow_all)
        .await
        .unwrap();
    assert_eq!(mesh.data["leveling_on"], true);
    assert!(mesh.data["mesh"].is_array());

    // Exactly the listed requests, all GETs: nothing posted, no G-code.
    let sent: Vec<String> = sim.requests()[before..].to_vec();
    assert_eq!(sent.len(), 6, "{sent:?}");
    for r in &sent {
        assert!(QUERY_REQUESTS.contains(&r.as_str()), "{r}");
    }
    assert!(sim.scripts().is_empty(), "{:?}", sim.scripts());
}

#[tokio::test(start_paused = true)]
async fn a_query_the_gate_refuses_is_not_sent() {
    let (mut driver, sim, _cable) = connected().await;
    let before = sim.requests().len();
    let err = driver
        .query(PrinterQuery::Endstops, &|_: &str| false)
        .await
        .unwrap_err();
    assert!(matches!(err, DriverError::WrongState { .. }), "{err}");
    assert_eq!(sim.requests().len(), before);
}

#[tokio::test(start_paused = true)]
async fn queries_are_refused_while_printing_and_after_an_emergency_stop() {
    let (mut driver, _sim, _cable) = connected().await;
    let mut events = driver.events();
    let file = JobFile::new(400);
    let prepared = driver.prepare_job(&file.job).await.unwrap();
    driver.start_job(&prepared).await.unwrap();
    wait_for(&mut events, "progress", progressed).await;
    let err = driver
        .query(PrinterQuery::Position, &allow_all)
        .await
        .unwrap_err();
    assert!(matches!(err, DriverError::WrongState { .. }), "{err}");

    driver.emergency_stop().await.unwrap();
    let err = driver
        .query(PrinterQuery::Position, &allow_all)
        .await
        .unwrap_err();
    assert!(matches!(err, DriverError::WrongState { .. }), "{err}");
}
