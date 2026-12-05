//! Detection: what a Marlin printer tells about itself through read-only
//! queries (ADR-0033; spec `printer-driver-interface.md`, "Detection").
//!
//! - `M115` (see `caps.rs`): firmware, machine type, `Cap:` flags and, with
//!   the geometry report, the build volume.
//! - `M503`: the settings in memory, one heading and one setting command per
//!   group. Read here: maximum feed rates (`M203`), maximum accelerations
//!   (`M201`), the probe offset (`M851`), the levelling system (its heading:
//!   auto, unified or mesh bed levelling), whether levelling is on
//!   (`M420 S`), the saved mesh points (`G29 W …` bilinear, `G29 S3 …` mesh
//!   bed levelling, "Active Mesh Slot" unified) and bed PID values (`M304`,
//!   which only a heated bed has).
//! - `M420 V`: the levelling state and the mesh, sent only when `M503` shows
//!   levelling.
//!
//! The parsers are written from the output formats the Marlin documentation
//! describes (pages cited in `fixtures/mod.rs`), not from Marlin's sources.
//! Each one is lenient: a line it does not understand is skipped, and a
//! value it cannot read stays unknown.

use refab_driver::{AxisLimits, DetectedProfile, Leveling, ProbeOffset};

use crate::caps::M115Report;

/// The only lines detection sends, exactly as sent. The bridge's gate allows
/// the same list (`refab_gate::detection::DETECTION_QUERIES`); the
/// connection task refuses anything else too (defence in depth).
pub const QUERIES: &[&str] = &[M115, M503, M420_V];
/// Firmware and capabilities report.
pub const M115: &str = "M115";
/// Settings report.
pub const M503: &str = "M503";
/// Levelling state and mesh report.
pub const M420_V: &str = "M420 V";

/// The levelling system an `M503` heading names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LevelingSystem {
    /// "Auto Bed Leveling": bilinear, linear or 3-point, with a probe.
    Auto,
    /// "Unified Bed Leveling".
    Unified,
    /// "Mesh Bed Leveling" (manual mesh, no probe).
    Mesh,
}

/// What `M503` reports that detection uses.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct M503Report {
    /// `M203`.
    pub max_feedrate_mm_s: Option<AxisLimits>,
    /// `M201`.
    pub max_accel_mm_s2: Option<AxisLimits>,
    /// `M851`.
    pub probe_offset: Option<ProbeOffset>,
    /// The levelling heading.
    pub leveling: Option<LevelingSystem>,
    /// `M420 S1` / `S0`: levelling on or off.
    pub leveling_on: Option<bool>,
    /// `G29 W …` / `G29 S3 …` mesh points.
    pub mesh_points: usize,
    /// Unified bed levelling: the active mesh slot (negative = none loaded).
    pub ubl_slot: Option<i32>,
    /// `M304`: bed PID values, so a heated bed.
    pub bed_pid: bool,
    /// Lines that were recognised as settings at all (to tell a real report
    /// from an answer such as `Unknown command`).
    pub settings_lines: usize,
}

/// `echo:` prefix and `;` comment removed, trimmed.
fn body(line: &str) -> &str {
    let line = line.trim();
    line.strip_prefix("echo:").unwrap_or(line).trim()
}

/// The command word if the line starts with one (`G29`, `M203`).
fn command(line: &str) -> Option<&str> {
    let word = line.split_whitespace().next()?;
    let mut chars = word.chars();
    let letter = chars.next()?;
    let digits = chars.as_str();
    (matches!(letter, 'G' | 'M')
        && !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit()))
    .then_some(word)
}

/// The value of parameter `letter` on a command line (`X500.00` → 500.0).
fn param(line: &str, letter: char) -> Option<f32> {
    line.split_whitespace().skip(1).find_map(|w| {
        let rest = w.strip_prefix(letter)?;
        rest.parse::<f32>().ok().filter(|v| v.is_finite())
    })
}

fn has_param(line: &str, letter: char) -> bool {
    line.split_whitespace()
        .skip(1)
        .any(|w| w.starts_with(letter))
}

fn limits(line: &str) -> Option<AxisLimits> {
    Some(AxisLimits {
        x: param(line, 'X')?,
        y: param(line, 'Y')?,
        z: param(line, 'Z')?,
        e: param(line, 'E'),
    })
}

