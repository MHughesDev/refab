//! Capabilities from what OctoPrint reports: its version, the current
//! printer profile and, once known, the printer's firmware (`M115`).

use refab_driver::{BuildVolume, CameraKind, Capabilities, DetectedProfile, Heater, HeaterInfo};
use serde_json::Value;

use crate::api::{Profile, Version};
use crate::config::OctoPrintConfig;

/// The printer's firmware, from its `M115` reply.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FirmwareInfo {
    /// `FIRMWARE_NAME`, e.g. `Marlin 2.1.2.1 (Jun 20 2023 00:00:00)`.
    pub name: String,
    /// `MACHINE_TYPE`, if reported.
    pub machine_type: Option<String>,
}

/// Parses an `M115` reply line (`FIRMWARE_NAME:… MACHINE_TYPE:… …`), with
/// or without OctoPrint's `Recv: ` prefix. `None` if it is not one.
pub fn parse_m115(line: &str) -> Option<FirmwareInfo> {
    let line = line.trim();
    let line = line.strip_prefix("Recv:").map(str::trim).unwrap_or(line);
    let start = line.find("FIRMWARE_NAME:")?;
    let fields = split_fields(&line[start..]);
    let name = fields
        .iter()
        .find(|(k, _)| *k == "FIRMWARE_NAME")
        .map(|(_, v)| v.trim().to_owned())
        .filter(|v| !v.is_empty())?;
    let machine_type = fields
        .iter()
        .find(|(k, _)| *k == "MACHINE_TYPE")
        .map(|(_, v)| v.trim().to_owned())
        .filter(|v| !v.is_empty());
    Some(FirmwareInfo { name, machine_type })
}

/// Splits `KEY:value KEY2:value two …` where a key is upper-case letters,
/// digits and `_` right after a space (or at the start).
fn split_fields(s: &str) -> Vec<(&str, &str)> {
    let bytes = s.as_bytes();
    let mut starts = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if i == 0 || bytes[i - 1] == b' ' {
            let mut j = i;
            while j < bytes.len()
                && (bytes[j].is_ascii_uppercase() || bytes[j].is_ascii_digit() || bytes[j] == b'_')
            {
                j += 1;
            }
            if j > i && j < bytes.len() && bytes[j] == b':' && bytes[i].is_ascii_uppercase() {
                starts.push((i, j));
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    let mut out = Vec::new();
    for (n, &(k0, k1)) in starts.iter().enumerate() {
        let v_end = starts.get(n + 1).map(|&(next, _)| next).unwrap_or(s.len());
        out.push((&s[k0..k1], s[k1 + 1..v_end].trim_end()));
    }
    out
}

/// Splits `FIRMWARE_NAME` into the name and the version: the first word is
/// the name, with the words after it up to the first one holding a digit.
/// `Marlin 2.1.2.1 (Jun 20 2023)` is `Marlin` and `2.1.2.1 (Jun 20 2023)`;
/// `Marlin bugfix-2.1.x` is `Marlin` and `bugfix-2.1.x`.
pub fn split_firmware(full: &str) -> (String, String) {
    let words: Vec<&str> = full.split_whitespace().collect();
    let cut = words
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, w)| w.chars().any(|c| c.is_ascii_digit()))
        .map(|(i, _)| i)
        .unwrap_or(words.len());
    (words[..cut].join(" "), words[cut..].join(" "))
}

