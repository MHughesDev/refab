//! The moonraker driver against the fake Moonraker over the in-memory
//! transports (spec: printer-driver-interface › `moonraker` specifics).

mod common;

use std::time::Duration;

use common::{JobFile, collect, progressed, wait_for, wait_state};
use refab_driver::conformance::SimControl;
use refab_driver::{
    Axes, AxisLimits, BuildVolume, DriverError, Heater, JobLocation, Leveling, PrinterDriver,
    PrinterEvent, PrinterState, ProbeOffset, RelativeMove,
};
use refab_driver_moonraker::sim::{FakeMoonraker, FakeMoonrakerConfig, SimModel};
use refab_driver_moonraker::{
    DETECTION_QUERIES, ERROR_KLIPPY_DISCONNECTED, ERROR_PRINTER_PAUSED, MoonrakerConfig,
    MoonrakerDriver, QUERY_SYSTEM_INFO, TempCaps, UserCaps,
};

fn fake(model: SimModel) -> FakeMoonraker {
    FakeMoonraker::new(FakeMoonrakerConfig {
        model,
        ..FakeMoonrakerConfig::default()
    })
}

async fn connected(
    model: SimModel,
) -> (
    MoonrakerDriver,
    FakeMoonraker,
    refab_driver_moonraker::sim::SimCable,
) {
    let sim = fake(model);
    let (mut driver, cable) = sim.driver(MoonrakerConfig::default());
    driver.connect().await.unwrap();
    wait_state(&driver, "Idle", |s| *s == PrinterState::Idle).await;
    (driver, sim, cable)
}

fn is_command(r: &str) -> bool {
    r.starts_with("POST ") || r == "WS printer.emergency_stop"
}

#[tokio::test(start_paused = true)]
async fn moonraker_upload_then_start() {
    let (mut driver, sim, _cable) = connected(SimModel::Voron).await;
    let mut events = driver.events();
    let file = JobFile::new(40);

    let prepared = driver.prepare_job(&file.job).await.unwrap();
    let name = format!("refab-{}.gcode", file.job.job_id);
    assert_eq!(prepared.job_id, file.job.job_id);
    assert_eq!(prepared.location, JobLocation::Remote(name.clone()));
    assert_eq!(
        prepared.size_bytes,
        std::fs::metadata(&file.job.path).unwrap().len()
    );
    assert_eq!(sim.files(), vec![name.clone()]);
    // Uploading does not start anything.
    assert_eq!(driver.state().await.unwrap(), PrinterState::Idle);
    assert_eq!(sim.klipper_state().0, "standby");

    driver.start_job(&prepared).await.unwrap();
    let commands: Vec<String> = sim
        .requests()
        .into_iter()
        .filter(|r| is_command(r))
        .collect();
    assert_eq!(
        commands,
        vec![
            "POST /server/files/upload".to_owned(),
            format!("POST /printer/print/start?filename={name}"),
        ]
    );
    let seen = wait_for(&mut events, "JobFinished", |e| {
        *e == PrinterEvent::JobFinished
    })
    .await;
    assert!(seen.contains(&PrinterEvent::State(PrinterState::Preparing)));
    assert!(seen.contains(&PrinterEvent::State(PrinterState::Printing)));
    wait_state(&driver, "Idle", |s| *s == PrinterState::Idle).await;

    // A file that is not on the printer cannot be started, and a local one
    // is refused.
    let local = refab_driver::PreparedJob {
        location: JobLocation::Local(file.job.path.clone()),
        ..prepared.clone()
    };
    assert!(matches!(
        driver.start_job(&local).await,
        Err(DriverError::InvalidArgument(_))
    ));
    let missing = refab_driver::PreparedJob {
        location: JobLocation::Remote("nope.gcode".into()),
        ..prepared
    };
    assert!(matches!(
        driver.start_job(&missing).await,
        Err(DriverError::Printer { code, .. }) if code == "http_404"
    ));
    assert_eq!(driver.state().await.unwrap(), PrinterState::Idle);
}

#[tokio::test(start_paused = true)]
async fn prepare_job_refuses_hot_or_empty_files_without_uploading() {
    let (mut driver, sim, _cable) = connected(SimModel::Ender3).await;
    for text in [
        "; only comments\n",
        "G28\nM104 S300\nG1 X1\n",
        "M140 S131\n",
    ] {
        let file = JobFile::with_text(text);
        assert!(
            matches!(
                driver.prepare_job(&file.job).await,
                Err(DriverError::InvalidArgument(_))
            ),
            "{text:?}"
        );
    }
    assert!(sim.files().is_empty());
    assert!(!sim.requests().iter().any(|r| r.starts_with("POST")));
}

