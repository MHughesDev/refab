//! `M115` capability detection (architecture part `marlin-caps`).
//!
//! Marlin answers `M115` with one line of `KEY:value` fields
//! (`FIRMWARE_NAME:Marlin 2.0.9.3 (…) SOURCE_CODE_URL:… PROTOCOL_VERSION:1.0
//! MACHINE_TYPE:Ender-3 EXTRUDER_COUNT:1 UUID:…`), then, when built with the
//! extended capabilities report, one `Cap:<NAME>:<0|1>` line per feature, and
//! with the geometry report an `area:{…}` line with the build volume, then
//! `ok`. The format is described in the Marlin documentation for `M115`; the
//! parser here is written from that description.
//!
//! The firmware does not report its temperature limits, and most builds do
//! not report the build volume, so those come from the printer's settings
//! ([`crate::MarlinConfig`]), with stock Ender 3 values as defaults.

use std::collections::BTreeMap;

use refab_driver::{BuildVolume, CameraKind, Capabilities, Heater, HeaterInfo};

use crate::MarlinConfig;

/// Everything the driver reads from an `M115` reply.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct M115Report {
    /// `FIRMWARE_NAME` split into name and version: `Marlin` and `2.0.9.3`.
    pub firmware_name: String,
    pub firmware_version: String,
    /// The whole `FIRMWARE_NAME` value, including any build date.
    pub firmware_full: String,
    pub protocol_version: Option<String>,
    pub machine_type: Option<String>,
    pub extruder_count: Option<u8>,
    /// `Cap:<NAME>:<value>` lines.
    pub caps: BTreeMap<String, bool>,
    /// The `area:{full:{min:…,max:…}}` geometry report, if present.
    pub build_volume: Option<BuildVolume>,
}

impl M115Report {
    /// Parses the lines of an `M115` reply (the `ok` and anything that is not
    /// part of the report are ignored). `None` without a `FIRMWARE_NAME`.
    pub fn parse<'a>(lines: impl IntoIterator<Item = &'a str>) -> Option<M115Report> {
        let mut report = M115Report::default();
        let mut found = false;
        for raw in lines {
            let line = raw.trim();
            if let Some(cap) = line.strip_prefix("Cap:") {
                if let Some((name, value)) = cap.rsplit_once(':') {
                    report
                        .caps
                        .insert(name.trim().to_owned(), value.trim() == "1");
                }
            } else if let Some(pos) = line.find("FIRMWARE_NAME:") {
                found = true;
                report.read_info_line(&line[pos..]);
            } else if line.starts_with("area:") {
                report.build_volume = parse_area(line);
            }
        }
        found.then_some(report)
    }

    fn read_info_line(&mut self, line: &str) {
        let fields = info_fields(line);
        let get = |k: &str| fields.get(k).map(|v| v.trim().to_owned());
        if let Some(full) = get("FIRMWARE_NAME") {
            let mut words = full.split_whitespace();
            self.firmware_name = words.next().unwrap_or("").to_owned();
            self.firmware_version = words
                .next()
                .filter(|w| !w.starts_with('('))
                .unwrap_or("")
                .to_owned();
            self.firmware_full = full;
        }
        self.protocol_version = get("PROTOCOL_VERSION");
        self.machine_type = get("MACHINE_TYPE");
        self.extruder_count = get("EXTRUDER_COUNT").and_then(|v| v.parse().ok());
    }

    /// The value of `Cap:<name>`, `false` if the firmware did not report it.
    pub fn cap(&self, name: &str) -> bool {
        self.caps.get(name).copied().unwrap_or(false)
    }

    /// `Cap:AUTOREPORT_TEMP:1`: the firmware can report temperatures on its
    /// own (`M155`).
    pub fn auto_temp_report(&self) -> bool {
        self.cap("AUTOREPORT_TEMP")
    }

    /// `Cap:EMERGENCY_PARSER:1`: `M112` is acted on as it arrives, ahead of
    /// the printer's own command queue. Without it, `M112` waits for room in
    /// that queue (a few lines) before it stops the printer.
    pub fn emergency_parser(&self) -> bool {
        self.cap("EMERGENCY_PARSER")
    }

    /// `Cap:HOST_ACTION_COMMANDS:1`: the printer sends `//action:` lines.
    pub fn host_action_commands(&self) -> bool {
        self.cap("HOST_ACTION_COMMANDS")
    }

    /// The normalized capabilities, with what `M115` does not report taken
    /// from `config`.
    pub fn capabilities(&self, config: &MarlinConfig) -> Capabilities {
        let nozzle_count = self.extruder_count.unwrap_or(1).max(1);
        let mut heaters: Vec<HeaterInfo> = (0..nozzle_count)
            .map(|n| HeaterInfo {
                heater: Heater::Nozzle(n),
                max_temp_c: config.nozzle_max_temp_c,
            })
            .collect();
        if let Some(max) = config.bed_max_temp_c {
            heaters.push(HeaterInfo {
                heater: Heater::Bed,
                max_temp_c: max,
            });
        }
        if let Some(max) = config.chamber_max_temp_c {
            heaters.push(HeaterInfo {
                heater: Heater::Chamber,
                max_temp_c: max,
            });
        }
        Capabilities {
            firmware_name: self.firmware_name.clone(),
            firmware_version: self.firmware_version.clone(),
            build_volume: self.build_volume.unwrap_or(config.build_volume),
            nozzle_count,
            heaters,
            // Upload to the SD card (Marlin binary file transfer) is not
            // implemented yet (architecture part `marlin-bft`): jobs stream.
            sd_upload: false,
            auto_temp_report: self.auto_temp_report(),
            filament_sensor: self.cap("RUNOUT"),
            auto_bed_leveling: self.cap("AUTOLEVEL"),
            camera: CameraKind::None,
            material_slots: 0,
            supports_raw_gcode: config.supports_raw_gcode,
            detected: crate::detect::from_m115(self),
        }
    }
}

