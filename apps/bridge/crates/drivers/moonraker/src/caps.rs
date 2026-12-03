//! What the printer says about itself: Moonraker's and Klipper's versions,
//! Klipper's configuration (`configfile.settings`), the bed mesh and the
//! host's identity (spec: printer-driver-interface › `moonraker` specifics ›
//! Connect, Detection).

use refab_driver::{
    AxisLimits, BuildVolume, CameraKind, Capabilities, DetectedProfile, Heater, HeaterInfo,
    Leveling, ProbeOffset,
};
use serde_json::Value;

use crate::api::{bool_at, f32_at, str_at};
use crate::config::MoonrakerConfig;

/// `GET /server/info`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ServerInfo {
    pub moonraker_version: String,
    pub klippy_connected: bool,
    pub klippy_state: String,
}

impl ServerInfo {
    pub fn parse(v: &Value) -> Self {
        ServerInfo {
            moonraker_version: str_at(v, "moonraker_version").unwrap_or("").to_owned(),
            klippy_connected: bool_at(v, "klippy_connected").unwrap_or(false),
            klippy_state: str_at(v, "klippy_state").unwrap_or("").to_owned(),
        }
    }
}

/// `GET /printer/info`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PrinterInfo {
    pub state: String,
    pub state_message: String,
    pub software_version: String,
    pub hostname: String,
}

impl PrinterInfo {
    pub fn parse(v: &Value) -> Self {
        PrinterInfo {
            state: str_at(v, "state").unwrap_or("").to_owned(),
            state_message: str_at(v, "state_message").unwrap_or("").to_owned(),
            software_version: str_at(v, "software_version").unwrap_or("").to_owned(),
            hostname: str_at(v, "hostname").unwrap_or("").to_owned(),
        }
    }
}

/// Where each normalized heater lives in Klipper (its object name).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HeaterNames {
    /// `extruder`, `extruder1`, … in nozzle order.
    pub nozzles: Vec<String>,
    pub bed: Option<String>,
    pub chamber: Option<String>,
}

impl HeaterNames {
    /// Klipper's object for `heater`, if the printer has it.
    pub fn name_of(&self, heater: Heater) -> Option<&str> {
        match heater {
            Heater::Nozzle(n) => self.nozzles.get(usize::from(n)).map(String::as_str),
            Heater::Bed => self.bed.as_deref(),
            Heater::Chamber => self.chamber.as_deref(),
        }
    }

    /// The normalized heater for Klipper's object `name`.
    pub fn heater_of(&self, name: &str) -> Option<Heater> {
        if let Some(i) = self.nozzles.iter().position(|n| n == name) {
            return u8::try_from(i).ok().map(Heater::Nozzle);
        }
        if self.bed.as_deref() == Some(name) {
            return Some(Heater::Bed);
        }
        if self.chamber.as_deref() == Some(name) {
            return Some(Heater::Chamber);
        }
        None
    }

    /// Every heater object, for the subscription.
    pub fn objects(&self) -> Vec<String> {
        let mut v = self.nozzles.clone();
        v.extend(self.bed.clone());
        v.extend(self.chamber.clone());
        v
    }
}

/// Klipper's configuration as `configfile.settings` reports it (section
/// names are lower case there).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KlipperConfig {
    pub kinematics: Option<String>,
    pub build_volume: Option<BuildVolume>,
    /// `(object name, max_temp)` per nozzle, in order.
    pub nozzles: Vec<(String, f32)>,
    pub bed_max: Option<f32>,
    pub chamber: Option<(String, f32)>,
    pub probe: Option<ProbeOffset>,
    pub has_bed_mesh: bool,
    pub max_feedrate: Option<AxisLimits>,
    pub max_accel: Option<AxisLimits>,
}

impl KlipperConfig {
    /// Reads the answer to `printer/objects/query?configfile=settings`
    /// (the whole `result`, or `configfile.settings` itself).
    pub fn from_query(result: &Value) -> Option<Self> {
        let settings = result
            .pointer("/status/configfile/settings")
            .or_else(|| result.pointer("/configfile/settings"))
            .unwrap_or(result);
        settings.as_object()?;
        Some(Self::from_settings(settings))
    }

