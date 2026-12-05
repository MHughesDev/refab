//! The G-code scanner (gate rule 10; safety policy, "Bridge local gate").
//!
//! It streams a job file from a reader the caller hands in (this module opens
//! no file), hashes every byte with SHA-256 and checks each line:
//! temperatures within the limits, no always-refused code, and no opt-in code
//! unless the user turned on raw G-code. The same line check covers a raw
//! `printer.gcode` line.
//!
//! Lines are read the strict way round: anything the scanner cannot read for
//! sure (a temperature that is not a plain number, an over-long line) fails.
//! Klipper's extended commands and macros are read by [`crate::klipper`]
//! (ADR-0050).

use std::fmt;
use std::io::{ErrorKind, Read};

use refab_protocol::Sha256Hex;
use sha2::{Digest, Sha256};

use crate::klipper;

/// M-codes refused in a job file and on a raw line, whatever the settings:
/// firmware update, writing, deleting or logging to files on the printer's
/// storage, and selecting or starting a file there (the scan has not seen it).
pub const ALWAYS_REFUSED: &[u16] = &[997, 28, 29, 30, 928, 23, 24, 32];

/// M-codes refused unless the user turned on raw G-code for the printer:
/// EEPROM, firmware settings, autotune, emergency stop inside a file, restart
/// after a stop, and codes that change safety behaviour. The motion limits
/// `M201`, `M203`, `M204` and `M205` are not here: they change runtime limits
/// only, and saving them needs `M500`.
pub const NEEDS_OPT_IN: &[u16] = &[
    500, 501, 502, // EEPROM save, load, factory reset
    92, 206, 301, 304, 306, 851, // firmware settings
    303, // PID autotune
    112, // emergency stop inside a file
    999, // restart after a stop
    540, 413, 211, 302,
    121, // endstop abort, power-loss recovery, soft endstops, cold extrusion, endstops off
];

/// Codes whose rest of line is a message, not parameters.
const MESSAGE_CODES: &[u16] = &[117, 118, 16];

/// Longest command part (before `;`) of a line, in bytes.
pub const MAX_LINE_BYTES: usize = 4096;

/// A heater a temperature applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heater {
    /// Hot end (`M104`, `M109`).
    Nozzle,
    /// Bed (`M140`, `M190`).
    Bed,
    /// Chamber (`M141`, `M191`).
    Chamber,
}

/// The highest temperature allowed per heater, °C. `None` means the cap is
/// unknown: any target above 0 is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct TempLimits {
    /// Nozzle.
    pub nozzle_c: Option<u16>,
    /// Bed.
    pub bed_c: Option<u16>,
    /// Chamber (no cap exists in v0 settings, so normally `None`).
    pub chamber_c: Option<u16>,
}

impl TempLimits {
    fn get(&self, heater: Heater) -> Option<u16> {
        match heater {
            Heater::Nozzle => self.nozzle_c,
            Heater::Bed => self.bed_c,
            Heater::Chamber => self.chamber_c,
        }
    }
}

/// The printer's motion limits where known, for Klipper's
/// `SET_VELOCITY_LIMIT` (ADR-0050). `None` = unknown: no limit of its own.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct MotionLimits {
    /// Highest `VELOCITY`, mm/s.
    pub max_velocity_mm_s: Option<f64>,
    /// Highest `ACCEL` and `ACCEL_TO_DECEL`, mm/s².
    pub max_accel_mm_s2: Option<f64>,
}

/// What the scan allows.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ScanPolicy {
    /// Temperature limits.
    pub limits: TempLimits,
    /// The user turned on raw G-code (`safety.raw_gcode_allowed`): the
    /// [`NEEDS_OPT_IN`] codes are allowed.
    pub opt_in: bool,
    /// Klipper extended commands and macros the person allowed by name
    /// (`safety.allowed_macros`), upper case.
    pub allowed_macros: Vec<String>,
    /// Motion limits for `SET_VELOCITY_LIMIT`.
    pub motion: MotionLimits,
}

impl ScanPolicy {
    /// The person's `safety.allowed_macros`, upper-cased for the
    /// case-insensitive comparison.
    pub fn with_allowed_macros<S: AsRef<str>>(mut self, names: &[S]) -> Self {
        self.allowed_macros = names
            .iter()
            .map(|n| n.as_ref().to_ascii_uppercase())
            .collect();
        self
    }
}

