//! What Refab tells the slicer (job-lifecycle spec, "Slicing"): the slicer
//! profile made from the printer's effective profile (ADR-0033) and the
//! material and quality presets, written as the slicer's own config files,
//! and its command line. Pure: [`Plan::files`] and [`Plan::args`] only build
//! text; the caller writes and runs them in the run folder.
//!
//! The model never writes anything here: every value is a number or a
//! name from a fixed table, or the person's own start and end G-code.

use std::path::Path;

use refab_config::{Leveling, Quality, ResolvedPrinter};
use refab_protocol::Sha256Hex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::locate::SlicerKind;
use super::model::{Format, Turn};

/// A material preset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaterialPreset {
    /// The name the slicer gets (`filament_type`).
    pub name: &'static str,
    /// Nozzle, °C.
    pub nozzle_c: u16,
    /// Bed, °C.
    pub bed_c: u16,
}

/// The materials Refab has presets for (mcp-tools spec, `slice`).
pub const MATERIALS: &[MaterialPreset] = &[
    MaterialPreset {
        name: "PLA",
        nozzle_c: 210,
        bed_c: 60,
    },
    MaterialPreset {
        name: "PETG",
        nozzle_c: 240,
        bed_c: 80,
    },
    MaterialPreset {
        name: "ABS",
        nozzle_c: 250,
        bed_c: 100,
    },
    MaterialPreset {
        name: "ASA",
        nozzle_c: 255,
        bed_c: 100,
    },
    MaterialPreset {
        name: "TPU",
        nozzle_c: 225,
        bed_c: 50,
    },
];

/// The preset for `name`, in any case.
pub fn material(name: &str) -> Option<MaterialPreset> {
    let name = name.trim();
    MATERIALS
        .iter()
        .find(|m| m.name.eq_ignore_ascii_case(name))
        .copied()
}

/// A quality preset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct QualityPreset {
    /// Its name.
    pub name: &'static str,
    /// Layer height, mm (at most ¾ of the nozzle).
    pub layer_mm: f64,
    /// Perimeters.
    pub walls: u8,
    /// Infill, percent.
    pub infill_pct: u8,
}

/// The quality presets (`configuration.md`, "Slicing presets").
pub fn quality(q: Quality) -> QualityPreset {
    match q {
        Quality::Draft => QualityPreset {
            name: "draft",
            layer_mm: 0.28,
            walls: 2,
            infill_pct: 15,
        },
        Quality::Standard => QualityPreset {
            name: "standard",
            layer_mm: 0.2,
            walls: 2,
            infill_pct: 15,
        },
        Quality::Fine => QualityPreset {
            name: "fine",
            layer_mm: 0.12,
            walls: 3,
            infill_pct: 20,
        },
        Quality::Strong => QualityPreset {
            name: "strong",
            layer_mm: 0.2,
            walls: 4,
            infill_pct: 40,
        },
    }
}

/// A quality named `name`.
pub fn parse_quality(name: &str) -> Option<Quality> {
    serde_json::from_value(serde_json::Value::String(name.trim().to_ascii_lowercase())).ok()
}

/// Every number the slicer profile is made of.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// Bed, mm.
    pub bed_x_mm: f64,
    /// Bed, mm.
    pub bed_y_mm: f64,
    /// Highest print, mm.
    pub height_mm: f64,
    /// Nozzle, mm.
    pub nozzle_mm: f64,
    /// Layer height, mm.
    pub layer_mm: f64,
    /// First layer height, mm.
    pub first_layer_mm: f64,
    /// Perimeters.
    pub walls: u8,
    /// Top solid layers.
    pub top_layers: u8,
    /// Bottom solid layers.
    pub bottom_layers: u8,
    /// Infill, percent.
    pub infill_pct: u8,
    /// The material's name.
    pub material: String,
    /// Nozzle, °C.
    pub nozzle_c: u16,
    /// Bed, °C (0 without a heated bed).
    pub bed_c: u16,
    /// The printer's speed limit for slicing, mm/s.
    pub max_speed_mm_s: Option<u32>,
    /// The printer's acceleration limit for slicing, mm/s².
    pub max_accel_mm_s2: Option<u32>,
    /// Start G-code: the person's, or Refab's for this printer.
    pub start_gcode: String,
    /// End G-code: the person's, or Refab's for this printer.
    pub end_gcode: String,
}