    pub fn from_settings(s: &Value) -> Self {
        let printer = s.get("printer").cloned().unwrap_or_default();
        let kinematics = str_at(&printer, "kinematics").map(str::to_owned);

        // Nozzles: `extruder`, then `extruder1`, `extruder2`, … while present.
        let mut nozzles = Vec::new();
        for i in 0..16u8 {
            let name = if i == 0 {
                "extruder".to_owned()
            } else {
                format!("extruder{i}")
            };
            match s.get(&name).and_then(|e| f32_at(e, "max_temp")) {
                Some(max) if max.is_finite() && max > 0.0 => nozzles.push((name, max)),
                _ => break,
            }
        }
        let bed_max = s
            .get("heater_bed")
            .and_then(|b| f32_at(b, "max_temp"))
            .filter(|m| m.is_finite() && *m > 0.0);
        let chamber = s.as_object().and_then(|m| {
            m.iter().find_map(|(k, v)| {
                let name = k.strip_prefix("heater_generic ")?;
                if !name.to_ascii_lowercase().contains("chamber") {
                    return None;
                }
                let max = f32_at(v, "max_temp").filter(|m| m.is_finite() && *m > 0.0)?;
                Some((k.clone(), max))
            })
        });

        let probe = ["probe", "bltouch", "beacon", "cartographer"]
            .iter()
            .find_map(|p| s.get(*p))
            .and_then(|p| {
                Some(ProbeOffset {
                    x_mm: f32_at(p, "x_offset"),
                    y_mm: f32_at(p, "y_offset"),
                    z_mm: f32_at(p, "z_offset")?,
                })
            });
        let has_bed_mesh = s.get("bed_mesh").is_some();

        let extruder = s.get("extruder").cloned().unwrap_or_default();
        let limits = |xy: &str, z: &str, e: &str| -> Option<AxisLimits> {
            let v = f32_at(&printer, xy)?;
            Some(AxisLimits {
                x: v,
                y: v,
                z: f32_at(&printer, z).unwrap_or(v),
                e: f32_at(&extruder, e),
            })
        };

        KlipperConfig {
            build_volume: build_volume(s, kinematics.as_deref()),
            kinematics,
            nozzles,
            bed_max,
            chamber,
            probe,
            has_bed_mesh,
            max_feedrate: limits(
                "max_velocity",
                "max_z_velocity",
                "max_extrude_only_velocity",
            ),
            max_accel: limits("max_accel", "max_z_accel", "max_extrude_only_accel"),
        }
    }

    pub fn heater_names(&self) -> HeaterNames {
        HeaterNames {
            nozzles: self.nozzles.iter().map(|(n, _)| n.clone()).collect(),
            bed: self.bed_max.map(|_| "heater_bed".to_owned()),
            chamber: self.chamber.as_ref().map(|(n, _)| n.clone()),
        }
    }

    pub fn leveling(&self) -> Leveling {
        if self.has_bed_mesh {
            Leveling::Mesh
        } else if self.probe.is_some() {
            Leveling::Abl
        } else {
            Leveling::None
        }
    }
}

/// The printable volume from the steppers' travel (spec: build volume).
fn build_volume(s: &Value, kinematics: Option<&str>) -> Option<BuildVolume> {
    let travel = |stepper: &str| -> Option<f32> {
        let st = s.get(stepper)?;
        let max = f32_at(st, "position_max")?;
        // A negative position_min is travel past the bed, not printable.
        let min = f32_at(st, "position_min").unwrap_or(0.0).max(0.0);
        let d = max - min;
        (d.is_finite() && d > 0.0).then_some(d)
    };
    match kinematics {
        Some("delta" | "rotary_delta") => {
            let printer = s.get("printer")?;
            let radius =
                f32_at(printer, "print_radius").or_else(|| f32_at(printer, "delta_radius"))?;
            let height = s
                .get("stepper_a")
                .and_then(|a| f32_at(a, "position_endstop"))?;
            (radius > 0.0 && height > 0.0).then_some(BuildVolume {
                x_mm: 2.0 * radius,
                y_mm: 2.0 * radius,
                z_mm: height,
            })
        }
        _ => Some(BuildVolume {
            x_mm: travel("stepper_x")?,
            y_mm: travel("stepper_y")?,
            z_mm: travel("stepper_z")?,
        }),
    }
}