/// The person's caps, handed in by the bridge core, limit the driver as well
/// as Klipper's `max_temp` (G-07, ADR-0050): typed controls, raw lines and
/// job files; unknown caps and a chamber refuse anything above 0.
#[tokio::test(start_paused = true)]
async fn moonraker_uses_the_persons_caps() {
    let sim = fake(SimModel::Voron);
    let caps = UserCaps::new();
    let (mut driver, _cable) = sim.driver(MoonrakerConfig {
        user_caps: Some(caps.clone()),
        ..MoonrakerConfig::default()
    });
    driver.connect().await.unwrap();
    wait_state(&driver, "Idle", |s| *s == PrinterState::Idle).await;
    let refused = |r: Result<(), DriverError>| matches!(r, Err(DriverError::InvalidArgument(_)));

    // Unknown caps (before the first config.sync): only off.
    assert!(refused(
        driver.set_temperature(Heater::Nozzle(0), 200.0).await
    ));
    driver
        .set_temperature(Heater::Nozzle(0), 0.0)
        .await
        .unwrap();

    caps.set(TempCaps {
        nozzle_c: Some(240.0),
        bed_c: Some(90.0),
    });
    driver
        .set_temperature(Heater::Nozzle(0), 240.0)
        .await
        .unwrap();
    driver.set_temperature(Heater::Bed, 90.0).await.unwrap();
    // Under Klipper's max_temp (Voron: 300 °C nozzle, 120 °C bed) but over
    // the person's caps.
    assert!(refused(
        driver.set_temperature(Heater::Nozzle(0), 260.0).await
    ));
    assert!(refused(driver.set_temperature(Heater::Bed, 100.0).await));
    assert!(refused(driver.set_temperature(Heater::Chamber, 40.0).await));
    for bad in [
        "M104 S250",
        "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=250",
        "SET_HEATER_TEMPERATURE HEATER=heater_bed TARGET=95",
        "SET_HEATER_TEMPERATURE HEATER=chamber_heater TARGET=40",
        "SET_HEATER_TEMPERATURE HEATER=dryer TARGET=50",
    ] {
        assert!(refused(driver.send_gcode(bad).await), "{bad}");
    }
    driver.send_gcode("M104 S230").await.unwrap();
    let hot = JobFile::with_text("G28\nM104 S245\nG1 X1\n");
    assert!(matches!(
        driver.prepare_job(&hot.job).await,
        Err(DriverError::InvalidArgument(_))
    ));
    let ok = JobFile::with_text("G28\nM104 S240\nM140 S90\nG1 X1\n");
    driver.prepare_job(&ok.job).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn moonraker_cancel_and_emergency_stop() {
    let (mut driver, sim, mut cable) = connected(SimModel::Voron).await;
    let mut events = driver.events();

    // Cancel mid-job: Idle, no JobFinished, no JobFailed (Refab cancelled).
    let file = JobFile::new(400);
    let prepared = driver.prepare_job(&file.job).await.unwrap();
    driver.start_job(&prepared).await.unwrap();
    wait_for(&mut events, "progress", progressed).await;
    driver.cancel().await.unwrap();
    assert!(
        sim.requests()
            .contains(&"POST /printer/print/cancel".to_owned())
    );
    let seen = wait_for(&mut events, "Idle", |e| {
        *e == PrinterEvent::State(PrinterState::Idle)
    })
    .await;
    assert!(!seen.iter().any(|e| matches!(
        e,
        PrinterEvent::JobFinished | PrinterEvent::JobFailed { .. }
    )));
    assert_eq!(sim.klipper_state().0, "cancelled");
    assert!(matches!(
        driver.cancel().await,
        Err(DriverError::WrongState { .. })
    ));

    // Emergency stop mid-job.
    let prepared = driver.prepare_job(&file.job).await.unwrap();
    driver.start_job(&prepared).await.unwrap();
    wait_for(&mut events, "progress", progressed).await;
    driver.emergency_stop().await.unwrap();
    assert!(
        sim.requests()
            .contains(&"POST /printer/emergency_stop".to_owned())
    );
    assert_eq!(sim.klipper_state().1, "shutdown");
    let stopped = PrinterState::error(
        "emergency_stop",
        "emergency stop: Klipper is shut down until a FIRMWARE_RESTART",
    );
    assert_eq!(driver.state().await.unwrap(), stopped);
    wait_for(&mut events, "the stop state", |e| {
        *e == PrinterEvent::State(stopped.clone())
    })
    .await;
    let after = collect(&mut events, Duration::from_secs(20)).await;
    assert!(
        !after.iter().any(|e| matches!(e, PrinterEvent::State(_))),
        "{after:?}"
    );
    assert!(!after.iter().any(progressed));
    // Everything but disconnecting is refused; nothing more is sent.
    let before = sim.requests().len();
    assert!(matches!(
        driver.start_job(&prepared).await,
        Err(DriverError::WrongState { .. })
    ));
    assert!(matches!(
        driver.set_temperature(Heater::Nozzle(0), 0.0).await,
        Err(DriverError::WrongState { .. })
    ));
    assert!(matches!(
        driver.send_gcode("FIRMWARE_RESTART").await,
        Err(DriverError::WrongState { .. })
    ));
    assert!(matches!(
        driver.home(Axes::ALL).await,
        Err(DriverError::WrongState { .. })
    ));
    assert_eq!(sim.requests().len(), before);

    // HTTP gone but the WebSocket up: the stop goes over the WebSocket.
    driver.disconnect().await.unwrap();
    sim.power_cycle();
    driver.connect().await.unwrap();
    wait_state(&driver, "Idle", |s| *s == PrinterState::Idle).await;
    let mut events = driver.events();
    let prepared = driver.prepare_job(&file.job).await.unwrap();
    driver.start_job(&prepared).await.unwrap();
    wait_for(&mut events, "progress", progressed).await;
    cable.http_plug.unplug();
    driver.emergency_stop().await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        sim.requests()
            .contains(&"WS printer.emergency_stop".to_owned())
    );
    assert_eq!(sim.klipper_state().1, "shutdown");
    assert_eq!(driver.state().await.unwrap(), stopped);

    // The printer gone altogether: nothing to stop through.
    cable.http_plug.replug();
    cable.unplug();
    // The stop stays latched; once the connection is seen gone there is
    // nothing to send it through.
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(driver.state().await.unwrap(), stopped);
    assert!(matches!(
        driver.emergency_stop().await,
        Err(DriverError::NotConnected)
    ));
}