/// Everything a run needs, stored with the slice so a retry or a restart
/// runs the same thing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    /// Which slicer.
    pub slicer: SlicerKind,
    /// Its version, as it said.
    pub slicer_version: String,
    /// Its program.
    pub program: std::path::PathBuf,
    /// The model's format.
    pub format: Format,
    /// Turns that make it fit, in order.
    pub turns: Vec<Turn>,
    /// The quality's name.
    pub quality: String,
    /// The profile's numbers.
    pub settings: Settings,
    /// The profile's name, for people.
    pub profile: String,
    /// Things worth saying about this slice.
    pub warnings: Vec<String>,
}

/// Why no plan can be made from a printer's profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Incomplete(pub &'static str);

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// The numbers for `printer` with `material` and `quality`.
pub fn settings(
    printer: &ResolvedPrinter,
    material: MaterialPreset,
    quality: QualityPreset,
) -> Result<(Settings, Vec<String>), Incomplete> {
    let profile = printer.effective_profile();
    let v = &profile.values;
    let volume = v.build_volume_mm.value.ok_or(Incomplete(
        "the printer's build volume is not known: set it in the printer's profile",
    ))?;
    let nozzle = v.nozzle_diameter_mm.value.ok_or(Incomplete(
        "the printer's nozzle diameter is not known: set it in the printer's profile",
    ))?;
    let mut warnings = Vec::new();
    let most = round2(nozzle * 0.75);
    let layer = if quality.layer_mm > most {
        warnings.push(format!(
            "layer height lowered from {} mm to {most} mm for the {nozzle} mm nozzle",
            quality.layer_mm
        ));
        most
    } else {
        quality.layer_mm
    };
    let first = round2((nozzle * 0.5).max(layer).min(most));
    let heated = v.heated_bed.value.unwrap_or(true);
    let bed_c = if heated { material.bed_c } else { 0 };
    if !heated && material.bed_c > 0 {
        warnings.push(format!(
            "the printer has no heated bed; {} is printed on a cold bed",
            material.name
        ));
    }
    let top = (0.8 / layer).ceil().clamp(3.0, 12.0) as u8;
    let bottom = (0.6 / layer).ceil().clamp(3.0, 12.0) as u8;
    let mut s = Settings {
        bed_x_mm: volume.x,
        bed_y_mm: volume.y,
        height_mm: volume.z,
        nozzle_mm: nozzle,
        layer_mm: layer,
        first_layer_mm: first,
        walls: quality.walls,
        top_layers: top,
        bottom_layers: bottom,
        infill_pct: quality.infill_pct,
        material: material.name.to_owned(),
        nozzle_c: material.nozzle_c,
        bed_c,
        max_speed_mm_s: v.max_speed_mm_s.value,
        max_accel_mm_s2: v.max_accel_mm_s2.value,
        start_gcode: String::new(),
        end_gcode: String::new(),
    };
    s.start_gcode = match &printer.machine.start_gcode {
        Some(g) if !g.trim().is_empty() => g.clone(),
        _ => default_start(&s, v.leveling.value, v.mesh_saved.value.unwrap_or(false)),
    };
    s.end_gcode = match &printer.machine.end_gcode {
        Some(g) if !g.trim().is_empty() => g.clone(),
        _ => default_end(&s),
    };
    Ok((s, warnings))
}