/// The capabilities from what `connect` read. `config` is `None` when
/// Klipper's configuration could not be read; then the driver's defaults
/// apply and `detected` stays empty.
pub fn capabilities(
    printer: Option<&PrinterInfo>,
    config: Option<&KlipperConfig>,
    objects: &[String],
    cfg: &MoonrakerConfig,
) -> Capabilities {
    let has_sensor = objects.iter().any(|o| is_filament_sensor(o));
    let mut caps = Capabilities {
        firmware_name: "Klipper".into(),
        firmware_version: printer
            .map(|p| p.software_version.clone())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "unknown".into()),
        build_volume: cfg.default_build_volume,
        nozzle_count: 1,
        heaters: vec![
            HeaterInfo {
                heater: Heater::Nozzle(0),
                max_temp_c: cfg.default_nozzle_max_c,
            },
            HeaterInfo {
                heater: Heater::Bed,
                max_temp_c: cfg.default_bed_max_c,
            },
        ],
        sd_upload: true,
        auto_temp_report: true,
        filament_sensor: has_sensor,
        auto_bed_leveling: false,
        camera: CameraKind::None,
        material_slots: 0,
        supports_raw_gcode: cfg.supports_raw_gcode,
        detected: DetectedProfile::default(),
    };
    let Some(k) = config else {
        return caps;
    };
    if let Some(v) = k.build_volume {
        caps.build_volume = v;
        caps.detected.build_volume = Some(v);
    }
    if !k.nozzles.is_empty() {
        let mut heaters: Vec<HeaterInfo> = k
            .nozzles
            .iter()
            .enumerate()
            .map(|(i, (_, max))| HeaterInfo {
                heater: Heater::Nozzle(u8::try_from(i).unwrap_or(u8::MAX)),
                max_temp_c: *max,
            })
            .collect();
        if let Some(max) = k.bed_max {
            heaters.push(HeaterInfo {
                heater: Heater::Bed,
                max_temp_c: max,
            });
        }
        if let Some((_, max)) = &k.chamber {
            heaters.push(HeaterInfo {
                heater: Heater::Chamber,
                max_temp_c: *max,
            });
        }
        caps.nozzle_count = u8::try_from(k.nozzles.len()).unwrap_or(u8::MAX);
        caps.heaters = heaters;
        caps.detected.max_nozzle_c = k.nozzles.first().map(|(_, m)| *m);
        caps.detected.max_bed_c = k.bed_max;
        if k.bed_max.is_some() {
            caps.detected.heated_bed = Some(true);
        }
    }
    caps.auto_bed_leveling = k.has_bed_mesh || k.probe.is_some();
    caps
}

/// Adds what `detect` read from the configuration and the bed mesh.
pub fn apply_detection(
    detected: &mut DetectedProfile,
    config: Option<&KlipperConfig>,
    bed_mesh: Option<&Value>,
) {
    if let Some(k) = config {
        detected.leveling = Some(k.leveling());
        detected.probe_offset = k.probe;
        detected.max_feedrate_mm_s = k.max_feedrate;
        detected.max_accel_mm_s2 = k.max_accel;
        if detected.build_volume.is_none() {
            detected.build_volume = k.build_volume;
        }
        if detected.max_nozzle_c.is_none() {
            detected.max_nozzle_c = k.nozzles.first().map(|(_, m)| *m);
        }
        if detected.max_bed_c.is_none() {
            detected.max_bed_c = k.bed_max;
        }
        if k.bed_max.is_some() {
            detected.heated_bed = Some(true);
        }
    }
    if let Some(mesh) = bed_mesh {
        let mesh = mesh.pointer("/status/bed_mesh").unwrap_or(mesh);
        if let Some(profiles) = mesh.get("profiles").and_then(Value::as_object) {
            detected.mesh_saved = Some(!profiles.is_empty());
        }
    }
}