impl M503Report {
    /// Parses the lines of an `M503` reply (the `ok` is ignored).
    pub fn parse<'a>(lines: impl IntoIterator<Item = &'a str>) -> M503Report {
        let mut r = M503Report::default();
        for raw in lines {
            let text = body(raw);
            // A setting line: drop its trailing comment (`M420 S1 ; Leveling ON`).
            let setting = text.split(';').next().unwrap_or("").trim();
            match command(setting) {
                Some("M203") => {
                    r.settings_lines += 1;
                    // Per-extruder lines (`M203 T1 E25`) have no X: skipped.
                    if let Some(l) = limits(setting) {
                        r.max_feedrate_mm_s.get_or_insert(l);
                    }
                }
                Some("M201") => {
                    r.settings_lines += 1;
                    if let Some(l) = limits(setting) {
                        r.max_accel_mm_s2.get_or_insert(l);
                    }
                }
                Some("M851") => {
                    r.settings_lines += 1;
                    if let Some(z) = param(setting, 'Z') {
                        r.probe_offset = Some(ProbeOffset {
                            x_mm: param(setting, 'X'),
                            y_mm: param(setting, 'Y'),
                            z_mm: z,
                        });
                    }
                }
                Some("M420") => {
                    r.settings_lines += 1;
                    if let Some(s) = param(setting, 'S') {
                        r.leveling_on = Some(s != 0.0);
                    }
                }
                Some("G29") => {
                    r.settings_lines += 1;
                    let point = (has_param(setting, 'W') || param(setting, 'S') == Some(3.0))
                        && param(setting, 'I').is_some()
                        && param(setting, 'J').is_some()
                        && param(setting, 'Z').is_some();
                    if point {
                        r.mesh_points += 1;
                    }
                }
                Some("M304") => {
                    r.settings_lines += 1;
                    r.bed_pid = true;
                }
                Some(_) => r.settings_lines += 1,
                None => r.read_text(text),
            }
        }
        r
    }

    /// A heading or a report line.
    fn read_text(&mut self, text: &str) {
        let heading = text.trim_start_matches(';').trim().to_ascii_lowercase();
        if heading.starts_with("unified bed leveling") {
            self.leveling = Some(LevelingSystem::Unified);
        } else if heading.starts_with("mesh bed leveling") {
            self.leveling = Some(LevelingSystem::Mesh);
        } else if heading.starts_with("auto bed leveling") {
            self.leveling = Some(LevelingSystem::Auto);
        } else if let Some(slot) = heading.strip_prefix("active mesh slot:") {
            self.ubl_slot = slot.trim().parse().ok();
            self.leveling.get_or_insert(LevelingSystem::Unified);
        }
    }

    /// Did the printer answer with a settings report at all?
    pub fn is_report(&self) -> bool {
        self.settings_lines > 0
    }
}

/// What `M420 V` reports.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct M420Report {
    /// "Bed Leveling ON" / "OFF".
    pub leveling_on: Option<bool>,
    /// A mesh was printed (bilinear grid, mesh data or the unified
    /// topography report).
    pub mesh: bool,
    /// A correction matrix was printed (linear or 3-point levelling).
    pub matrix: bool,
}

impl M420Report {
    /// Parses the lines of an `M420 V` reply (the `ok` is ignored).
    pub fn parse<'a>(lines: impl IntoIterator<Item = &'a str>) -> M420Report {
        let mut r = M420Report::default();
        for raw in lines {
            let text = body(raw).to_ascii_lowercase();
            if text.starts_with("bed leveling on") {
                r.leveling_on = Some(true);
            } else if text.starts_with("bed leveling off") {
                r.leveling_on = Some(false);
            } else if text.starts_with("bilinear leveling grid")
                || text.starts_with("mesh bed level data")
                || text.starts_with("bed topography report")
            {
                r.mesh = true;
            } else if text.starts_with("bed level correction matrix") {
                r.matrix = true;
            }
        }
        r
    }
}

/// What `M115` alone says about levelling: `Cap:AUTOLEVEL` is probe
/// levelling (auto or unified), `Cap:LEVELING_DATA` any levelling (mesh bed
/// levelling too). `None` when the firmware does not report the flags.
fn leveling_from_m115(m115: &M115Report) -> Option<Leveling> {
    let auto = m115.caps.get("AUTOLEVEL").copied();
    let data = m115.caps.get("LEVELING_DATA").copied();
    match (auto, data) {
        (Some(true), _) => Some(Leveling::Abl),
        (_, Some(true)) => Some(Leveling::Mesh),
        (Some(false), Some(false)) => Some(Leveling::None),
        _ => None,
    }
}