#[tokio::test(start_paused = true)]
async fn moonraker_detects_build_volume_and_heater_limits() {
    let (mut driver, sim, _cable) = connected(SimModel::Voron).await;
    let caps = driver.connect().await.unwrap();
    wait_state(&driver, "Idle", |s| *s == PrinterState::Idle).await;
    assert_eq!(caps.firmware_name, "Klipper");
    assert_eq!(caps.firmware_version, "v0.12.0-417-g4d9c2a1b");
    let voron = BuildVolume {
        x_mm: 350.0,
        y_mm: 350.0,
        z_mm: 340.0,
    };
    assert_eq!(caps.build_volume, voron);
    assert_eq!(caps.nozzle_count, 1);
    assert_eq!(caps.max_temp(Heater::Nozzle(0)), Some(290.0));
    assert_eq!(caps.max_temp(Heater::Bed), Some(120.0));
    assert_eq!(caps.max_temp(Heater::Chamber), Some(70.0));
    assert!(caps.filament_sensor && caps.auto_bed_leveling && caps.sd_upload);
    // Connect fills only what the configuration states, as facts.
    assert_eq!(caps.detected.build_volume, Some(voron));
    assert_eq!(caps.detected.max_nozzle_c, Some(290.0));
    assert_eq!(caps.detected.max_bed_c, Some(120.0));
    assert_eq!(caps.detected.heated_bed, Some(true));
    assert_eq!(caps.detected.leveling, None);
    // The host's identity is read at connect (spec: Identity).
    assert_eq!(driver.identity(), Some("cpu:10000000a1b2c3d4"));

    // Detect: through the gate, exactly the three queries.
    let asked = std::sync::Mutex::new(Vec::new());
    let before = sim.requests().len();
    let caps = driver
        .detect(&|q: &str| {
            asked.lock().unwrap().push(q.to_owned());
            true
        })
        .await
        .unwrap();
    assert_eq!(*asked.lock().unwrap(), DETECTION_QUERIES);
    let sent: Vec<String> = sim.requests()[before..].to_vec();
    assert_eq!(
        sent,
        DETECTION_QUERIES
            .iter()
            .map(|q| (*q).to_owned())
            .collect::<Vec<_>>()
    );
    let d = &caps.detected;
    assert_eq!(d.leveling, Some(Leveling::Mesh));
    assert_eq!(d.mesh_saved, Some(true));
    assert_eq!(
        d.probe_offset,
        Some(ProbeOffset {
            x_mm: Some(0.0),
            y_mm: Some(25.0),
            z_mm: 1.95
        })
    );
    assert_eq!(
        d.max_feedrate_mm_s,
        Some(AxisLimits {
            x: 300.0,
            y: 300.0,
            z: 15.0,
            e: Some(120.0)
        })
    );
    assert_eq!(
        d.max_accel_mm_s2,
        Some(AxisLimits {
            x: 4000.0,
            y: 4000.0,
            z: 350.0,
            e: Some(1500.0)
        })
    );
    assert_eq!(d.machine_type, None, "Klipper reports no model");
    assert_eq!(driver.identity(), Some("cpu:10000000a1b2c3d4"));

    // A query the gate refuses is not sent; its part stays unknown.
    let (mut other, sim2, _cable2) = connected(SimModel::Voron).await;
    let before = sim2.requests().len();
    let caps = other
        .detect(&|q: &str| q != QUERY_SYSTEM_INFO)
        .await
        .unwrap();
    // The identity from connect stays.
    assert_eq!(other.identity(), Some("cpu:10000000a1b2c3d4"));
    assert_eq!(caps.detected.leveling, Some(Leveling::Mesh));
    assert!(
        !sim2.requests()[before..]
            .iter()
            .any(|r| r == QUERY_SYSTEM_INFO)
    );

    // The Ender 3: cartesian, a negative position_min is not printable, no probe.
    let (mut ender, _sim3, _cable3) = connected(SimModel::Ender3).await;
    let caps = ender.detect(&|_: &str| true).await.unwrap();
    assert_eq!(
        caps.build_volume,
        BuildVolume {
            x_mm: 235.0,
            y_mm: 235.0,
            z_mm: 250.0
        }
    );
    assert_eq!(caps.max_temp(Heater::Nozzle(0)), Some(250.0));
    assert_eq!(caps.max_temp(Heater::Bed), Some(130.0));
    assert_eq!(caps.max_temp(Heater::Chamber), None);
    assert!(!caps.filament_sensor && !caps.auto_bed_leveling);
    assert_eq!(caps.detected.leveling, Some(Leveling::None));
    assert_eq!(caps.detected.probe_offset, None);
    assert_eq!(caps.detected.mesh_saved, None);
    // The cap is the person's: the driver enforces only Klipper's own max.
    assert!(matches!(
        ender.set_temperature(Heater::Nozzle(0), 251.0).await,
        Err(DriverError::InvalidArgument(_))
    ));

    // Only while idle with no job.
    let file = JobFile::new(400);
    let prepared = driver.prepare_job(&file.job).await.unwrap();
    driver.start_job(&prepared).await.unwrap();
    assert!(matches!(
        driver.detect(&|_: &str| true).await,
        Err(DriverError::WrongState { .. })
    ));
}