/// Why a line or a file failed.
#[derive(Clone, Debug, PartialEq)]
pub enum Violation {
    /// An [`ALWAYS_REFUSED`] code.
    AlwaysRefused {
        /// The M-code.
        code: u16,
    },
    /// A [`NEEDS_OPT_IN`] code without the opt-in.
    NeedsOptIn {
        /// The M-code.
        code: u16,
    },
    /// A temperature over its limit, or above 0 with the limit unknown.
    OverCap {
        /// The M-code.
        code: u16,
        /// Which heater.
        heater: Heater,
        /// Requested, °C.
        value_c: f64,
        /// Limit, °C (`None` = unknown).
        limit_c: Option<u16>,
    },
    /// A temperature that is not a plain number, or a material preset (`I`).
    UnreadableTemp {
        /// The M-code.
        code: u16,
    },
    /// A Klipper extended command or macro that is refused: not on the
    /// list and not allowed by the person, never allowed, outside its own
    /// limits, or not readable for sure (ADR-0050).
    ExtendedRefused {
        /// The command, upper case.
        command: String,
        /// Why.
        why: String,
    },
    /// A heater target in a Klipper extended command over its limit, or
    /// above 0 for a chamber or another heater, or with the cap unknown.
    ExtendedOverCap {
        /// The command, upper case.
        command: String,
        /// Which heater (a chamber or any heater that is not a nozzle or the
        /// bed is `Chamber`).
        heater: Heater,
        /// Requested, °C.
        value_c: f64,
        /// Limit, °C (`None` = unknown or none).
        limit_c: Option<u16>,
    },
    /// A temperature in a Klipper extended command that is missing or not a
    /// plain number.
    ExtendedUnreadableTemp {
        /// The command, upper case.
        command: String,
        /// The parameter.
        key: String,
    },
    /// A command part over [`MAX_LINE_BYTES`].
    LineTooLong,
    /// The reader failed.
    ReadError,
    /// The file's SHA-256 is not the expected one.
    HashMismatch,
}

impl Violation {
    /// `true` for a temperature problem (over a cap or unreadable).
    pub fn is_temperature(&self) -> bool {
        matches!(
            self,
            Violation::OverCap { .. }
                | Violation::UnreadableTemp { .. }
                | Violation::ExtendedOverCap { .. }
                | Violation::ExtendedUnreadableTemp { .. }
        )
    }
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Violation::AlwaysRefused { code } => write!(f, "M{code} is never allowed"),
            Violation::NeedsOptIn { code } => {
                write!(f, "M{code} needs raw G-code turned on for this printer")
            }
            Violation::OverCap {
                code,
                heater,
                value_c,
                limit_c: Some(limit),
            } => write!(f, "M{code}: {heater:?} {value_c} °C is over {limit} °C"),
            Violation::OverCap {
                code,
                heater,
                value_c,
                limit_c: None,
            } => write!(f, "M{code}: {heater:?} {value_c} °C with the cap unknown"),
            Violation::UnreadableTemp { code } => {
                write!(f, "M{code}: temperature is not a plain number")
            }
            Violation::ExtendedRefused { command, why } => {
                write!(f, "{command} is refused: {why}")
            }
            Violation::ExtendedOverCap {
                command,
                heater,
                value_c,
                limit_c: Some(limit),
            } => write!(f, "{command}: {heater:?} {value_c} °C is over {limit} °C"),
            Violation::ExtendedOverCap {
                command,
                heater: Heater::Chamber,
                value_c,
                limit_c: None,
            } => write!(
                f,
                "{command}: {value_c} °C for a chamber or another heater is refused"
            ),
            Violation::ExtendedOverCap {
                command,
                heater,
                value_c,
                limit_c: None,
            } => write!(f, "{command}: {heater:?} {value_c} °C with the cap unknown"),
            Violation::ExtendedUnreadableTemp { command, key } => {
                write!(f, "{command}: {key} is missing or not a plain number")
            }
            Violation::LineTooLong => write!(f, "line over {MAX_LINE_BYTES} bytes"),
            Violation::ReadError => f.write_str("the job file could not be read"),
            Violation::HashMismatch => f.write_str("the job file's SHA-256 does not match"),
        }
    }
}

/// A failed scan: the violation and the 1-based line it is on (`0` when it
/// is about the whole file).
#[derive(Clone, Debug, PartialEq)]
pub struct ScanError {
    /// 1-based line number, or 0.
    pub line: u64,
    /// What failed.
    pub violation: Violation,
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            write!(f, "G-code scan: {}", self.violation)
        } else {
            write!(f, "G-code scan, line {}: {}", self.line, self.violation)
        }
    }
}

