//! Temperature reports (architecture part `marlin-temps`).
//!
//! Marlin reports temperatures in one format whether it answers `M105`
//! (`ok T:201.3 /200.0 B:60.1 /60.0 @:127 B@:0`), reports on its own after
//! `M155 S<seconds>` (the same without `ok`), or prints progress while it
//! waits for a heater (`M109`/`M190`, often with `W:<seconds>`). Each heater
//! is `<id>:<actual> /<target>`: `T` the active hotend, `T<n>` hotend `n` on
//! multi-hotend printers, `B` the bed, `C` the chamber. Power (`@:`, `B@:`)
//! and the wait counter (`W:`) are ignored.
//!
//! The driver asks for automatic reports (`M155`) when the firmware's `M115`
//! says `Cap:AUTOREPORT_TEMP:1` and otherwise polls with `M105`.

use refab_driver::{Heater, Temperature};

/// One heater in a report. `target_c` is `None` when the report leaves the
/// target out (some wait-for-temperature lines do).
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub heater: Heater,
    pub actual_c: f32,
    pub target_c: Option<f32>,
}

/// The heater readings in a line, or `None` if the line is not a
/// temperature report.
pub fn parse_report(line: &str) -> Option<Vec<Reading>> {
    let body = line.trim();
    let body = body.strip_prefix("ok").unwrap_or(body);
    let tokens: Vec<&str> = body.split_whitespace().collect();
    let mut readings: Vec<Reading> = Vec::new();
    let mut bare_hotend: Option<Reading> = None;
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i];
        i += 1;
        let Some((id, value)) = token.split_once(':') else {
            continue;
        };
        let Some(heater) = heater_of(id) else {
            continue;
        };
        // `T:20.0 /0.0` or `T:20.0/0.0`.
        let (actual, mut target) = match value.split_once('/') {
            Some((a, t)) => (a, (!t.is_empty()).then_some(t)),
            None => (value, None),
        };
        if target.is_none()
            && let Some(next) = tokens.get(i)
            && let Some(t) = next.strip_prefix('/')
        {
            target = Some(t);
            i += 1;
        }
        let Ok(actual_c) = actual.parse::<f32>() else {
            continue;
        };
        if !actual_c.is_finite() {
            continue;
        }
        let target_c = target
            .and_then(|t| t.parse::<f32>().ok())
            .filter(|t| t.is_finite());
        let reading = Reading {
            heater: heater.0,
            actual_c,
            target_c,
        };
        if heater.1 {
            bare_hotend.get_or_insert(reading);
        } else if !readings.iter().any(|r| r.heater == reading.heater) {
            readings.push(reading);
        }
    }
    // A bare `T:` is the active hotend. On a multi-hotend printer the
    // report also lists `T0:`, `T1:`…, which win; otherwise `T:` is hotend 0.
    if let Some(t) = bare_hotend
        && !readings
            .iter()
            .any(|r| matches!(r.heater, Heater::Nozzle(_)))
    {
        readings.insert(0, t);
    }
    (!readings.is_empty()).then_some(readings)
}

/// Maps a report id to a heater; the flag is true for a bare `T`.
fn heater_of(id: &str) -> Option<(Heater, bool)> {
    match id {
        "T" => Some((Heater::Nozzle(0), true)),
        "B" => Some((Heater::Bed, false)),
        "C" => Some((Heater::Chamber, false)),
        _ => {
            let n = id.strip_prefix('T')?;
            if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some((Heater::Nozzle(n.parse().ok()?), false))
        }
    }
}

/// The latest known temperature of each heater. Reports that leave out a
/// target keep the last known one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Temps(Vec<Temperature>);

impl Temps {
    /// Merges a report in.
    pub fn update(&mut self, readings: &[Reading]) {
        for r in readings {
            match self.0.iter_mut().find(|t| t.heater == r.heater) {
                Some(t) => {
                    t.actual_c = r.actual_c;
                    if let Some(target) = r.target_c {
                        t.target_c = target;
                    }
                }
                None => self.0.push(Temperature {
                    heater: r.heater,
                    actual_c: r.actual_c,
                    target_c: r.target_c.unwrap_or(0.0),
                }),
            }
        }
    }

    pub fn current(&self) -> Vec<Temperature> {
        self.0.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(heater: Heater, actual_c: f32, target_c: Option<f32>) -> Reading {
        Reading {
            heater,
            actual_c,
            target_c,
        }
    }

    #[test]
    fn m105_reply_single_hotend() {
        let r = parse_report("ok T:201.30 /200.00 B:60.10 /60.00 @:127 B@:0").unwrap();
        assert_eq!(
            r,
            vec![
                reading(Heater::Nozzle(0), 201.3, Some(200.0)),
                reading(Heater::Bed, 60.1, Some(60.0)),
            ]
        );
    }

    #[test]
    fn autoreport_line_without_ok_and_chamber() {
        let r = parse_report(" T:22.0 /0.0 B:21.5 /0.0 C:25.0 /40.0 @:0 B@:0").unwrap();
        assert_eq!(r.len(), 3);
        assert_eq!(r[2], reading(Heater::Chamber, 25.0, Some(40.0)));
    }

    #[test]
    fn multi_hotend_report_prefers_numbered_hotends() {
        let r = parse_report(
            "ok T:210.0 /210.0 B:60.0 /60.0 T0:210.0 /210.0 T1:25.0 /0.0 @:0 B@:0 @0:0 @1:0",
        )
        .unwrap();
        assert_eq!(
            r,
            vec![
                reading(Heater::Bed, 60.0, Some(60.0)),
                reading(Heater::Nozzle(0), 210.0, Some(210.0)),
                reading(Heater::Nozzle(1), 25.0, Some(0.0)),
            ]
        );
    }

    #[test]
    fn wait_line_and_compact_forms() {
        // While waiting for a heater some builds leave the target out.
        let r = parse_report(" T:150.21 E:0 W:?").unwrap();
        assert_eq!(r, vec![reading(Heater::Nozzle(0), 150.21, None)]);
        let r = parse_report("T:180.5/200.0 B:55.0/60.0 W:3").unwrap();
        assert_eq!(r[0], reading(Heater::Nozzle(0), 180.5, Some(200.0)));
        assert_eq!(r[1], reading(Heater::Bed, 55.0, Some(60.0)));
    }

    #[test]
    fn non_reports_are_none() {
        assert_eq!(parse_report("ok"), None);
        assert_eq!(parse_report("ok N12 P15 B3"), None);
        assert_eq!(parse_report("echo:busy: processing"), None);
        assert_eq!(parse_report("X:0.00 Y:0.00 Z:0.00 E:0.00"), None);
        assert_eq!(parse_report("T:abc /0"), None);
    }

    #[test]
    fn merging_keeps_last_target() {
        let mut t = Temps::default();
        t.update(&parse_report("T:20.0 /200.0 B:20.0 /60.0").unwrap());
        t.update(&parse_report("T:150.0 W:?").unwrap());
        let cur = t.current();
        assert_eq!(cur[0].actual_c, 150.0);
        assert_eq!(cur[0].target_c, 200.0);
        assert_eq!(cur[1].heater, Heater::Bed);
    }
}