/// `filament_switch_sensor <name>` or `filament_motion_sensor <name>`.
pub fn is_filament_sensor(object: &str) -> bool {
    object.starts_with("filament_switch_sensor ") || object.starts_with("filament_motion_sensor ")
}

/// A stable identity for the printer's host, from `machine.system_info`
/// (spec: Detection), so a printer whose address changed is recognised.
pub fn identity_from_system_info(result: &Value) -> Option<String> {
    let info = result.get("system_info").unwrap_or(result);
    if let Some(serial) = info
        .pointer("/cpu_info/serial_number")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().any(|c| c != '0'))
    {
        return Some(format!("cpu:{}", serial.to_ascii_lowercase()));
    }
    let net = info.get("network")?.as_object()?;
    let mut names: Vec<&String> = net.keys().filter(|k| k.as_str() != "lo").collect();
    names.sort();
    names.into_iter().find_map(|name| {
        let mac = net.get(name)?.get("mac_address")?.as_str()?.trim();
        let real = !mac.is_empty() && mac.chars().any(|c| c.is_ascii_hexdigit() && c != '0');
        real.then(|| format!("mac:{}", mac.to_ascii_lowercase()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;
    use serde_json::json;

    fn result(text: &str) -> Value {
        serde_json::from_str::<Value>(text).unwrap()["result"].clone()
    }

    #[test]
    fn delta_build_volume_from_print_radius() {
        let k = KlipperConfig::from_settings(&json!({
            "printer": {"kinematics": "delta", "print_radius": 100.0, "delta_radius": 130.0, "max_velocity": 300.0, "max_accel": 3000.0},
            "stepper_a": {"position_endstop": 297.0},
            "extruder": {"max_temp": 245.0}
        }));
        assert_eq!(
            k.build_volume,
            Some(BuildVolume {
                x_mm: 200.0,
                y_mm: 200.0,
                z_mm: 297.0
            })
        );
        assert_eq!(k.heater_names().bed, None);
        let caps = capabilities(None, Some(&k), &[], &MoonrakerConfig::default());
        assert_eq!(caps.max_temp(Heater::Bed), None);
        assert_eq!(
            caps.detected.heated_bed, None,
            "never Some(false) from silence"
        );
    }

    #[test]
    fn unreadable_config_gives_defaults_and_nothing_detected() {
        let caps = capabilities(None, None, &[], &MoonrakerConfig::default());
        assert_eq!(caps.firmware_name, "Klipper");
        assert_eq!(caps.detected, DetectedProfile::default());
        assert_eq!(caps.max_temp(Heater::Nozzle(0)), Some(250.0));
    }

    #[test]
    fn identity_prefers_cpu_serial_then_mac() {
        let info = result(fixtures::SYSTEM_INFO);
        assert_eq!(
            identity_from_system_info(&info).as_deref(),
            Some("cpu:10000000a1b2c3d4")
        );
        let no_serial = json!({"system_info": {"cpu_info": {"serial_number": "0000000000000000"},
            "network": {"wlan0": {"mac_address": "DC:A6:32:11:22:33"}, "eth0": {"mac_address": "dc:a6:32:44:55:66"}, "lo": {"mac_address": "00:00:00:00:00:00"}}}});
        assert_eq!(
            identity_from_system_info(&no_serial).as_deref(),
            Some("mac:dc:a6:32:44:55:66"),
            "first interface by name"
        );
        assert_eq!(identity_from_system_info(&json!({"system_info": {}})), None);
    }

    #[test]
    fn ender3_config_without_probe() {
        let k = KlipperConfig::from_query(&result(fixtures::CONFIGFILE_ENDER3)).unwrap();
        assert_eq!(
            k.build_volume,
            Some(BuildVolume {
                x_mm: 235.0,
                y_mm: 235.0,
                z_mm: 250.0
            })
        );
        assert_eq!(k.leveling(), Leveling::None);
        assert_eq!(k.probe, None);
        assert_eq!(k.chamber, None);
    }
}