impl std::error::Error for ScanError {}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Scan a whole job file from `reader`: every line passes [`check_line`] and
/// the SHA-256 of every byte equals `expected`. Lines end at LF or CR (the
/// firmware ends a line at either).
pub fn scan_file<R: Read + ?Sized>(
    reader: &mut R,
    expected: &Sha256Hex,
    policy: &ScanPolicy,
) -> Result<(), ScanError> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut line_buf: Vec<u8> = Vec::with_capacity(256);
    let mut in_comment = false;
    // Klipper ends a line at LF only, so a CR inside a line joins what
    // Marlin reads as two lines: that whole line is checked too (a CR is
    // white space to Klipper).
    let mut lf_buf: Vec<u8> = Vec::with_capacity(256);
    let mut lf_comment = false;
    let mut after_cr = false;
    let mut interior_cr = false;
    let mut lf_line_no: u64 = 1;
    let mut line_no: u64 = 1;
    let fail = |line, violation| Err(ScanError { line, violation });
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return fail(0, Violation::ReadError),
        };
        hasher.update(&buf[..n]);
        for &byte in &buf[..n] {
            match byte {
                b'\n' => {
                    if interior_cr && let Err(v) = check_line(&lf_buf, policy) {
                        return fail(lf_line_no, v);
                    }
                    lf_buf.clear();
                    lf_comment = false;
                    after_cr = false;
                    interior_cr = false;
                    lf_line_no = line_no + 1;
                }
                b'\r' => after_cr = true,
                _ => {
                    if after_cr {
                        interior_cr = true;
                    }
                    if !lf_comment {
                        if byte == b';' {
                            lf_comment = true;
                        } else if lf_buf.len() >= MAX_LINE_BYTES {
                            return fail(lf_line_no, Violation::LineTooLong);
                        } else {
                            if after_cr && !lf_buf.is_empty() {
                                lf_buf.push(b'\r');
                            }
                            lf_buf.push(byte);
                        }
                    }
                    after_cr = false;
                }
            }
            match byte {
                b'\n' | b'\r' => {
                    if let Err(v) = check_line(&line_buf, policy) {
                        return fail(line_no, v);
                    }
                    line_buf.clear();
                    in_comment = false;
                    line_no += 1;
                }
                _ if in_comment => {}
                b';' => in_comment = true,
                _ => {
                    if line_buf.len() >= MAX_LINE_BYTES {
                        return fail(line_no, Violation::LineTooLong);
                    }
                    line_buf.push(byte);
                }
            }
        }
    }
    if let Err(v) = check_line(&line_buf, policy) {
        return fail(line_no, v);
    }
    if interior_cr && let Err(v) = check_line(&lf_buf, policy) {
        return fail(lf_line_no, v);
    }
    if hex(&hasher.finalize()) != expected.as_str() {
        return fail(0, Violation::HashMismatch);
    }
    Ok(())
}

/// One command (a `G` or `M` code and its parameters) being read.
struct Segment {
    code: u16,
    /// M303 only: its target and its `E` (heater) value, checked at the end.
    autotune_target: Option<f64>,
    autotune_heater: Option<f64>,
}

fn temp_heater(code: u16) -> Option<Heater> {
    match code {
        104 | 109 => Some(Heater::Nozzle),
        140 | 190 => Some(Heater::Bed),
        141 | 191 => Some(Heater::Chamber),
        _ => None,
    }
}

fn temp_params(code: u16) -> &'static [u8] {
    match code {
        104 | 109 => b"SRB",
        140 | 190 | 141 | 191 => b"SR",
        _ => b"",
    }
}

fn is_separator(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'(' | b')' | b'*' | b'\r' | b'\n' | 0)
}

/// A plain decimal: `[+-]? (digits [. digits*] | . digits)`.
pub(crate) fn plain_decimal(s: &[u8]) -> Option<f64> {
    let digits = s
        .strip_prefix(b"+")
        .or_else(|| s.strip_prefix(b"-"))
        .unwrap_or(s);
    let mut seen_digit = false;
    let mut seen_dot = false;
    for &c in digits {
        match c {
            b'0'..=b'9' => seen_digit = true,
            b'.' if !seen_dot => seen_dot = true,
            _ => return None,
        }
    }
    if !seen_digit {
        return None;
    }
    std::str::from_utf8(s).ok()?.parse().ok()
}

/// `value` against `heater`'s limit: `Err` with the limit when it is over
/// it, or above 0 with the limit unknown.
pub(crate) fn check_temp_value(
    heater: Heater,
    value: f64,
    policy: &ScanPolicy,
) -> Result<(), Option<u16>> {
    let limit = policy.limits.get(heater);
    let over = match limit {
        Some(limit) => value > f64::from(limit),
        None => value > 0.0,
    };
    if over || !value.is_finite() {
        Err(limit)
    } else {
        Ok(())
    }
}

fn check_temp(code: u16, heater: Heater, value: f64, policy: &ScanPolicy) -> Result<(), Violation> {
    if !value.is_finite() {
        return Err(Violation::UnreadableTemp { code });
    }
    check_temp_value(heater, value, policy).map_err(|limit_c| Violation::OverCap {
        code,
        heater,
        value_c: value,
        limit_c,
    })
}