/// Splits `KEY:value KEY:value …` where each key is upper case letters,
/// digits and `_`, and a value runs until the next key.
fn info_fields(line: &str) -> BTreeMap<String, String> {
    let mut fields = BTreeMap::new();
    let mut starts: Vec<(usize, usize)> = Vec::new(); // (key start, value start)
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let at_word_start = i == 0 || bytes[i - 1] == b' ';
        if at_word_start {
            let mut j = i;
            while j < bytes.len()
                && (bytes[j].is_ascii_uppercase() || bytes[j].is_ascii_digit() || bytes[j] == b'_')
            {
                j += 1;
            }
            if j > i + 1 && j < bytes.len() && bytes[j] == b':' && bytes[i].is_ascii_uppercase() {
                starts.push((i, j + 1));
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    for (k, &(key_start, value_start)) in starts.iter().enumerate() {
        let value_end = starts.get(k + 1).map_or(line.len(), |next| next.0);
        let key = &line[key_start..value_start - 1];
        fields.insert(
            key.to_owned(),
            line[value_start..value_end].trim().to_owned(),
        );
    }
    fields
}

/// Reads `max:{x:…,y:…,z:…}` from the `full` area of a geometry report, less
/// its `min` (so a bed with negative minimums still gives its size).
fn parse_area(line: &str) -> Option<BuildVolume> {
    let full = &line[line.find("full:")?..];
    let min = xyz(&full[full.find("min:")?..])?;
    let max = xyz(&full[full.find("max:")?..])?;
    let v = BuildVolume {
        x_mm: max[0] - min[0],
        y_mm: max[1] - min[1],
        z_mm: max[2] - min[2],
    };
    [v.x_mm, v.y_mm, v.z_mm]
        .iter()
        .all(|d| d.is_finite() && *d > 0.0)
        .then_some(v)
}

fn xyz(s: &str) -> Option<[f32; 3]> {
    let body = &s[s.find('{')? + 1..s.find('}')?];
    let mut out = [f32::NAN; 3];
    for part in body.split(',') {
        let (k, v) = part.split_once(':')?;
        let idx = match k.trim() {
            "x" => 0,
            "y" => 1,
            "z" => 2,
            _ => continue,
        };
        out[idx] = v.trim().parse().ok()?;
    }
    out.iter().all(|v| v.is_finite()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    #[test]
    fn m115_parses_capabilities() {
        let config = MarlinConfig::default();

        // Stock Ender 3, Marlin 1.1.x.
        let r = M115Report::parse(fixtures::M115_ENDER3_MARLIN_1_1.lines()).unwrap();
        assert_eq!(r.firmware_name, "Marlin");
        assert_eq!(r.firmware_version, "1.1.6");
        assert_eq!(r.machine_type.as_deref(), Some("Ender-3"));
        assert_eq!(r.protocol_version.as_deref(), Some("1.0"));
        assert_eq!(r.extruder_count, Some(1));
        assert!(r.auto_temp_report());
        assert!(!r.emergency_parser());
        assert!(!r.host_action_commands());
        assert_eq!(r.build_volume, None);
        let caps = r.capabilities(&config);
        assert_eq!(caps.firmware_name, "Marlin");
        assert_eq!(caps.nozzle_count, 1);
        assert_eq!(caps.build_volume, config.build_volume);
        assert_eq!(caps.max_temp(Heater::Nozzle(0)), Some(260.0));
        assert_eq!(caps.max_temp(Heater::Bed), Some(110.0));
        assert_eq!(caps.max_temp(Heater::Chamber), None);
        assert!(caps.auto_temp_report);
        assert!(!caps.auto_bed_leveling);
        assert!(!caps.filament_sensor);
        assert!(!caps.sd_upload);
        assert_eq!(caps.camera, CameraKind::None);

        // Stock Ender 3 (V2 board era), Marlin 2.x, with the geometry report.
        let r = M115Report::parse(fixtures::M115_ENDER3_MARLIN_2.lines()).unwrap();
        assert_eq!(r.firmware_name, "Marlin");
        assert_eq!(r.firmware_version, "2.0.8.2");
        assert!(r.firmware_full.contains("2.0.8.2"));
        assert_eq!(r.machine_type.as_deref(), Some("Ender-3"));
        assert!(r.auto_temp_report());
        assert!(r.emergency_parser());
        assert!(r.host_action_commands());
        assert!(r.cap("SDCARD"));
        assert!(!r.cap("BINARY_FILE_TRANSFER"));
        assert_eq!(
            r.build_volume,
            Some(BuildVolume {
                x_mm: 220.0,
                y_mm: 220.0,
                z_mm: 250.0
            })
        );
        let caps = r.capabilities(&config);
        assert_eq!(caps.firmware_version, "2.0.8.2");
        assert!(caps.auto_temp_report);
        assert!(!caps.sd_upload, "binary transfer is not implemented");
    }

    #[test]
    fn info_line_fields_with_spaces_in_values() {
        let f = info_fields(
            "FIRMWARE_NAME:Marlin bugfix-2.1.x (Jan  1 2026 12:00:00) SOURCE_CODE_URL:github.com/MarlinFirmware/Marlin PROTOCOL_VERSION:1.0 MACHINE_TYPE:My Printer 3 EXTRUDER_COUNT:2",
        );
        assert_eq!(
            f.get("FIRMWARE_NAME").map(String::as_str),
            Some("Marlin bugfix-2.1.x (Jan  1 2026 12:00:00)")
        );
        assert_eq!(
            f.get("MACHINE_TYPE").map(String::as_str),
            Some("My Printer 3")
        );
        assert_eq!(f.get("EXTRUDER_COUNT").map(String::as_str), Some("2"));
    }

    #[test]
    fn two_extruders_and_missing_caps() {
        let r = M115Report::parse(["FIRMWARE_NAME:Marlin 2.1.2 EXTRUDER_COUNT:2", "ok"]).unwrap();
        assert!(!r.auto_temp_report());
        let caps = r.capabilities(&MarlinConfig::default());
        assert_eq!(caps.nozzle_count, 2);
        assert!(caps.max_temp(Heater::Nozzle(1)).is_some());
        assert!(M115Report::parse(["ok"]).is_none());
    }
}
