//! Printer replies used by the tests and by the fake Marlin device.
//!
//! Provenance: both `M115` replies were written for Refab from the reply
//! format the Marlin documentation describes for `M115` (an info line of
//! `KEY:value` fields, one `Cap:<NAME>:<0|1>` line per feature, the optional
//! `area:{…}` geometry line, then `ok`). The feature values are what a stock
//! Ender 3 is expected to report on each firmware line; the UUIDs are made up.
//! Nothing is copied from Marlin's sources or from any host program. They are
//! to be checked against a capture from the real printer
//! (`docs/plan/hardware-checklist-ender3.md`, step "Capture M115"), which
//! is then added here next to them.

/// `M115` of a stock Ender 3 on Marlin 1.1.x (as shipped with the first
/// boards): automatic temperature reports, no emergency parser, no host
/// action commands, no geometry report.
pub const M115_ENDER3_MARLIN_1_1: &str = include_str!("m115_ender3_marlin_1_1.txt");

/// `M115` of a stock Ender 3 on Marlin 2.0.x (later boards): automatic
/// temperature reports, emergency parser, host action commands and the
/// geometry report (220 × 220 × 250 mm).
pub const M115_ENDER3_MARLIN_2: &str = include_str!("m115_ender3_marlin_2.txt");

// Detection fixtures (M1-22, ADR-0033).
//
// Provenance: hand-written for Refab from the output formats the Marlin
// documentation describes, nothing copied from Marlin's sources or any host
// program:
// - `M115`: https://marlinfw.org/docs/gcode/M115.html (`Cap:AUTOLEVEL`,
//   `Cap:Z_PROBE`, `Cap:LEVELING_DATA`, the `area:` geometry report);
// - `M503`: https://marlinfw.org/docs/gcode/M503.html (the settings report,
//   one heading and the G-code that sets each group; Marlin 2 writes the
//   headings as `; …` comments, Marlin 1.1.x without the `;`);
// - the reported commands: `M203` https://marlinfw.org/docs/gcode/M203.html,
//   `M201` https://marlinfw.org/docs/gcode/M201.html, `M851`
//   https://marlinfw.org/docs/gcode/M851.html, `M420`
//   https://marlinfw.org/docs/gcode/M420.html, `M304`
//   https://marlinfw.org/docs/gcode/M304.html, and the mesh points as
//   `G29 W I J Z` (bilinear: https://marlinfw.org/docs/gcode/G029-abl-bilinear.html)
//   and `G29 S3 I J Z` (mesh bed levelling:
//   https://marlinfw.org/docs/gcode/G029-mbl.html);
// - `M420 V`: https://marlinfw.org/docs/gcode/M420.html (`V` prints the
//   levelling state and the mesh; the bilinear grid is printed as a table).
// The values are what a stock Ender 3 (and one with a BLTouch probe and a
// 3 × 3 bilinear mesh) is expected to report. Like the `M115` replies, they
// are to be checked against captures from the real printers
// (`docs/plan/hardware-checklist-ender3.md`).

/// `M503` of a stock Ender 3 on Marlin 1.1.x: no probe, no levelling, no bed
/// PID (headings without `;`).
pub const M503_ENDER3_MARLIN_1_1: &str = include_str!("m503_ender3_marlin_1_1.txt");

/// `M503` of a stock Ender 3 on Marlin 2.0.x: no probe, no levelling.
pub const M503_ENDER3_MARLIN_2: &str = include_str!("m503_ender3_marlin_2.txt");

/// `M115` of an Ender 3 with a BLTouch on Marlin 2.0.x: as the stock
/// Marlin 2 reply, with `AUTOLEVEL`, `Z_PROBE` and `LEVELING_DATA` on.
pub const M115_ENDER3_BLTOUCH: &str = include_str!("m115_ender3_bltouch.txt");

/// `M503` of that BLTouch build: bilinear levelling on with a saved 3 × 3
/// mesh, bed PID (`M304`) and the probe offset `M851 X-44 Y-6 Z-2.05`.
pub const M503_ENDER3_BLTOUCH: &str = include_str!("m503_ender3_bltouch.txt");

/// `M420 V` of that BLTouch build: the bilinear grid and "Bed Leveling ON".
pub const M420V_ENDER3_BLTOUCH: &str = include_str!("m420v_ender3_bltouch.txt");