/// The detected profile from `M115` alone (what `connect` learns).
pub fn from_m115(m115: &M115Report) -> DetectedProfile {
    DetectedProfile {
        machine_type: m115.machine_type.clone().filter(|m| !m.is_empty()),
        build_volume: m115.build_volume,
        leveling: leveling_from_m115(m115),
        ..DetectedProfile::default()
    }
}

/// The detected profile from everything the printer answered. `m503` and
/// `m420` are `None` when the query was not sent or not answered.
pub fn profile(
    m115: &M115Report,
    m503: Option<&M503Report>,
    m420: Option<&M420Report>,
) -> DetectedProfile {
    let mut p = from_m115(m115);
    let Some(s) = m503.filter(|s| s.is_report()) else {
        return p;
    };
    p.max_feedrate_mm_s = s.max_feedrate_mm_s;
    p.max_accel_mm_s2 = s.max_accel_mm_s2;
    p.probe_offset = s.probe_offset;
    if s.bed_pid {
        p.heated_bed = Some(true);
    }
    let m420 = m420.filter(|_| s.leveling.is_some());
    let mesh_shown = s.mesh_points > 0 || m420.is_some_and(|r| r.mesh);
    match s.leveling {
        Some(LevelingSystem::Unified | LevelingSystem::Mesh) => {
            p.leveling = Some(Leveling::Mesh);
            p.mesh_saved = Some(mesh_shown || s.ubl_slot.is_some_and(|n| n >= 0));
        }
        Some(LevelingSystem::Auto) => {
            // Bilinear levelling shows its mesh; linear and 3-point show a
            // correction matrix. With neither, a probe but nothing to tell
            // them apart: probe levelling.
            p.leveling = Some(if mesh_shown {
                Leveling::Mesh
            } else {
                Leveling::Abl
            });
            p.mesh_saved = Some(mesh_shown);
        }
        None => {
            // The report has no levelling group: the firmware has none,
            // unless `M115` says otherwise (then trust `M115`).
            if p.leveling.is_none() || p.leveling == Some(Leveling::None) {
                p.leveling = Some(Leveling::None);
                p.mesh_saved = Some(false);
            }
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use refab_driver::BuildVolume;

    use super::*;
    use crate::fixtures;

    fn m115(text: &str) -> M115Report {
        M115Report::parse(text.lines()).unwrap()
    }

    fn feed() -> AxisLimits {
        AxisLimits {
            x: 500.0,
            y: 500.0,
            z: 5.0,
            e: Some(25.0),
        }
    }

    fn accel() -> AxisLimits {
        AxisLimits {
            x: 500.0,
            y: 500.0,
            z: 100.0,
            e: Some(5000.0),
        }
    }

    /// Levelling, probe offset and limits from recorded-format replies of a
    /// stock Ender 3 on Marlin 1.1.x and 2.x, and of a BLTouch build.
    #[test]
    fn marlin_m503_parses_levelling_probe_and_limits() {
        // Stock Ender 3, Marlin 1.1.x: limits only, no probe, no levelling.
        let s = M503Report::parse(fixtures::M503_ENDER3_MARLIN_1_1.lines());
        assert_eq!(s.max_feedrate_mm_s, Some(feed()));
        assert_eq!(s.max_accel_mm_s2, Some(accel()));
        assert_eq!(s.probe_offset, None);
        assert_eq!(s.leveling, None);
        assert!(!s.bed_pid);
        let p = profile(&m115(fixtures::M115_ENDER3_MARLIN_1_1), Some(&s), None);
        assert_eq!(p.leveling, Some(Leveling::None));
        assert_eq!(p.mesh_saved, Some(false));
        assert_eq!(p.probe_offset, None);
        assert_eq!(p.max_feedrate_mm_s, Some(feed()));
        assert_eq!(p.max_accel_mm_s2, Some(accel()));
        assert_eq!(p.machine_type.as_deref(), Some("Ender-3"));
        // Marlin 1.1.x reports no build volume, no temperature maximums.
        assert_eq!(p.build_volume, None);
        assert_eq!((p.max_nozzle_c, p.max_bed_c), (None, None));
        // Unknown, not "no": nothing shows a heated bed.
        assert_eq!(p.heated_bed, None);

        // Stock Ender 3, Marlin 2.x (`; ` headings): the same, plus the
        // geometry report's build volume.
        let s = M503Report::parse(fixtures::M503_ENDER3_MARLIN_2.lines());
        assert_eq!(s.max_feedrate_mm_s, Some(feed()));
        assert_eq!(s.max_accel_mm_s2, Some(accel()));
        assert_eq!(s.leveling, None);
        let p = profile(&m115(fixtures::M115_ENDER3_MARLIN_2), Some(&s), None);
        assert_eq!(p.leveling, Some(Leveling::None));
        assert_eq!(p.mesh_saved, Some(false));
        assert_eq!(
            p.build_volume,
            Some(BuildVolume {
                x_mm: 220.0,
                y_mm: 220.0,
                z_mm: 250.0
            })
        );

        // BLTouch build: bilinear levelling on, a saved 3 × 3 mesh, the
        // probe offset, a heated bed.
        let s = M503Report::parse(fixtures::M503_ENDER3_BLTOUCH.lines());
        assert_eq!(s.leveling, Some(LevelingSystem::Auto));
        assert_eq!(s.leveling_on, Some(true));
        assert_eq!(s.mesh_points, 9);
        assert!(s.bed_pid);
        assert_eq!(
            s.probe_offset,
            Some(ProbeOffset {
                x_mm: Some(-44.0),
                y_mm: Some(-6.0),
                z_mm: -2.05
            })
        );
        let v = M420Report::parse(fixtures::M420V_ENDER3_BLTOUCH.lines());
        assert_eq!(
            v,
            M420Report {
                leveling_on: Some(true),
                mesh: true,
                matrix: false
            }
        );
        let p = profile(&m115(fixtures::M115_ENDER3_BLTOUCH), Some(&s), Some(&v));
        assert_eq!(p.leveling, Some(Leveling::Mesh));
        assert_eq!(p.mesh_saved, Some(true));
        assert_eq!(p.heated_bed, Some(true));
        assert_eq!(p.probe_offset.unwrap().z_mm, -2.05);
        assert_eq!(p.max_feedrate_mm_s, Some(feed()));

        // Without `M503`, only `M115`: probe levelling, nothing more.
        let p = profile(&m115(fixtures::M115_ENDER3_BLTOUCH), None, None);
        assert_eq!(p.leveling, Some(Leveling::Abl));
        assert_eq!(p.mesh_saved, None);
        assert_eq!(p.probe_offset, None);
    }

    /// Other documented forms: Marlin 1.1.x's Z-only probe offset, mesh bed
    /// levelling and unified bed levelling, a probe without a saved mesh,
    /// and an answer that is not a report.
    #[test]
    fn m503_variants() {
        let old_probe = "echo:Auto Bed Leveling:\necho:  M420 S0 Z0.00\necho:Z-Probe Offset (mm):\necho:  M851 Z-1.75\nok";
        let s = M503Report::parse(old_probe.lines());
        assert_eq!(
            s.probe_offset,
            Some(ProbeOffset {
                x_mm: None,
                y_mm: None,
                z_mm: -1.75
            })
        );
        assert_eq!(s.leveling_on, Some(false));
        let empty = M420Report::parse(["echo:Bed Leveling OFF", "ok"]);
        let p = profile(&m115(fixtures::M115_ENDER3_BLTOUCH), Some(&s), Some(&empty));
        assert_eq!(p.leveling, Some(Leveling::Abl));
        assert_eq!(p.mesh_saved, Some(false));
        let matrix = M420Report::parse([
            "Bed Level Correction Matrix:",
            "+1.000000 +0.000000 -0.001",
            "ok",
        ]);
        assert!(matrix.matrix);

        let mbl = "echo:; Mesh Bed Leveling:\necho:  M420 S1 Z0.00\necho:  G29 S3 I0 J0 Z0.10000\necho:  G29 S3 I1 J0 Z-0.05000\nok";
        let s = M503Report::parse(mbl.lines());
        assert_eq!(s.leveling, Some(LevelingSystem::Mesh));
        assert_eq!(s.mesh_points, 2);
        let p = profile(&m115(fixtures::M115_ENDER3_MARLIN_2), Some(&s), None);
        assert_eq!(p.leveling, Some(Leveling::Mesh));
        assert_eq!(p.mesh_saved, Some(true));

        let ubl = "echo:; Unified Bed Leveling:\necho:  M420 S1 Z10.00\n\nUnified Bed Leveling System v1.01 active\necho:Active Mesh Slot: 0\necho:EEPROM can hold 3 meshes.\nok";
        let s = M503Report::parse(ubl.lines());
        assert_eq!(s.leveling, Some(LevelingSystem::Unified));
        assert_eq!(s.ubl_slot, Some(0));
        let p = profile(&m115(fixtures::M115_ENDER3_BLTOUCH), Some(&s), None);
        assert_eq!(p.leveling, Some(Leveling::Mesh));
        assert_eq!(p.mesh_saved, Some(true));

        // `Unknown command` is not a report: only `M115` counts.
        let s = M503Report::parse(["echo:Unknown command: \"M503\"", "ok"]);
        assert!(!s.is_report());
        let p = profile(&m115(fixtures::M115_ENDER3_MARLIN_2), Some(&s), None);
        assert_eq!(p.leveling, Some(Leveling::None));
        assert_eq!(p.mesh_saved, None);
        assert_eq!(p.max_feedrate_mm_s, None);

        // Unreadable values stay unknown.
        let s = M503Report::parse(["echo:  M203 X500 Ynan Z5", "echo:  M851 Zabc", "ok"]);
        assert!(s.is_report());
        assert_eq!(s.max_feedrate_mm_s, None);
        assert_eq!(s.probe_offset, None);
    }

    #[test]
    fn queries_are_read_only_reports() {
        assert_eq!(QUERIES, &["M115", "M503", "M420 V"]);
    }
}

/// Detection against the fake Marlin device: what goes on the wire.
#[cfg(test)]
mod sim_tests {
    use std::sync::{Arc, Mutex};

    use futures::StreamExt;
    use refab_driver::{
        DriverError, Leveling, LocalJob, PrinterDriver, PrinterEvent, PrinterState,
    };

    use super::QUERIES;
    use crate::MarlinConfig;
    use crate::sim::{self, FakeMarlinConfig, Firmware};

    fn wired(firmware: Firmware) -> sim::Wired {
        sim::wire(
            FakeMarlinConfig {
                firmware,
                ..FakeMarlinConfig::default()
            },
            MarlinConfig::default(),
        )
    }

    /// The G-code of a raw line the device received (`N3 M503*12` → `M503`).
    fn gcode(raw: &str) -> String {
        let body = raw.split('*').next().unwrap_or(raw);
        match body.strip_prefix('N') {
            Some(rest) => rest.split_once(' ').map_or("", |(_, g)| g).to_owned(),
            None => body.to_owned(),
        }
    }

    fn sent_since(device: &sim::FakeMarlinHandle, from: usize) -> Vec<String> {
        device.received()[from..].iter().map(|l| gcode(l)).collect()
    }

    /// The fake device records every line it receives: detection sends
    /// exactly `M115`, `M503` and `M420 V`, each one asked of the gate first,
    /// and nothing that writes, moves or heats.
    #[tokio::test(start_paused = true)]
    async fn detection_sends_only_read_only_queries() {
        let sim::Wired { mut driver, device } = wired(Firmware::ender3_bltouch());
        let caps = driver.connect().await.unwrap();
        // `connect` alone learns only what `M115` says.
        assert_eq!(caps.detected.leveling, Some(Leveling::Abl));
        assert_eq!(caps.detected.probe_offset, None);
        let before = device.received().len();

        let asked = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = asked.clone();
        let allow = move |line: &str| {
            log.lock().unwrap().push(line.to_owned());
            QUERIES.contains(&line)
        };
        let caps = driver.detect(&allow).await.unwrap();

        assert_eq!(sent_since(&device, before), ["M115", "M503", "M420 V"]);
        assert_eq!(*asked.lock().unwrap(), ["M115", "M503", "M420 V"]);
        // Every line it ever received: the handshake and the queries only.
        let executed = device.executed();
        for line in &executed {
            assert!(
                ["M110 N0", "M115", "M155 S2", "M503", "M420 V"].contains(&line.as_str()),
                "unexpected line {line:?}"
            );
        }
        for word in ["M500", "M502", "G29", "M851", "G28", "G1", "M104", "M140"] {
            assert!(
                !executed.iter().any(|l| l.starts_with(word)),
                "{word} was sent"
            );
        }

        let d = &caps.detected;
        assert_eq!(d.leveling, Some(Leveling::Mesh));
        assert_eq!(d.mesh_saved, Some(true));
        assert_eq!(d.heated_bed, Some(true));
        assert_eq!(d.probe_offset.map(|p| p.z_mm), Some(-2.05));
        assert_eq!(d.max_feedrate_mm_s.map(|l| l.x), Some(500.0));
        assert_eq!(d.machine_type.as_deref(), Some("Ender-3"));
        // The driving capabilities did not change.
        assert_eq!(caps.firmware_version, "2.0.8.2");
        assert_eq!(driver.state().await.unwrap(), PrinterState::Idle);
    }

    /// A query the gate refuses is not sent; `M420 V` only follows an
    /// `M503` that shows levelling.
    #[tokio::test(start_paused = true)]
    async fn refused_queries_are_not_sent() {
        let sim::Wired { mut driver, device } = wired(Firmware::ender3_bltouch());
        driver.connect().await.unwrap();
        let before = device.received().len();
        let caps = driver.detect(&|line: &str| line != "M503").await.unwrap();
        assert_eq!(sent_since(&device, before), ["M115"]);
        assert_eq!(caps.detected.leveling, Some(Leveling::Abl));
        assert_eq!(caps.detected.probe_offset, None);

        let before = device.received().len();
        driver.detect(&|_: &str| false).await.unwrap();
        assert_eq!(device.received().len(), before, "nothing is sent");

        // Stock firmware without levelling: no `M420 V`.
        let sim::Wired { mut driver, device } = wired(Firmware::ender3_marlin_1_1());
        driver.connect().await.unwrap();
        let before = device.received().len();
        let caps = driver.detect(&|_: &str| true).await.unwrap();
        assert_eq!(sent_since(&device, before), ["M115", "M503"]);
        assert_eq!(caps.detected.leveling, Some(Leveling::None));
        assert_eq!(caps.detected.max_accel_mm_s2.map(|a| a.z), Some(100.0));
    }

    /// Defence in depth: the connection task itself sends no other line as
    /// a query, whatever a caller passes.
    #[tokio::test(start_paused = true)]
    async fn driver_refuses_other_lines_as_queries() {
        let sim::Wired { mut driver, device } = wired(Firmware::ender3_bltouch());
        driver.connect().await.unwrap();
        let before = device.received().len();
        for line in [
            "M500", "M502", "G29", "M420 S1", "M851 Z-1", "M503 S0", "G28", "m115",
        ] {
            assert!(
                matches!(
                    driver.query(line).await,
                    Err(DriverError::InvalidArgument(_))
                ),
                "{line}"
            );
        }
        assert_eq!(device.received().len(), before, "nothing is sent");
    }

    /// Not before connect and not while a job runs: nothing is sent.
    #[tokio::test(start_paused = true)]
    async fn detection_only_while_idle() {
        let sim::Wired { mut driver, device } = wired(Firmware::ender3_bltouch());
        assert!(matches!(
            driver.detect(&|_: &str| true).await,
            Err(DriverError::NotConnected)
        ));
        driver.connect().await.unwrap();

        let path =
            std::env::temp_dir().join(format!("refab-marlin-detect-{}.gcode", std::process::id()));
        let text: String = (0..500)
            .map(|i| format!("G1 X{} Y1 F1200\n", i % 100))
            .collect();
        std::fs::write(&path, text).unwrap();
        let job = LocalJob {
            job_id: "job".into(),
            name: "job.gcode".into(),
            path: path.clone(),
        };
        let prepared = driver.prepare_job(&job).await.unwrap();
        let mut events = driver.events();
        driver.start_job(&prepared).await.unwrap();
        let before = device.received().len();
        assert!(matches!(
            driver.detect(&|_: &str| true).await,
            Err(DriverError::WrongState { .. })
        ));
        driver.cancel().await.unwrap();
        while let Some(e) = events.next().await {
            if e == PrinterEvent::State(PrinterState::Idle) {
                break;
            }
        }
        assert!(
            !sent_since(&device, before)
                .iter()
                .any(|g| QUERIES.contains(&g.as_str())),
            "no query while printing"
        );
        let _ = std::fs::remove_file(&path);
    }
}