/// The firmware from a `FirmwareData` push event's payload.
pub fn firmware_from_event(payload: &Value) -> Option<FirmwareInfo> {
    let data = payload.get("data");
    let name = data
        .and_then(|d| d.get("FIRMWARE_NAME"))
        .or_else(|| payload.get("name"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();
    let machine_type = data
        .and_then(|d| d.get("MACHINE_TYPE"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some(FirmwareInfo { name, machine_type })
}

/// The build volume of a profile, if it gives a positive one. A circular
/// bed's diameter is its width and depth.
pub fn profile_volume(profile: &Profile) -> Option<BuildVolume> {
    let v = profile.volume.as_ref()?;
    let w = v.width?;
    let d = if v.form_factor.as_deref() == Some("circular") {
        w
    } else {
        v.depth?
    };
    let h = v.height?;
    let ok = |x: f64| x.is_finite() && x > 0.0;
    (ok(w) && ok(d) && ok(h)).then_some(BuildVolume {
        x_mm: w as f32,
        y_mm: d as f32,
        z_mm: h as f32,
    })
}

/// Capabilities from OctoPrint's version, the current printer profile and
/// the firmware (if known).
pub fn capabilities(
    version: &Version,
    profile: Option<&Profile>,
    firmware: Option<&FirmwareInfo>,
    config: &OctoPrintConfig,
) -> Capabilities {
    let volume = profile.and_then(profile_volume);
    let extruders = profile
        .and_then(|p| p.extruder.as_ref())
        .and_then(|e| e.count)
        .unwrap_or(1)
        .clamp(1, 8) as u8;
    let shared = profile
        .and_then(|p| p.extruder.as_ref())
        .and_then(|e| e.shared_nozzle)
        .unwrap_or(false);
    let (nozzle_count, material_slots) = if shared && extruders > 1 {
        (1, extruders)
    } else {
        (extruders, 0)
    };
    let heated_bed = profile.and_then(|p| p.heated_bed).unwrap_or(false);
    let heated_chamber = profile.and_then(|p| p.heated_chamber).unwrap_or(false);

    let mut heaters: Vec<HeaterInfo> = (0..nozzle_count)
        .map(|n| HeaterInfo {
            heater: Heater::Nozzle(n),
            max_temp_c: config.max_nozzle_c,
        })
        .collect();
    if heated_bed {
        heaters.push(HeaterInfo {
            heater: Heater::Bed,
            max_temp_c: config.max_bed_c,
        });
    }
    if heated_chamber {
        heaters.push(HeaterInfo {
            heater: Heater::Chamber,
            max_temp_c: config.max_chamber_c,
        });
    }

    let server = version
        .server
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "unknown".into());
    // Before the printer's firmware is known, the firmware is OctoPrint;
    // after, the printer's (its name without the version, which the server
    // compares to spot a different printer at the same address).
    let (firmware_name, firmware_version) = match firmware {
        Some(fw) => {
            let (name, version) = split_firmware(&fw.name);
            let version = if version.is_empty() {
                format!("unknown (OctoPrint {server})")
            } else {
                format!("{version} (OctoPrint {server})")
            };
            (name, version)
        }
        None => ("OctoPrint".to_owned(), server),
    };

    Capabilities {
        firmware_name,
        firmware_version,
        build_volume: volume.unwrap_or(config.default_volume),
        nozzle_count,
        heaters,
        sd_upload: false,
        auto_temp_report: false,
        filament_sensor: false,
        auto_bed_leveling: false,
        camera: CameraKind::None,
        material_slots,
        supports_raw_gcode: false,
        detected: DetectedProfile {
            machine_type: firmware.and_then(|f| f.machine_type.clone()),
            build_volume: volume,
            heated_bed: heated_bed.then_some(true),
            ..DetectedProfile::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Extruder, Profiles, Volume};
    use crate::sim::fixtures;

    #[test]
    fn m115_lines() {
        let fw = parse_m115(
            "Recv: FIRMWARE_NAME:Marlin 2.1.2.1 (Jun 20 2023 00:00:00) SOURCE_CODE_URL:github.com/MarlinFirmware/Marlin PROTOCOL_VERSION:1.0 MACHINE_TYPE:Ender-3 V2 EXTRUDER_COUNT:1 UUID:00000000-0000-4000-8000-000000000000",
        )
        .unwrap();
        assert_eq!(fw.name, "Marlin 2.1.2.1 (Jun 20 2023 00:00:00)");
        assert_eq!(fw.machine_type.as_deref(), Some("Ender-3 V2"));
        let fw = parse_m115("FIRMWARE_NAME:Prusa-Firmware 3.13.0 based on Marlin").unwrap();
        assert_eq!(fw.name, "Prusa-Firmware 3.13.0 based on Marlin");
        assert_eq!(fw.machine_type, None);
        assert_eq!(parse_m115("Recv: ok"), None);
        assert_eq!(parse_m115("Send: M115"), None);
    }

    #[test]
    fn firmware_names_and_versions() {
        let s = |x: &str| {
            let (a, b) = split_firmware(x);
            (a, b)
        };
        assert_eq!(
            s("Marlin 2.1.2.1 (Jun 20 2023 00:00:00)"),
            ("Marlin".into(), "2.1.2.1 (Jun 20 2023 00:00:00)".into())
        );
        assert_eq!(
            s("Marlin bugfix-2.1.x"),
            ("Marlin".into(), "bugfix-2.1.x".into())
        );
        assert_eq!(
            s("Prusa-Firmware 3.13.0 based on Marlin"),
            ("Prusa-Firmware".into(), "3.13.0 based on Marlin".into())
        );
        assert_eq!(s("Klipper"), ("Klipper".into(), String::new()));
    }

    #[test]
    fn firmware_data_event() {
        let v: Value = serde_json::from_str(fixtures::PUSH_EVENT_FIRMWARE_DATA).unwrap();
        let fw = firmware_from_event(&v["event"]["payload"]).unwrap();
        assert_eq!(fw.name, "Marlin 2.1.2.1 (Jun 20 2023 00:00:00)");
        assert_eq!(fw.machine_type.as_deref(), Some("Ender-3"));
    }

    #[test]
    fn capabilities_from_the_ender_profile() {
        let profiles: Profiles = serde_json::from_str(fixtures::PRINTER_PROFILES).unwrap();
        let version: Version = serde_json::from_str(fixtures::VERSION).unwrap();
        let cfg = OctoPrintConfig::default();
        let caps = capabilities(&version, profiles.pick(Some("ender3")), None, &cfg);
        assert_eq!(caps.firmware_name, "OctoPrint");
        assert_eq!(caps.firmware_version, "1.10.2");
        assert_eq!(caps.build_volume.x_mm, 220.0);
        assert_eq!(caps.build_volume.z_mm, 250.0);
        assert_eq!(caps.nozzle_count, 1);
        assert_eq!(caps.max_temp(Heater::Nozzle(0)), Some(260.0));
        assert_eq!(caps.max_temp(Heater::Bed), Some(110.0));
        assert_eq!(caps.max_temp(Heater::Chamber), None);
        assert_eq!(caps.detected.heated_bed, Some(true));
        assert_eq!(caps.detected.build_volume, Some(caps.build_volume));
        assert!(!caps.supports_raw_gcode);
    }

    #[test]
    fn circular_shared_nozzle_and_missing_profile() {
        let p = Profile {
            volume: Some(Volume {
                form_factor: Some("circular".into()),
                width: Some(180.0),
                depth: None,
                height: Some(300.0),
            }),
            extruder: Some(Extruder {
                count: Some(4),
                shared_nozzle: Some(true),
            }),
            heated_bed: Some(false),
            ..Profile::default()
        };
        let cfg = OctoPrintConfig::default();
        let caps = capabilities(&Version::default(), Some(&p), None, &cfg);
        assert_eq!(caps.build_volume.y_mm, 180.0);
        assert_eq!(caps.nozzle_count, 1);
        assert_eq!(caps.material_slots, 4);
        assert_eq!(caps.max_temp(Heater::Bed), None);
        assert_eq!(
            caps.detected.heated_bed, None,
            "never Some(false) from silence"
        );

        let caps = capabilities(&Version::default(), None, None, &cfg);
        assert_eq!(caps.build_volume, cfg.default_volume);
        assert_eq!(caps.detected.build_volume, None);
        assert_eq!(caps.firmware_version, "unknown");
    }
}
