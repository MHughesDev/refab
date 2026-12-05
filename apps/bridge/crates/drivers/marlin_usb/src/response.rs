//! What the printer says: one received line, classified.
//!
//! Marlin answers every accepted line with `ok` (sometimes with more after
//! it: `ok T:…` for `M105`, `ok N12 P15 B3` with advanced ok). In between it
//! prints `Resend: <n>` (after a line it could not accept), `busy: …`
//! keepalives (architecture part `marlin-busy`), temperature reports,
//! `//action:` host actions, `Error:` lines, `echo:` lines and, after a reset,
//! `start`.

use refab_driver::Heater;

use crate::actions::HostAction;
use crate::temps::{self, Reading};

/// One received line, classified.
#[derive(Clone, Debug, PartialEq)]
pub enum Incoming {
    /// `ok`, with whatever followed it (`T:…`, `N12 P15 B3`), trimmed.
    Ok(String),
    /// `Resend: <n>` (or `rs <n>`): send again from line `n`.
    Resend(u32),
    /// `busy: processing`, `echo:busy: paused for user` …: the printer is
    /// alive and still working on the current line.
    Busy(String),
    /// A temperature report on its own line.
    Temperatures(Vec<Reading>),
    /// `//action:…`.
    Action(HostAction),
    /// `Error:…` (the text after the prefix), classified.
    Error(PrinterErrorKind, String),
    /// `start`: the firmware (re)started.
    Start,
    /// `echo:` lines and anything else.
    Other(String),
}

/// What an `Error:` line means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrinterErrorKind {
    /// A framing complaint that comes with a `Resend:` (checksum mismatch,
    /// wrong line number, missing checksum or number). Handled by the resend.
    Framing,
    /// The firmware has halted (`kill()`); only a reset brings it back.
    Halted,
    /// A heater problem (heating failed, thermal runaway, MINTEMP/MAXTEMP).
    /// Marlin halts right after most of these, with a separate line.
    Thermal(Option<Heater>),
    /// Anything else the printer calls an error.
    Other,
}

/// Classifies one line (without its line ending).
pub fn classify(line: &str) -> Incoming {
    let trimmed = line.trim();
    if trimmed == "ok" || trimmed.starts_with("ok ") {
        return Incoming::Ok(trimmed[2..].trim().to_owned());
    }
    if let Some(n) = resend_number(trimmed) {
        return Incoming::Resend(n);
    }
    if let Some(action) = HostAction::from_line(trimmed) {
        return Incoming::Action(action);
    }
    let unprefixed = trimmed
        .strip_prefix("echo:")
        .unwrap_or(trimmed)
        .trim_start();
    if unprefixed.starts_with("busy:") {
        return Incoming::Busy(unprefixed.to_owned());
    }
    if let Some(text) = error_text(trimmed) {
        let kind = classify_error(text);
        return Incoming::Error(kind, text.to_owned());
    }
    if trimmed == "start" {
        return Incoming::Start;
    }
    if let Some(readings) = temperature_line(trimmed) {
        return Incoming::Temperatures(readings);
    }
    Incoming::Other(trimmed.to_owned())
}

/// A standalone temperature report starts with a heater id (`T:`, `B:`,
/// `T0:`), so `echo:` lines that merely contain `T:` are not mistaken for one.
fn temperature_line(line: &str) -> Option<Vec<Reading>> {
    let first = line.split_whitespace().next()?;
    let (id, _) = first.split_once(':')?;
    let is_heater = matches!(id, "T" | "B" | "C")
        || id
            .strip_prefix('T')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    if !is_heater {
        return None;
    }
    temps::parse_report(line)
}

