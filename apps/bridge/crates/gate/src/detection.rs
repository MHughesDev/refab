//! The read-only queries the bridge may send a printer outside a job, to
//! learn what it can tell about itself (ADR-0033; spec
//! `printer-driver-interface.md`, "Detection").
//!
//! Detection is not a command from the server: the bridge core runs it on
//! its own after connecting, and every query passes [`check_query`] before
//! the driver sends it. The rule is strict:
//! - only the exact lines in [`DETECTION_QUERIES`], byte for byte (no
//!   parameters, no comments, no line numbers, no other case or spacing),
//!   so nothing that writes the EEPROM (`M500`, `M502`), levels (`G29`),
//!   changes levelling (`M420 S1`), sets an offset (`M851 Z…`), moves or
//!   heats can pass;
//! - only while the printer is idle and no job is active.
//!
//! Pure, like the rest of the gate.

use std::fmt;

use refab_protocol::events::PrinterState;

/// Every query detection may send, exactly as sent. Each one only reads:
/// - `M115`: firmware and capabilities report;
/// - `M503`: report the settings in memory (without `S0`/`C`, which are
///   not needed);
/// - `M420 V`: report the levelling state and mesh (`V` alone never turns
///   levelling on or off, unlike `S`).
pub const DETECTION_QUERIES: &[&str] = &["M115", "M503", "M420 V"];

/// Every line a printer query (`printer.query`) may make the serial
/// driver send, exactly as sent, one per query name: `M115` (firmware),
/// `M114` (position), `M119` (endstops), `M105` (temperatures), `M503`
/// (settings), `M420 V` (levelling and mesh). Each one only reads.
pub const PRINTER_QUERY_LINES: &[&str] = &["M115", "M114", "M119", "M105", "M503", "M420 V"];

/// May a printer query send `line` to a printer in `state`? Only a line of
/// [`PRINTER_QUERY_LINES`], byte for byte, and only while the printer is
/// idle or paused (a paused job may be on it).
pub fn check_printer_query(line: &str, state: Option<&PrinterState>) -> Result<(), QueryRefusal> {
    if !PRINTER_QUERY_LINES.contains(&line) {
        return Err(QueryRefusal::NotAQuery(line.to_owned()));
    }
    match state {
        Some(PrinterState::Idle | PrinterState::Paused { .. }) => Ok(()),
        _ => Err(QueryRefusal::PrinterNotIdle),
    }
}

/// A printer state's name for people: `idle`, `printing`, `in error (code)` …
pub(crate) fn state_name(state: &PrinterState) -> String {
    match state {
        PrinterState::Offline => "offline".into(),
        PrinterState::Idle => "idle".into(),
        PrinterState::Preparing => "preparing".into(),
        PrinterState::Printing => "printing".into(),
        PrinterState::Paused { .. } => "paused".into(),
        PrinterState::Finishing => "finishing".into(),
        PrinterState::Error { code, .. } => format!("in error ({code})"),
        PrinterState::Busy => "busy".into(),
    }
}

/// Why a detection query was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueryRefusal {
    /// The line is not one of [`DETECTION_QUERIES`].
    NotAQuery(String),
    /// The printer is not idle (or its state is unknown).
    PrinterNotIdle,
    /// A job is active on the printer.
    JobActive,
}

impl fmt::Display for QueryRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QueryRefusal::NotAQuery(line) => {
                write!(f, "{line:?} is not a read-only detection query")
            }
            QueryRefusal::PrinterNotIdle => f.write_str("the printer is not idle"),
            QueryRefusal::JobActive => f.write_str("a job is active"),
        }
    }
}

impl std::error::Error for QueryRefusal {}

/// May detection send `line` to a printer in `state`, with or without an
/// active job? The line is checked first, so a line that is not a query is
/// refused as such in every state.
pub fn check_query(
    line: &str,
    state: Option<&PrinterState>,
    job_active: bool,
) -> Result<(), QueryRefusal> {
    if !DETECTION_QUERIES.contains(&line) {
        return Err(QueryRefusal::NotAQuery(line.to_owned()));
    }
    if job_active {
        return Err(QueryRefusal::JobActive);
    }
    match state {
        Some(PrinterState::Idle) => Ok(()),
        _ => Err(QueryRefusal::PrinterNotIdle),
    }
}

#[cfg(test)]
mod tests {
    use refab_protocol::events::PauseReason;

