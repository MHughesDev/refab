//! The printer profile (ADR-0033; spec `printers-api.md`, "Printer
//! profile"): the detected settings a `printer.capabilities` report writes,
//! and the effective profile, which takes each value from the person
//! (`machine.*`), then the printer (`capabilities.*`), then the catalog
//! profile the person picked (`machine.catalog_profile`).
//!
//! Pure, like the rest of the crate. The profile is read-only: nothing here
//! writes a `machine.*` field, and the effective temperature caps are the
//! view's own ([`ResolvedPrinter::nozzle_cap_c`]), never the catalog's.

use refab_protocol::events::{CapabilitiesReport, DetectedLeveling};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::change::Write;
use crate::fields::field;
use crate::layer::{Layer, type_check};
use crate::values::{AxisLimits, BuildVolume, Extruder, Leveling, ProbeOffset};
use crate::views::ResolvedPrinter;

/// Every `capabilities.*` key a report writes, in the order it writes them.
pub const CAPABILITY_KEYS: &[&str] = &[
    "capabilities.firmware",
    "capabilities.firmware_version",
    "capabilities.machine_type",
    "capabilities.build_volume_mm",
    "capabilities.max_nozzle_c",
    "capabilities.max_bed_c",
    "capabilities.sd_upload",
    "capabilities.auto_temp_report",
    "capabilities.filament_sensor",
    "capabilities.abl",
    "capabilities.camera",
    "capabilities.material_slots",
    "capabilities.leveling",
    "capabilities.mesh_saved",
    "capabilities.heated_bed",
    "capabilities.probe_offset_mm",
    "capabilities.max_feedrate_mm_s",
    "capabilities.max_accel_mm_s2",
];

fn json(v: impl Serialize) -> Value {
    serde_json::to_value(v).expect("a capability value serializes")
}

fn limits(l: &refab_protocol::events::AxisLimits) -> Value {
    json(AxisLimits {
        x: l.x,
        y: l.y,
        z: l.z,
        e: l.e,
    })
}

/// The value a report gives each capability key; `None` when the printer
/// did not report it.
fn reported(report: &CapabilitiesReport, key: &str) -> Option<Value> {
    let r = report;
    match key {
        "capabilities.firmware" => Some(json(&r.firmware)),
        "capabilities.firmware_version" => r.firmware_version.as_ref().map(json),
        "capabilities.machine_type" => r.machine_type.as_ref().map(json),
        "capabilities.build_volume_mm" => r.build_volume_mm.map(|v| {
            json(BuildVolume {
                x: v.x,
                y: v.y,
                z: v.z,
            })
        }),
        "capabilities.max_nozzle_c" => r.max_nozzle_c.map(json),
        "capabilities.max_bed_c" => r.max_bed_c.map(json),
        "capabilities.sd_upload" => Some(json(r.sd_upload)),
        "capabilities.auto_temp_report" => Some(json(r.auto_temp_report)),
        "capabilities.filament_sensor" => Some(json(r.filament_sensor)),
        "capabilities.abl" => Some(json(r.abl)),
        "capabilities.camera" => Some(json(r.camera)),
        "capabilities.material_slots" => Some(json(r.material_slots)),
        "capabilities.leveling" => r.leveling.map(|l| {
            json(match l {
                DetectedLeveling::None => Leveling::None,
                DetectedLeveling::Abl => Leveling::Abl,
                DetectedLeveling::Mesh => Leveling::Mesh,
            })
        }),
        "capabilities.mesh_saved" => r.mesh_saved.map(json),
        "capabilities.heated_bed" => r.heated_bed.map(json),
        "capabilities.probe_offset_mm" => r.probe_offset_mm.map(|o| {
            json(ProbeOffset {
                x: o.x,
                y: o.y,
                z: o.z,
            })
        }),
        "capabilities.max_feedrate_mm_s" => r.max_feedrate_mm_s.as_ref().map(limits),
        "capabilities.max_accel_mm_s2" => r.max_accel_mm_s2.as_ref().map(limits),
        _ => None,
    }
}

/// The writes that make a printer layer hold exactly what `report` says
/// (to apply as [`crate::Actor::Detection`]). A value outside its field's
/// type or range is left out, as if not reported; a key the printer no
/// longer reports is unset. Only keys whose stored value changes are
/// written, so a report that changes nothing gives no writes.
pub fn capability_writes(layer: &Layer, report: &CapabilitiesReport) -> Vec<Write> {
    CAPABILITY_KEYS
        .iter()
        .filter_map(|&key| {
            let spec = field(key).expect("a capability key is a field");
            let want = reported(report, key).filter(|v| type_check(spec, v).is_ok());
            match (want, layer.get(key)) {
                (Some(v), Some(old)) if *old == v => None,
                (Some(v), _) => Some(Write {
                    key: key.to_owned(),
                    value: Some(v),
                }),
                (None, Some(_)) => Some(Write::unset(key)),
                (None, None) => None,
            }
        })
        .collect()
}

// ---------------------------------------------------------------- effective

/// Where an effective value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// The person (`machine.*`).
    Person,
    /// The printer's report (`capabilities.*`).
    Detected,
    /// The catalog profile the person picked.
    Catalog,
}

/// One effective value with its source; both `null` when no source knows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Sourced<T> {
    /// The value.
    pub value: Option<T>,
    /// Where it came from.
    pub source: Option<Source>,
}

