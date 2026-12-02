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