#[tokio::test(start_paused = true)]
async fn faults_from_the_printer_through_the_driver() {
    let (mut driver, sim, _cable) = connected(SimModel::Voron).await;
    let mut events = driver.events();
    let file = JobFile::new(400);

    // Paused on the printer's screen: PrinterError, then Paused.
    let prepared = driver.prepare_job(&file.job).await.unwrap();
    driver.start_job(&prepared).await.unwrap();
    wait_for(&mut events, "progress", progressed).await;
    sim.panel_pause("Paused from the screen");
    let seen = wait_for(&mut events, "Paused", |e| {
        *e == PrinterEvent::State(PrinterState::Paused)
    })
    .await;
    let n = seen.len();
    assert_eq!(
        seen[n - 2],
        PrinterEvent::PrinterError {
            code: ERROR_PRINTER_PAUSED.into(),
            message: "Paused from the screen".into()
        }
    );
    // The driver never resumes on its own.
    let quiet = collect(&mut events, Duration::from_secs(20)).await;
    assert!(!quiet.contains(&PrinterEvent::State(PrinterState::Printing)));
    assert!(!sim.requests().iter().any(|r| r.contains("resume")));
    driver.cancel().await.unwrap();
    wait_state(&driver, "Idle", |s| *s == PrinterState::Idle).await;

    // Runout: FilamentRunout, then Paused.
    let mut events = driver.events();
    let prepared = driver.prepare_job(&file.job).await.unwrap();
    driver.start_job(&prepared).await.unwrap();
    wait_for(&mut events, "progress", progressed).await;
    sim.runout();
    let seen = wait_for(&mut events, "Paused", |e| {
        *e == PrinterEvent::State(PrinterState::Paused)
    })
    .await;
    assert_eq!(seen[seen.len() - 2], PrinterEvent::FilamentRunout);
    driver.cancel().await.unwrap();
    wait_state(&driver, "Idle", |s| *s == PrinterState::Idle).await;

    // Cancelled on the printer: JobFailed, then Idle.
    sim.power_cycle();
    driver.connect().await.unwrap();
    wait_state(&driver, "Idle", |s| *s == PrinterState::Idle).await;
    let mut events = driver.events();
    let prepared = driver.prepare_job(&file.job).await.unwrap();
    driver.start_job(&prepared).await.unwrap();
    wait_for(&mut events, "progress", progressed).await;
    sim.cancel_on_printer();
    let seen = wait_for(&mut events, "Idle", |e| {
        *e == PrinterEvent::State(PrinterState::Idle)
    })
    .await;
    assert!(seen.contains(&PrinterEvent::JobFailed {
        reason: "the job was cancelled on the printer".into()
    }));

    // Klipper shuts down mid-job: JobFailed, then Error{firmware} with its message.
    let mut events = driver.events();
    let prepared = driver.prepare_job(&file.job).await.unwrap();
    driver.start_job(&prepared).await.unwrap();
    wait_for(&mut events, "progress", progressed).await;
    let msg = "MCU 'mcu' shutdown: Timer too close";
    sim.shutdown(msg);
    let seen = wait_for(&mut events, "Error", |e| {
        matches!(e, PrinterEvent::State(PrinterState::Error { .. }))
    })
    .await;
    assert_eq!(
        seen.last().unwrap(),
        &PrinterEvent::State(PrinterState::error("firmware", msg))
    );
    assert!(
        seen.iter()
            .any(|e| matches!(e, PrinterEvent::JobFailed { reason } if reason.contains(msg)))
    );
    assert!(!seen.contains(&PrinterEvent::JobFinished));
    // A FIRMWARE_RESTART is the person's, never the driver's.
    assert!(!sim.scripts().iter().any(|s| s.contains("FIRMWARE_RESTART")));
}