impl<T> Sourced<T> {
    /// The first known of the person's, the printer's and the catalog's.
    fn first(person: Option<T>, detected: Option<T>, catalog: Option<T>) -> Self {
        let (value, source) = match (person, detected, catalog) {
            (Some(v), _, _) => (Some(v), Some(Source::Person)),
            (None, Some(v), _) => (Some(v), Some(Source::Detected)),
            (None, None, Some(v)) => (Some(v), Some(Source::Catalog)),
            (None, None, None) => (None, None),
        };
        Sourced { value, source }
    }
}

/// Every value of the effective profile (spec table, "Printer profile").
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProfileValues {
    /// Build volume, mm.
    pub build_volume_mm: Sourced<BuildVolume>,
    /// Nozzle diameter, mm.
    pub nozzle_diameter_mm: Sourced<f64>,
    /// Nozzle material.
    pub nozzle_material: Sourced<String>,
    /// Extruder type.
    pub extruder: Sourced<Extruder>,
    /// Bed levelling.
    pub leveling: Sourced<Leveling>,
    /// A levelling mesh is stored (the printer only).
    pub mesh_saved: Sourced<bool>,
    /// Has a heated bed.
    pub heated_bed: Sourced<bool>,
    /// The probe's offset from the nozzle, mm (the printer only).
    pub probe_offset_mm: Sourced<ProbeOffset>,
    /// The printer's hottest nozzle temperature, °C.
    pub max_nozzle_c: Sourced<u16>,
    /// The printer's hottest bed temperature, °C.
    pub max_bed_c: Sourced<u16>,
    /// Max speed, mm/s.
    pub max_speed_mm_s: Sourced<u32>,
    /// Max acceleration, mm/s².
    pub max_accel_mm_s2: Sourced<u32>,
    /// Firmware (the printer only).
    pub firmware: Sourced<String>,
    /// The machine the firmware names (Marlin's `M115` `MACHINE_TYPE`,
    /// `Ender-3`; the printer only). The app matches the catalog on it.
    pub machine_type: Sourced<String>,
}

/// The catalog profile the person picked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CatalogRef {
    /// The catalog's ID.
    pub id: String,
    /// Its name.
    pub name: String,
}

/// The temperature caps the policy and the bridge enforce, °C; `null` where
/// unknown (then heating is refused).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TemperatureCaps {
    /// Nozzle.
    pub nozzle_c: Option<u16>,
    /// Bed.
    pub bed_c: Option<u16>,
}

/// A printer's effective profile, without its ID (the server adds it).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct EffectiveProfile {
    /// The catalog profile the person picked, if any.
    pub catalog_profile: Option<CatalogRef>,
    /// Each value with its source.
    pub values: ProfileValues,
    /// The caps in force. Never from the catalog.
    pub temperature_caps: TemperatureCaps,
}

/// The lower of the X and Y limits, rounded down: what a printer's speed or
/// acceleration limit is for slicing. `None` if not a positive number.
fn xy_floor(l: &Option<AxisLimits>) -> Option<u32> {
    let l = l.as_ref()?;
    let v = l.x.min(l.y).floor();
    (v >= 1.0 && v <= f64::from(u32::MAX)).then_some(v as u32)
}

impl ResolvedPrinter {
    /// The effective profile: each value from the person, then the printer,
    /// then the catalog, with its source.
    pub fn effective_profile(&self) -> EffectiveProfile {
        let m = &self.machine;
        let d = &self.capabilities;
        let c = m.catalog_profile.as_ref();
        let values = ProfileValues {
            build_volume_mm: Sourced::first(
                m.build_volume_mm,
                d.build_volume_mm,
                c.and_then(|c| c.build_volume_mm),
            ),
            nozzle_diameter_mm: Sourced::first(
                m.nozzle_diameter_mm,
                None,
                c.and_then(|c| c.nozzle_diameter_mm),
            ),
            nozzle_material: Sourced::first(
                m.nozzle_material.clone(),
                None,
                c.and_then(|c| c.nozzle_material.clone()),
            ),
            extruder: Sourced::first(m.extruder, None, c.and_then(|c| c.extruder)),
            leveling: Sourced::first(m.leveling, d.leveling, c.and_then(|c| c.leveling)),
            mesh_saved: Sourced::first(None, d.mesh_saved, None),
            heated_bed: Sourced::first(m.heated_bed, d.heated_bed, c.and_then(|c| c.heated_bed)),
            probe_offset_mm: Sourced::first(None, d.probe_offset_mm, None),
            max_nozzle_c: Sourced::first(
                m.max_nozzle_c,
                d.max_nozzle_c,
                c.and_then(|c| c.max_nozzle_c),
            ),
            max_bed_c: Sourced::first(m.max_bed_c, d.max_bed_c, c.and_then(|c| c.max_bed_c)),
            max_speed_mm_s: Sourced::first(
                m.max_speed_mm_s.map(u32::from),
                xy_floor(&d.max_feedrate_mm_s),
                c.and_then(|c| c.max_speed_mm_s).map(u32::from),
            ),
            max_accel_mm_s2: Sourced::first(
                m.max_accel_mm_s2,
                xy_floor(&d.max_accel_mm_s2),
                c.and_then(|c| c.max_accel_mm_s2),
            ),
            firmware: Sourced::first(None, d.firmware.clone(), None),
            machine_type: Sourced::first(None, d.machine_type.clone(), None),
        };
        EffectiveProfile {
            catalog_profile: c.map(|c| CatalogRef {
                id: c.id.clone(),
                name: c.name.clone(),
            }),
            values,
            temperature_caps: TemperatureCaps {
                nozzle_c: self.nozzle_cap_c(),
                bed_c: self.bed_cap_c(),
            },
        }
    }
}