    use super::*;

    const IDLE: Option<&PrinterState> = Some(&PrinterState::Idle);

    fn refused(line: &str) {
        assert_eq!(
            check_query(line, IDLE, false),
            Err(QueryRefusal::NotAQuery(line.to_owned())),
            "{line:?} must be refused"
        );
    }

    /// The gate lets through exactly `M115`, `M503` and `M420 V`, only when
    /// the printer is idle and no job is active, and nothing else.
    #[test]
    fn gate_allows_only_listed_queries_outside_a_job() {
        // Allowed: each listed query, idle, no job.
        for q in DETECTION_QUERIES {
            assert_eq!(check_query(q, IDLE, false), Ok(()), "{q}");
        }
        assert_eq!(DETECTION_QUERIES, &["M115", "M503", "M420 V"]);

        // Refused: every state but idle, and unknown.
        let paused = PrinterState::Paused {
            reason: PauseReason::Command,
        };
        let error = PrinterState::Error {
            code: "firmware".into(),
            message: "halted".into(),
        };
        for state in [
            None,
            Some(&PrinterState::Offline),
            Some(&PrinterState::Preparing),
            Some(&PrinterState::Printing),
            Some(&paused),
            Some(&PrinterState::Finishing),
            Some(&error),
            Some(&PrinterState::Busy),
        ] {
            for q in DETECTION_QUERIES {
                assert_eq!(
                    check_query(q, state, false),
                    Err(QueryRefusal::PrinterNotIdle),
                    "{q} in {state:?}"
                );
            }
        }

        // Refused: a job is active, even if the printer reads idle.
        for q in DETECTION_QUERIES {
            assert_eq!(check_query(q, IDLE, true), Err(QueryRefusal::JobActive));
        }
        // A line that is not a query is refused as such, whatever the state.
        assert_eq!(
            check_query("M500", Some(&PrinterState::Printing), true),
            Err(QueryRefusal::NotAQuery("M500".into()))
        );
    }

    #[test]
    fn refuses_eeprom_writes() {
        // Save, restore and factory-reset the EEPROM.
        for line in ["M500", "M501", "M502", "M502 ", "M500\nM115"] {
            refused(line);
        }
    }

    #[test]
    fn refuses_levelling_commands() {
        for line in [
            "G29",
            "G29 P1",
            "G29 S3",
            "G29 T",
            "G26",
            "M420",
            "M420 S1",
            "M420 S0",
            "M420 S1 Z10",
            "M420 Z10",
            "M420 V S1",
            "M420 V1",
            "M420 C",
            "M420 L1",
            "M421 I0 J0 Z0.1",
        ] {
            refused(line);
        }
    }

    #[test]
    fn refuses_probe_offset_writes() {
        for line in [
            "M851",
            "M851 Z-1",
            "M851 Z-1.5",
            "M851 X-44 Y-6",
            "M851 Z+1",
        ] {
            refused(line);
        }
    }

    #[test]
    fn refuses_report_variants() {
        // `M503 S0` and `M503 C` change the report; only the bare query is listed.
        for line in [
            "M503 S0", "M503 C", "M503 S1", "M115 S1", "M1150", "M5030", "M11",
        ] {
            refused(line);
        }
    }

    #[test]
    fn refuses_other_spellings_of_the_queries() {
        for line in [
            "m115",
            "m503",
            "m420 v",
            "M420 v",
            "M420  V",
            "M420V",
            " M115",
            "M115 ",
            "M115\n",
            "M115\r",
            "M503\t",
            "M115 ; ask",
            ";M115",
            "N1 M115*39",
            "M115*39",
            "M0115",
            "M503\0",
        ] {
            refused(line);
        }
    }

    #[test]
    fn refuses_moves_heats_and_controls() {
        for line in [
            "",
            "G28",
            "G0 X10",
            "G1 Z5",
            "G91",
            "M104 S200",
            "M109 S200",
            "M140 S60",
            "M190 S60",
            "M106 S255",
            "M112",
            "M410",
            "M84",
            "M17",
            "M110 N0",
            "M155 S2",
            "M105",
            "M114",
            "M119",
            "M999",
            "M997",
            "M24",
            "M600",
            "M92 E93",
            "M203 X500",
            "M201 X500",
            "M301 P1",
            "M303 E0 S200 C8",
        ] {
            refused(line);
        }
    }
}