/// Refab's start G-code: heat, home, level as the printer does, prime a
/// line near the front edge. Absolute moves only, inside the bed.
fn default_start(s: &Settings, leveling: Option<Leveling>, mesh_saved: bool) -> String {
    let mut g = vec![
        "G90".to_owned(),
        "M82".to_owned(),
        format!("M140 S{}", s.bed_c),
        format!("M104 S{}", s.nozzle_c),
        "G28".to_owned(),
    ];
    match leveling {
        Some(Leveling::Mesh) if mesh_saved => g.push("M420 S1".into()),
        Some(Leveling::Abl | Leveling::Mesh) => g.push("G29".into()),
        _ => {}
    }
    if s.bed_c > 0 {
        g.push(format!("M190 S{}", s.bed_c));
    }
    g.push(format!("M109 S{}", s.nozzle_c));
    let end_x = round2((s.bed_x_mm - 10.0).clamp(10.0, 120.0));
    g.extend([
        "G92 E0".to_owned(),
        "G1 Z2 F3000".to_owned(),
        "G1 X5 Y5 Z0.3 F5000".to_owned(),
        format!("G1 X{end_x} Y5 Z0.3 F1500 E10"),
        "G92 E0".to_owned(),
        "G1 Z2 F3000".to_owned(),
    ]);
    g.join("\n")
}

/// Refab's end G-code: heaters off, lift, present the print, motors off.
/// The lift is absolute (no `G91`), so the server can still check the
/// moves stay inside the build volume.
fn default_end(s: &Settings) -> String {
    let y = round2((s.bed_y_mm - 10.0).max(0.0));
    [
        "M104 S0".to_owned(),
        "M140 S0".to_owned(),
        "M107".to_owned(),
        format!("G1 X5 Y{y} F3000"),
        "M84".to_owned(),
    ]
    .join("\n")
}

/// The profile's name, for people.
pub fn profile_name(s: &Settings, quality: &str) -> String {
    format!(
        "Refab: {}×{}×{} mm, {} mm nozzle, {} {}",
        s.bed_x_mm, s.bed_y_mm, s.height_mm, s.nozzle_mm, s.material, quality
    )
}

/// The run folder's layout.
pub struct RunPaths<'a> {
    /// The run folder.
    pub dir: &'a Path,
}

impl RunPaths<'_> {
    /// The copy of the model.
    pub fn model(&self, format: Format) -> std::path::PathBuf {
        self.dir.join(format!("model.{}", format.extension()))
    }
    /// The slicer's own data folder (never the user's).
    pub fn datadir(&self) -> std::path::PathBuf {
        self.dir.join("datadir")
    }
    /// Where the G-code goes.
    pub fn out(&self) -> std::path::PathBuf {
        self.dir.join("out")
    }
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// One line of a PrusaSlicer `.ini`: newlines in G-code become `\n`.
fn ini_line(key: &str, value: &str) -> String {
    format!(
        "{key} = {}\n",
        value.replace('\\', "\\\\").replace('\n', "\\n")
    )
}

