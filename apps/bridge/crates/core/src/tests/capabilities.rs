//! Detection and the `printer.capabilities` report (ADR-0033): what the
//! printer tells about itself goes to the cloud, read only through the
//! gate's detection queries, only while idle, and an emergency stop still
//! wins.

use std::sync::Arc;
use std::time::Duration;

use refab_driver_marlin_usb::sim::{Fault, Firmware, Trigger};
use refab_link::SnapshotProvider;
use refab_protocol::commands::Empty;
use refab_protocol::events::{CapabilitiesReport, DetectedLeveling, ProbeOffset};
use refab_protocol::{BridgeBody, CommandBody, Outcome};

use super::spy::SpyDrivers;
use super::*;

fn reports(h: &Harness) -> Vec<CapabilitiesReport> {
    h.sent(|b| match b {
        BridgeBody::PrinterCapabilities(r) => Some(*r),
        _ => None,
    })
}

fn bltouch() -> Arc<SimDrivers> {
    Arc::new(SimDrivers {
        device: FakeMarlinConfig {
            firmware: Firmware::ender3_bltouch(),
            ..FakeMarlinConfig::default()
        },
        ..SimDrivers::default()
    })
}

/// After connecting, the bridge detects the printer through the gate's
/// read-only queries and reports it once; the snapshot path sends the same
/// report again, and nothing changed means nothing more is sent.
#[tokio::test(start_paused = true)]
async fn capabilities_reported_after_detection() {
    let drivers = bltouch();
    let h = Harness::ready(drivers.clone()).await;
    h.wait_until("a capabilities report", |h| !reports(h).is_empty())
        .await;
    let r = reports(&h).remove(0);
    assert_eq!(r.firmware, "Marlin 2.0.8.2");
    assert_eq!(r.machine_type.as_deref(), Some("Ender-3"));
    assert_eq!(r.leveling, Some(DetectedLeveling::Mesh));
    assert_eq!(r.mesh_saved, Some(true));
    assert_eq!(r.heated_bed, Some(true));
    assert_eq!(
        r.probe_offset_mm,
        Some(ProbeOffset {
            x: Some(-44.0),
            y: Some(-6.0),
            z: -2.05
        })
    );
    assert_eq!(r.max_feedrate_mm_s.map(|l| l.x), Some(500.0));
    // Marlin never reports its temperature maximums.
    assert_eq!((r.max_nozzle_c, r.max_bed_c), (None, None));

    // What reached the printer: the handshake, then the three queries.
    let device = drivers.device(&h.printer);
    assert_eq!(
        device.executed(),
        ["M110 N0", "M115", "M155 S2", "M115", "M503", "M420 V"]
    );

    // Nothing changed: no second report, whatever else is published.
    h.run_for(Duration::from_secs(30)).await;
    assert_eq!(reports(&h).len(), 1);

    // After every `state.snapshot` (a link reconnect), the same report again.
    let _ = h.core.snapshot().await;
    assert_eq!(reports(&h), vec![r.clone(), r]);
}

/// The machine `M115` names is reported as it stands (G-01): the app and
/// the server match the catalog on it, so the bridge neither trims nor
/// guesses.
#[tokio::test(start_paused = true)]
async fn profile_reports_machine_type_from_m115() {
    let m115 = refab_driver_marlin_usb::fixtures::M115_ENDER3_MARLIN_2
        .replace("MACHINE_TYPE:Ender-3 ", "MACHINE_TYPE:Ender-3 V2 ");
    let drivers = Arc::new(SimDrivers {
        device: FakeMarlinConfig {
            firmware: Firmware::from_m115(&m115).with_settings(
                refab_driver_marlin_usb::fixtures::M503_ENDER3_MARLIN_2,
                None,
            ),
            ..FakeMarlinConfig::default()
        },
        ..SimDrivers::default()
    });
    let h = Harness::ready(drivers).await;
    h.wait_until("a capabilities report", |h| !reports(h).is_empty())
        .await;
    let r = reports(&h).remove(0);
    assert_eq!(r.machine_type.as_deref(), Some("Ender-3 V2"));
    assert_eq!(r.firmware, "Marlin 2.0.8.2");
}

/// A driver without detection still reports what `connect` learned.
#[tokio::test(start_paused = true)]
async fn capabilities_reported_without_detection() {
    let h = Harness::ready(Arc::new(SpyDrivers::default())).await;
    h.wait_until("a capabilities report", |h| !reports(h).is_empty())
        .await;
    let r = reports(&h).remove(0);
    assert_eq!(r.material_slots, 1);
    assert_eq!(r.leveling, None);
    assert_eq!(
        r.build_volume_mm, None,
        "the spy's own default is not reported"
    );
}

/// A reconnect detects again; an emergency stop during detection is not
/// held up by it, and nothing more is asked of the printer.
#[tokio::test(start_paused = true)]
async fn emergency_stop_cuts_detection_short() {
    let drivers = bltouch();
    let mut h = Harness::ready(drivers.clone()).await;
    h.wait_until("a capabilities report", |h| !reports(h).is_empty())
        .await;
    let device = drivers.device(&h.printer);
    // The next M503 keeps the printer busy for a minute.
    device.on(
        Trigger::Containing("M503".into()),
        Fault::Busy(Duration::from_secs(60)),
    );
    device.unplug();
    h.wait_until("printer lost", |h| h.state() != PrinterState::Idle)
        .await;
    device.replug();
    let before = device.executed().len();
    h.wait_until("detection running again", |_| {
        device.executed()[before..].iter().any(|l| l == "M503")
    })
    .await;

    let stop = h.cmd(CommandBody::PrinterEmergencyStop(Empty {}));
    let id = stop.id().clone();
    Harness::accepted(&h.send(stop).await);
    assert_eq!(h.result(&id).await, Outcome::Ok);
    assert!(device.is_halted());
    h.run_for(Duration::from_secs(120)).await;
    assert!(
        !device.executed()[before..].iter().any(|l| l == "M420 V"),
        "detection stopped"
    );
    assert!(matches!(h.state(), PrinterState::Error { .. }));
}
