//! The `printer.capabilities` report (ADR-0033; spec
//! `bridge-hub-protocol.md`, "Printer capabilities"): what the printer
//! reported about itself, from the driver's [`Capabilities`].
//!
//! Only what the printer reported goes in: the driver's defaults for what
//! the printer is silent about (Marlin's build volume and temperature
//! maximums) never do, so the server never takes a driver default for a
//! fact about the printer.

use refab_driver::{CameraKind, Capabilities, Leveling};
use refab_protocol::events::{
    AxisLimits, CapabilitiesReport, DetectedLeveling, ProbeOffset, XyzMm,
};

/// A driver number as a report number, to 3 decimals (so an `f32` such as
/// 0.4 is sent as 0.4, not 0.4000000059604645). `None` if not finite.
fn mm(v: f32) -> Option<f64> {
    v.is_finite()
        .then(|| (f64::from(v) * 1000.0).round() / 1000.0)
}

fn celsius(v: Option<f32>) -> Option<u16> {
    let v = v.filter(|v| v.is_finite() && *v >= 0.0 && *v <= f32::from(u16::MAX))?;
    Some(v.round() as u16)
}

fn limits(l: &refab_driver::AxisLimits) -> Option<AxisLimits> {
    Some(AxisLimits {
        x: mm(l.x)?,
        y: mm(l.y)?,
        z: mm(l.z)?,
        e: l.e.and_then(mm),
    })
}

/// The report for a printer with these capabilities.
pub(crate) fn report(caps: &Capabilities) -> CapabilitiesReport {
    let d = &caps.detected;
    let firmware = match (caps.firmware_name.trim(), caps.firmware_version.trim()) {
        ("", "") => "unknown".to_owned(),
        (name, "") => name.to_owned(),
        ("", version) => version.to_owned(),
        (name, version) => format!("{name} {version}"),
    };
    CapabilitiesReport {
        firmware,
        firmware_version: Some(caps.firmware_version.trim())
            .filter(|v| !v.is_empty())
            .map(str::to_owned),
        machine_type: d.machine_type.clone().filter(|m| !m.trim().is_empty()),
        build_volume_mm: d.build_volume.and_then(|v| {
            Some(XyzMm {
                x: mm(v.x_mm)?,
                y: mm(v.y_mm)?,
                z: mm(v.z_mm)?,
            })
        }),
        max_nozzle_c: celsius(d.max_nozzle_c),
        max_bed_c: celsius(d.max_bed_c),
        sd_upload: caps.sd_upload,
        auto_temp_report: caps.auto_temp_report,
        filament_sensor: caps.filament_sensor,
        abl: caps.auto_bed_leveling,
        camera: caps.camera != CameraKind::None,
        material_slots: caps.material_slots.max(1),
        leveling: d.leveling.map(|l| match l {
            Leveling::None => DetectedLeveling::None,
            Leveling::Abl => DetectedLeveling::Abl,
            Leveling::Mesh => DetectedLeveling::Mesh,
        }),
        mesh_saved: d.mesh_saved,
        heated_bed: d.heated_bed.filter(|h| *h),
        probe_offset_mm: d.probe_offset.and_then(|p| {
            Some(ProbeOffset {
                x: p.x_mm.and_then(mm),
                y: p.y_mm.and_then(mm),
                z: mm(p.z_mm)?,
            })
        }),
        max_feedrate_mm_s: d.max_feedrate_mm_s.as_ref().and_then(limits),
        max_accel_mm_s2: d.max_accel_mm_s2.as_ref().and_then(limits),
    }
}

#[cfg(test)]
mod tests {
    use refab_driver::{BuildVolume, DetectedProfile, HeaterInfo};
    use refab_driver_marlin_usb::MarlinConfig;
    use refab_driver_marlin_usb::caps::M115Report;
    use refab_driver_marlin_usb::fixtures;

    use super::*;

    /// The driver's defaults for what the printer does not report never
    /// reach the report; what it reports does, rounded.
    #[test]
    fn report_carries_only_what_the_printer_reported() {
        // Marlin 1.1.x: no geometry report. The driver drives with its
        // default build volume and temperature maximums, but reports none.
        let caps = M115Report::parse(fixtures::M115_ENDER3_MARLIN_1_1.lines())
            .unwrap()
            .capabilities(&MarlinConfig::default());
        assert!(!caps.heaters.is_empty());
        let r = report(&caps);
        assert_eq!(r.firmware, "Marlin 1.1.6");
        assert_eq!(r.firmware_version.as_deref(), Some("1.1.6"));
        assert_eq!(r.machine_type.as_deref(), Some("Ender-3"));
        assert_eq!(r.build_volume_mm, None);
        assert_eq!((r.max_nozzle_c, r.max_bed_c), (None, None));
        assert_eq!(r.leveling, Some(DetectedLeveling::None));
        assert_eq!(r.material_slots, 1);
        assert!(r.auto_temp_report);

        let caps = Capabilities {
            firmware_name: "Marlin".into(),
            firmware_version: "2.0.8.2".into(),
            build_volume: BuildVolume {
                x_mm: 1.0,
                y_mm: 1.0,
                z_mm: 1.0,
            },
            nozzle_count: 1,
            heaters: vec![HeaterInfo {
                heater: refab_driver::Heater::Nozzle(0),
                max_temp_c: 999.0,
            }],
            sd_upload: false,
            auto_temp_report: true,
            filament_sensor: false,
            auto_bed_leveling: true,
            camera: CameraKind::None,
            material_slots: 0,
            supports_raw_gcode: true,
            detected: DetectedProfile {
                machine_type: Some("Ender-3".into()),
                build_volume: Some(BuildVolume {
                    x_mm: 220.0,
                    y_mm: 220.0,
                    z_mm: 250.0,
                }),
                max_nozzle_c: Some(260.4),
                max_bed_c: Some(f32::NAN),
                leveling: Some(Leveling::Mesh),
                mesh_saved: Some(true),
                heated_bed: Some(false),
                probe_offset: Some(refab_driver::ProbeOffset {
                    x_mm: Some(-44.0),
                    y_mm: None,
                    z_mm: -2.05,
                }),
                max_feedrate_mm_s: Some(refab_driver::AxisLimits {
                    x: 500.0,
                    y: 500.0,
                    z: 5.0,
                    e: Some(25.0),
                }),
                max_accel_mm_s2: Some(refab_driver::AxisLimits {
                    x: f32::INFINITY,
                    y: 500.0,
                    z: 100.0,
                    e: None,
                }),
            },
        };
        let r = report(&caps);
        assert_eq!(
            r.build_volume_mm,
            Some(XyzMm {
                x: 220.0,
                y: 220.0,
                z: 250.0
            })
        );
        assert_eq!(r.max_nozzle_c, Some(260));
        assert_eq!(r.max_bed_c, None);
        // Never "no heated bed" from the driver: unknown instead.
        assert_eq!(r.heated_bed, None);
        assert_eq!(
            r.probe_offset_mm,
            Some(ProbeOffset {
                x: Some(-44.0),
                y: None,
                z: -2.05
            })
        );
        assert_eq!(r.max_feedrate_mm_s.unwrap().e, Some(25.0));
        assert_eq!(r.max_accel_mm_s2, None);
        assert_eq!(r.material_slots, 1);
        assert!(r.abl);
    }
}