#[tokio::test(start_paused = true)]
async fn klippy_disconnect_and_ready_resubscribe_without_commands() {
    let (driver, sim, _cable) = connected(SimModel::Voron).await;
    let mut events = driver.events();
    sim.klippy_disconnect();
    wait_for(&mut events, "klippy_disconnected", |e| {
        matches!(e, PrinterEvent::State(PrinterState::Error { code, .. }) if code == ERROR_KLIPPY_DISCONNECTED)
    })
    .await;
    let before = sim.requests().len();
    sim.klippy_ready();
    wait_for(&mut events, "Idle", |e| {
        *e == PrinterEvent::State(PrinterState::Idle)
    })
    .await;
    assert_eq!(
        sim.requests()[before..],
        ["WS printer.objects.subscribe".to_owned()]
    );
}

#[tokio::test(start_paused = true)]
async fn typed_controls_build_their_own_gcode() {
    let (mut driver, sim, _cable) = connected(SimModel::Voron).await;
    driver
        .set_temperature(Heater::Nozzle(0), 215.0)
        .await
        .unwrap();
    driver.set_temperature(Heater::Bed, 60.0).await.unwrap();
    driver.set_temperature(Heater::Chamber, 45.5).await.unwrap();
    driver
        .home(Axes {
            x: true,
            y: true,
            z: false,
        })
        .await
        .unwrap();
    driver
        .move_axes(RelativeMove {
            x_mm: 5.0,
            y_mm: -2.5,
            z_mm: 0.0,
            feedrate_mm_min: 1200.0,
        })
        .await
        .unwrap();
    driver.send_gcode("M105 ; read temps").await.unwrap();
    assert_eq!(
        sim.scripts(),
        vec![
            "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=215",
            "SET_HEATER_TEMPERATURE HEATER=heater_bed TARGET=60",
            "SET_HEATER_TEMPERATURE HEATER=chamber_heater TARGET=45.5",
            "G28 X Y",
            "SAVE_GCODE_STATE NAME=refab_move\nG91\nG1 X5 Y-2.5 F1200\nRESTORE_GCODE_STATE NAME=refab_move",
            "M105",
        ]
    );
    assert_eq!(sim.target("extruder"), Some(215.0));
    assert_eq!(sim.target("heater_generic chamber_heater"), Some(45.5));
    for bad in ["M112", "G28\nM112", "G1 X1\rM500", ""] {
        assert!(matches!(
            driver.send_gcode(bad).await,
            Err(DriverError::InvalidArgument(_))
        ));
    }
    assert!(matches!(
        driver.home(Axes::NONE).await,
        Err(DriverError::InvalidArgument(_))
    ));
    assert_eq!(sim.scripts().len(), 6, "nothing refused was sent");
}