/// The slicer profile's files for `slicer` with `quality` and `s`:
/// `(name, contents)`. They hold no printer name or ID, so two printers
/// with the same numbers get the same files (configuration spec, "Routing
/// rules", constraint 8).
pub fn profile_files(
    slicer: SlicerKind,
    quality: &str,
    s: &Settings,
) -> Vec<(&'static str, String)> {
    match slicer {
        SlicerKind::PrusaSlicer => {
            let mut ini = String::from("# Made by Refab from the printer's effective profile\n");
            let (x, y) = (s.bed_x_mm, s.bed_y_mm);
            for (k, v) in [
                ("bed_shape", format!("0x0,{x}x0,{x}x{y},0x{y}")),
                ("max_print_height", s.height_mm.to_string()),
                ("nozzle_diameter", s.nozzle_mm.to_string()),
                ("printer_technology", "FFF".into()),
                ("gcode_flavor", "marlin2".into()),
                ("gcode_comments", "0".into()),
                ("use_relative_e_distances", "0".into()),
                ("layer_height", s.layer_mm.to_string()),
                ("first_layer_height", s.first_layer_mm.to_string()),
                ("perimeters", s.walls.to_string()),
                ("top_solid_layers", s.top_layers.to_string()),
                ("bottom_solid_layers", s.bottom_layers.to_string()),
                ("fill_density", format!("{}%", s.infill_pct)),
                ("filament_type", s.material.clone()),
                ("filament_diameter", "1.75".into()),
                ("temperature", s.nozzle_c.to_string()),
                ("first_layer_temperature", s.nozzle_c.to_string()),
                ("bed_temperature", s.bed_c.to_string()),
                ("first_layer_bed_temperature", s.bed_c.to_string()),
                ("skirts", "1".into()),
                ("brim_width", "0".into()),
                ("support_material", "0".into()),
                ("complete_objects", "0".into()),
                ("wipe_tower", "0".into()),
            ] {
                ini.push_str(&ini_line(k, &v));
            }
            if let Some(v) = s.max_speed_mm_s {
                ini.push_str(&ini_line("machine_max_feedrate_x", &v.to_string()));
                ini.push_str(&ini_line("machine_max_feedrate_y", &v.to_string()));
            }
            if let Some(v) = s.max_accel_mm_s2 {
                ini.push_str(&ini_line("machine_max_acceleration_x", &v.to_string()));
                ini.push_str(&ini_line("machine_max_acceleration_y", &v.to_string()));
            }
            ini.push_str(&ini_line("start_gcode", &s.start_gcode));
            ini.push_str(&ini_line("end_gcode", &s.end_gcode));
            vec![("refab.ini", ini)]
        }
        SlicerKind::OrcaSlicer => {
            let (x, y) = (s.bed_x_mm, s.bed_y_mm);
            let mut machine = serde_json::json!({
                "type": "machine",
                "name": "Refab printer",
                "from": "User",
                "instantiation": "true",
                "printer_technology": "FFF",
                "gcode_flavor": "marlin2",
                "printable_area": ["0x0", format!("{x}x0"), format!("{x}x{y}"), format!("0x{y}")],
                "printable_height": s.height_mm.to_string(),
                "nozzle_diameter": [s.nozzle_mm.to_string()],
                "use_relative_e_distances": "0",
                "machine_start_gcode": s.start_gcode,
                "machine_end_gcode": s.end_gcode,
            });
            if let Some(v) = s.max_speed_mm_s {
                machine["machine_max_speed_x"] = serde_json::json!([v.to_string()]);
                machine["machine_max_speed_y"] = serde_json::json!([v.to_string()]);
            }
            if let Some(v) = s.max_accel_mm_s2 {
                machine["machine_max_acceleration_x"] = serde_json::json!([v.to_string()]);
                machine["machine_max_acceleration_y"] = serde_json::json!([v.to_string()]);
            }
            let process = serde_json::json!({
                "type": "process",
                "name": format!("Refab {}", quality),
                "from": "User",
                "instantiation": "true",
                "layer_height": s.layer_mm.to_string(),
                "initial_layer_print_height": s.first_layer_mm.to_string(),
                "wall_loops": s.walls.to_string(),
                "top_shell_layers": s.top_layers.to_string(),
                "bottom_shell_layers": s.bottom_layers.to_string(),
                "sparse_infill_density": format!("{}%", s.infill_pct),
                "enable_support": "0",
                "brim_type": "no_brim",
                "skirt_loops": "1",
                "enable_prime_tower": "0",
            });
            let bed = s.bed_c.to_string();
            let nozzle = s.nozzle_c.to_string();
            let filament = serde_json::json!({
                "type": "filament",
                "name": format!("Refab {}", s.material),
                "from": "User",
                "instantiation": "true",
                "filament_type": [s.material],
                "filament_diameter": ["1.75"],
                "nozzle_temperature": [nozzle],
                "nozzle_temperature_initial_layer": [nozzle],
                "hot_plate_temp": [bed],
                "hot_plate_temp_initial_layer": [bed],
                "cool_plate_temp": [bed],
                "cool_plate_temp_initial_layer": [bed],
                "textured_plate_temp": [bed],
                "textured_plate_temp_initial_layer": [bed],
                "eng_plate_temp": [bed],
                "eng_plate_temp_initial_layer": [bed],
            });
            let pretty = |v: serde_json::Value| {
                serde_json::to_string_pretty(&v).unwrap_or_else(|_| "{}".into())
            };
            vec![
                ("machine.json", pretty(machine)),
                ("process.json", pretty(process)),
                ("filament.json", pretty(filament)),
            ]
        }
    }
}