fn finish(segment: Option<Segment>, policy: &ScanPolicy) -> Result<(), Violation> {
    let Some(segment) = segment else {
        return Ok(());
    };
    if segment.code == 303
        && let Some(target) = segment.autotune_target
    {
        // Marlin: E-1 is the bed, E-2 the chamber, anything else a hot end.
        let heater = match segment.autotune_heater {
            Some(-1.0) => Heater::Bed,
            Some(-2.0) => Heater::Chamber,
            _ => Heater::Nozzle,
        };
        check_temp(303, heater, target, policy)?;
    }
    Ok(())
}

fn check_code(code: u16, policy: &ScanPolicy) -> Result<(), Violation> {
    if ALWAYS_REFUSED.contains(&code) {
        Err(Violation::AlwaysRefused { code })
    } else if NEEDS_OPT_IN.contains(&code) && !policy.opt_in {
        Err(Violation::NeedsOptIn { code })
    } else {
        Ok(())
    }
}

/// Check one line (its text after `;` is a comment and is ignored). Every
/// `G` and `M` code on the line is checked, so a second command on a line
/// cannot hide. A line that is a Klipper extended command or macro is
/// checked by its own rules instead (ADR-0050).
pub fn check_line(line: &[u8], policy: &ScanPolicy) -> Result<(), Violation> {
    let end = line.iter().position(|&c| c == b';').unwrap_or(line.len());
    if end > MAX_LINE_BYTES {
        return Err(Violation::LineTooLong);
    }
    match klipper::read(&line[..end]) {
        klipper::Line::Traditional => {}
        klipper::Line::Extended { name, params } => return klipper::check(&name, &params, policy),
        klipper::Line::Unreadable { name, why } => {
            return Err(Violation::ExtendedRefused {
                command: name,
                why: why.into(),
            });
        }
    }
    // Upper case the way Klipper does (Unicode: `ſ` is `S`), so no letter
    // Klipper reads is skipped here.
    let text: Vec<u8> = String::from_utf8_lossy(&line[..end])
        .to_uppercase()
        .into_bytes();
    let n = text.len();
    let mut i = 0;
    let mut segment: Option<Segment> = None;
    while i < n {
        let c = text[i];
        if !c.is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        i += 1;
        if c == b'G' || c == b'M' {
            // A code may have spaces after its letter (Marlin skips them).
            let mut j = i;
            while j < n && matches!(text[j], b' ' | b'\t') {
                j += 1;
            }
            let start = j;
            let mut number: u32 = 0;
            while j < n && text[j].is_ascii_digit() {
                number = number
                    .saturating_mul(10)
                    .saturating_add(u32::from(text[j] - b'0'));
                j += 1;
            }
            if j > start {
                // Sub-code (`M500.1`): same family.
                if j < n && text[j] == b'.' {
                    j += 1;
                    while j < n && text[j].is_ascii_digit() {
                        j += 1;
                    }
                }
                i = j;
                finish(segment.take(), policy)?;
                if c == b'G' {
                    segment = Some(Segment {
                        code: u16::MAX,
                        autotune_target: None,
                        autotune_heater: None,
                    });
                    continue;
                }
                let code = u16::try_from(number).unwrap_or(u16::MAX);
                check_code(code, policy)?;
                if MESSAGE_CODES.contains(&code) {
                    return Ok(());
                }
                segment = Some(Segment {
                    code,
                    autotune_target: None,
                    autotune_heater: None,
                });
                continue;
            }
            // A bare `G` or `M` with no number: not a code; read on.
            continue;
        }
        // A parameter: its raw value runs to the next separator.
        let raw_start = i;
        let mut raw_end = i;
        while raw_end < n && !is_separator(text[raw_end]) {
            raw_end += 1;
        }
        // Its numeric part, for the spaceless form (`G1X10Y10`).
        let mut num_end = i;
        while num_end < n && matches!(text[num_end], b'0'..=b'9' | b'.' | b'+' | b'-') {
            num_end += 1;
        }
        let Some(seg) = segment.as_mut() else {
            i = num_end;
            continue;
        };
        let code = seg.code;
        if let Some(heater) = temp_heater(code) {
            if c == b'I' {
                // A material preset: the temperature is not in the file.
                return Err(Violation::UnreadableTemp { code });
            }
            if temp_params(code).contains(&c) {
                let value = plain_decimal(&text[raw_start..raw_end])
                    .ok_or(Violation::UnreadableTemp { code })?;
                check_temp(code, heater, value, policy)?;
                i = raw_end;
                continue;
            }
        } else if code == 303 && (c == b'S' || c == b'E') {
            let value = plain_decimal(&text[raw_start..raw_end])
                .ok_or(Violation::UnreadableTemp { code })?;
            if c == b'S' {
                seg.autotune_target = Some(value);
            } else {
                seg.autotune_heater = Some(value);
            }
            i = raw_end;
            continue;
        }
        i = num_end;
    }
    finish(segment, policy)
}

#[cfg(test)]
#[path = "scan_tests.rs"]
mod tests;