#[tokio::test(start_paused = true)]
async fn moonraker_reconnect_never_replays_a_command() {
    let (mut driver, sim, mut cable) = connected(SimModel::Voron).await;
    let mut events = driver.events();
    let file = JobFile::new(400);

    // 1. The printer's host loses power mid-job, with a pause just sent.
    let prepared = driver.prepare_job(&file.job).await.unwrap();
    driver.start_job(&prepared).await.unwrap();
    wait_for(&mut events, "progress", progressed).await;
    driver.pause().await.unwrap();
    cable.unplug();
    let seen = wait_for(&mut events, "disconnected", |e| {
        matches!(e, PrinterEvent::State(PrinterState::Error { code, .. }) if code == "disconnected")
    })
    .await;
    assert!(!seen.iter().any(|e| matches!(
        e,
        PrinterEvent::JobFinished | PrinterEvent::JobFailed { .. }
    )));
    // Commands fail while it is gone, and nothing is queued for later.
    assert!(matches!(
        driver.resume().await,
        Err(DriverError::NotConnected)
    ));
    assert!(matches!(
        driver.cancel().await,
        Err(DriverError::NotConnected)
    ));
    assert!(matches!(
        driver.set_temperature(Heater::Nozzle(0), 200.0).await,
        Err(DriverError::NotConnected)
    ));
    assert!(matches!(
        driver.start_job(&prepared).await,
        Err(DriverError::NotConnected)
    ));

    cable.replug();
    let before = sim.requests().len();
    driver.connect().await.unwrap();
    wait_state(&driver, "Idle", |s| *s == PrinterState::Idle).await;
    let after = collect(&mut events, Duration::from_secs(30)).await;
    let sent: Vec<String> = sim.requests()[before..].to_vec();
    assert!(
        sent.iter()
            .all(|r| r.starts_with("GET ") || r == "WS printer.objects.subscribe"),
        "only reads after a reconnect: {sent:?}"
    );
    assert!(sim.scripts().is_empty());
    assert!(!after.iter().any(|e| matches!(
        e,
        PrinterEvent::State(
            PrinterState::Printing | PrinterState::Paused | PrinterState::Preparing
        )
    )));
    assert_eq!(sim.klipper_state().0, "standby");

    // 2. Only the network drops (Klipper keeps printing): the reconnect
    //    reports the print as it is, sends nothing, and does not take the
    //    job back as Refab's own (no JobFinished when it ends).
    let mut events = driver.events();
    let prepared = driver.prepare_job(&file.job).await.unwrap();
    driver.start_job(&prepared).await.unwrap();
    wait_for(&mut events, "progress", progressed).await;
    cable.ws_plug.unplug();
    wait_state(&driver, "disconnected", PrinterState::is_error).await;
    cable.ws_plug.replug();
    let before = sim.requests().len();
    driver.connect().await.unwrap();
    wait_state(&driver, "Printing", |s| *s == PrinterState::Printing).await;
    let after = wait_for(&mut events, "Idle", |e| {
        *e == PrinterEvent::State(PrinterState::Idle)
    })
    .await;
    assert!(!after.contains(&PrinterEvent::JobFinished));
    let sent: Vec<String> = sim.requests()[before..].to_vec();
    assert!(
        sent.iter()
            .all(|r| r.starts_with("GET ") || r == "WS printer.objects.subscribe"),
        "only reads after a reconnect: {sent:?}"
    );
    assert_eq!(sim.klipper_state().0, "complete");
}