/// The SHA-256 of a slicer profile's files, names and contents in order
/// (`slice_profile_sha256`; configuration spec, "Routing rules",
/// constraint 8).
pub fn profile_sha256(slicer: SlicerKind, quality: &str, s: &Settings) -> Sha256Hex {
    let mut h = Sha256::new();
    for (name, text) in profile_files(slicer, quality, s) {
        h.update((name.len() as u64).to_le_bytes());
        h.update(name.as_bytes());
        h.update((text.len() as u64).to_le_bytes());
        h.update(text.as_bytes());
    }
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Sha256Hex::parse(&hex).expect("a SHA-256 is 64 hex digits")
}

/// The profile hash `printer` would get for a job sliced with `slicer`,
/// `material` and `quality` (names as a plan stores them), or `None` when
/// the printer's profile is incomplete or a preset is unknown.
pub fn profile_sha256_for(
    printer: &ResolvedPrinter,
    slicer: SlicerKind,
    material: &str,
    quality: &str,
) -> Option<Sha256Hex> {
    let m = self::material(material)?;
    let q = self::quality(parse_quality(quality)?);
    let (s, _) = settings(printer, m, q).ok()?;
    Some(profile_sha256(slicer, q.name, &s))
}

impl Plan {
    /// The config files to write in the run folder: `(name, contents)`.
    pub fn files(&self) -> Vec<(&'static str, String)> {
        profile_files(self.slicer, &self.quality, &self.settings)
    }

    /// The SHA-256 of this plan's slicer profile.
    pub fn profile_sha256(&self) -> Sha256Hex {
        profile_sha256(self.slicer, &self.quality, &self.settings)
    }

    /// The slicer's command line (without the program), for a run in
    /// `paths`. Every path is inside the run folder.
    pub fn args(&self, paths: &RunPaths<'_>) -> Vec<String> {
        let model = s(&paths.model(self.format));
        let dir = paths.dir;
        let turn_args = |out: &mut Vec<String>| {
            for t in &self.turns {
                out.push(
                    match t {
                        Turn::X => "--rotate-x",
                        Turn::Y => "--rotate-y",
                        Turn::Z => "--rotate",
                    }
                    .to_owned(),
                );
                out.push("90".to_owned());
            }
        };
        let mut a = Vec::new();
        match self.slicer {
            SlicerKind::PrusaSlicer => {
                a.extend([
                    "--export-gcode".to_owned(),
                    "--datadir".to_owned(),
                    s(&paths.datadir()),
                    "--load".to_owned(),
                    s(&dir.join("refab.ini")),
                ]);
                turn_args(&mut a);
                a.extend([
                    "--center".to_owned(),
                    format!(
                        "{},{}",
                        round2(self.settings.bed_x_mm / 2.0),
                        round2(self.settings.bed_y_mm / 2.0)
                    ),
                    "--output".to_owned(),
                    s(&paths.out().join("model.gcode")),
                    model,
                ]);
            }
            SlicerKind::OrcaSlicer => {
                a.extend([
                    "--datadir".to_owned(),
                    s(&paths.datadir()),
                    "--load-settings".to_owned(),
                    format!(
                        "{};{}",
                        s(&dir.join("machine.json")),
                        s(&dir.join("process.json"))
                    ),
                    "--load-filaments".to_owned(),
                    s(&dir.join("filament.json")),
                ]);
                turn_args(&mut a);
                a.extend([
                    "--arrange".to_owned(),
                    "1".to_owned(),
                    "--slice".to_owned(),
                    "0".to_owned(),
                    "--outputdir".to_owned(),
                    s(&paths.out()),
                    model,
                ]);
            }
        }
        a
    }
}