fn resend_number(line: &str) -> Option<u32> {
    let lower = line.to_ascii_lowercase();
    let rest = if let Some(r) = lower.strip_prefix("resend:") {
        r
    } else {
        lower.strip_prefix("rs ")?
    };
    let rest = rest.trim().trim_start_matches('n');
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn error_text(line: &str) -> Option<&str> {
    for prefix in ["Error:", "error:", "ERROR:", "!!"] {
        if let Some(rest) = line.strip_prefix(prefix) {
            return Some(rest.trim());
        }
    }
    None
}

fn classify_error(text: &str) -> PrinterErrorKind {
    let lower = text.to_ascii_lowercase();
    let framing = [
        "checksum mismatch",
        "line number is not last line number",
        "no checksum with line number",
        "no line number with checksum",
        "format error",
    ];
    if framing.iter().any(|f| lower.contains(f)) {
        return PrinterErrorKind::Framing;
    }
    if lower.contains("printer halted") || lower.contains("kill() called") {
        return PrinterErrorKind::Halted;
    }
    let thermal = [
        "thermal runaway",
        "heating failed",
        "mintemp",
        "maxtemp",
        "thermal malfunction",
        "temp sensor",
    ];
    if thermal.iter().any(|t| lower.contains(t)) {
        return PrinterErrorKind::Thermal(heater_in(&lower));
    }
    PrinterErrorKind::Other
}

/// The heater an error names (`Heater_ID: 0`, `Heater_ID: bed`, `E1`, `bed`).
fn heater_in(lower: &str) -> Option<Heater> {
    if let Some(idx) = lower.find("heater_id:") {
        let id = lower[idx + "heater_id:".len()..]
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_matches(|c: char| !c.is_ascii_alphanumeric());
        if let Ok(n) = id.parse::<u8>() {
            return Some(Heater::Nozzle(n));
        }
        if id == "bed" {
            return Some(Heater::Bed);
        }
        if id == "chamber" {
            return Some(Heater::Chamber);
        }
    }
    if lower.contains("bed") {
        return Some(Heater::Bed);
    }
    if lower.contains("chamber") {
        return Some(Heater::Chamber);
    }
    for word in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
        if let Some(n) = word.strip_prefix('e')
            && !n.is_empty()
            && let Ok(n) = n.parse::<u8>()
        {
            return Some(Heater::Nozzle(n));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ok_variants() {
        assert_eq!(classify("ok"), Incoming::Ok(String::new()));
        assert_eq!(classify("ok\r"), Incoming::Ok(String::new()));
        assert_eq!(classify("ok N12 P15 B3"), Incoming::Ok("N12 P15 B3".into()));
        assert_eq!(
            classify("ok T:20.0 /0.0 B:20.0 /0.0 @:0 B@:0"),
            Incoming::Ok("T:20.0 /0.0 B:20.0 /0.0 @:0 B@:0".into())
        );
        assert!(matches!(classify("okay"), Incoming::Other(_)));
    }

    #[test]
    fn resend_variants() {
        assert_eq!(classify("Resend: 5"), Incoming::Resend(5));
        assert_eq!(classify("Resend:17"), Incoming::Resend(17));
        assert_eq!(classify("rs N9"), Incoming::Resend(9));
        assert_eq!(classify("rs 3"), Incoming::Resend(3));
        assert!(matches!(classify("Resend: x"), Incoming::Other(_)));
    }

    #[test]
    fn busy_variants() {
        assert!(matches!(
            classify("echo:busy: processing"),
            Incoming::Busy(_)
        ));
        assert!(matches!(classify("busy: processing"), Incoming::Busy(_)));
        assert!(matches!(
            classify("echo:busy: paused for user"),
            Incoming::Busy(_)
        ));
    }

    #[test]
    fn errors_are_classified() {
        assert_eq!(
            classify("Error:checksum mismatch, Last Line: 4"),
            Incoming::Error(
                PrinterErrorKind::Framing,
                "checksum mismatch, Last Line: 4".into()
            )
        );
        assert!(matches!(
            classify("Error:Line Number is not Last Line Number+1, Last Line: 4"),
            Incoming::Error(PrinterErrorKind::Framing, _)
        ));
        assert!(matches!(
            classify("Error:Printer halted. kill() called!"),
            Incoming::Error(PrinterErrorKind::Halted, _)
        ));
        assert!(matches!(
            classify("Error:Heating failed, system stopped! Heater_ID: 0"),
            Incoming::Error(PrinterErrorKind::Thermal(Some(Heater::Nozzle(0))), _)
        ));
        assert!(matches!(
            classify("Error:Thermal Runaway, system stopped! Heater_ID: bed"),
            Incoming::Error(PrinterErrorKind::Thermal(Some(Heater::Bed)), _)
        ));
        assert!(matches!(
            classify("Error:MINTEMP triggered, system stopped! Heater_ID: 1"),
            Incoming::Error(PrinterErrorKind::Thermal(Some(Heater::Nozzle(1))), _)
        ));
        assert!(matches!(
            classify("Error:Probing Failed"),
            Incoming::Error(PrinterErrorKind::Other, _)
        ));
    }

    #[test]
    fn other_lines() {
        assert_eq!(classify("start"), Incoming::Start);
        assert!(matches!(
            classify("//action:pause"),
            Incoming::Action(HostAction::Pause { .. })
        ));
        assert!(matches!(
            classify(" T:20.0 /0.0 B:20.0 /0.0 @:0 B@:0"),
            Incoming::Temperatures(_)
        ));
        assert!(matches!(
            classify("echo:Unknown command: \"M155 S2\""),
            Incoming::Other(_)
        ));
        assert!(matches!(
            classify("echo:  M92 X80.00 Y80.00 Z400.00 E93.00"),
            Incoming::Other(_)
        ));
        assert!(matches!(
            classify("FIRMWARE_NAME:Marlin 2.0"),
            Incoming::Other(_)
        ));
    }
}
