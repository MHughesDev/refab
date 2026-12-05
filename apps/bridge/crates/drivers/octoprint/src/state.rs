//! OctoPrint's printer states onto the normalized [`PrinterState`] (spec:
//! printer-driver-interface › `octoprint` specifics › State), and one
//! normalized snapshot of what OctoPrint reports, from the push socket or
//! from polling.

use std::collections::BTreeMap;

use refab_driver::{Heater, PrinterState, Temperature, error_code};
use serde_json::Value;

use crate::api::{self, Flags, StateInfo};

/// Every state text OctoPrint reports that the driver maps by name.
pub const KNOWN_STATES: &[&str] = &[
    "Operational",
    "Starting",
    "Starting print from SD",
    "Starting to send file to SD",
    "Printing",
    "Printing from SD",
    "Sending file to SD",
    "Resuming",
    "Pausing",
    "Paused",
    "Finishing",
    "Cancelling",
    "Transferring file to SD",
    "Opening serial connection",
    "Detecting serial connection",
    "Detecting baudrate",
    "Connecting",
    "Offline",
    "Closed",
    "Error",
    "Offline after error",
    "Closed with error",
];

/// The message of `Error{code:"disconnected"}` when OctoPrint has no printer.
pub const NO_PRINTER: &str = "OctoPrint is connected to no printer";

/// Maps OctoPrint's state text (and flags, for texts it does not know and
/// for the error flag) to a normalized state. `error` is OctoPrint's error
/// text, if any.
pub fn map_state(text: &str, flags: &Flags, error: Option<&str>) -> PrinterState {
    let firmware = |fallback: &str| {
        let msg = error
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .unwrap_or(fallback);
        PrinterState::error(error_code::FIRMWARE, msg)
    };
    let text = text.trim();
    // "Error: <message>" is how some versions show an error.
    if let Some(rest) = text.strip_prefix("Error:") {
        return firmware(rest.trim());
    }
    match text {
        "Operational" if flags.error => firmware("OctoPrint reports a printer error"),
        "Operational" => PrinterState::Idle,
        "Starting" | "Starting print from SD" | "Starting to send file to SD" => {
            PrinterState::Preparing
        }
        "Printing" | "Printing from SD" | "Sending file to SD" | "Resuming" => {
            PrinterState::Printing
        }
        "Pausing" | "Paused" => PrinterState::Paused,
        "Finishing" => PrinterState::Finishing,
        "Cancelling"
        | "Transferring file to SD"
        | "Opening serial connection"
        | "Detecting serial connection"
        | "Detecting baudrate"
        | "Connecting" => PrinterState::Busy,
        "Offline" | "Closed" => PrinterState::error(error_code::DISCONNECTED, NO_PRINTER),
        "Error" | "Offline after error" | "Closed with error" => {
            firmware("OctoPrint reports a printer error")
        }
        _ => from_flags(flags, &firmware),
    }
}

fn from_flags(flags: &Flags, firmware: &dyn Fn(&str) -> PrinterState) -> PrinterState {
    if flags.error {
        firmware("OctoPrint reports a printer error")
    } else if flags.cancelling {
        PrinterState::Busy
    } else if flags.paused || flags.pausing {
        PrinterState::Paused
    } else if flags.finishing {
        PrinterState::Finishing
    } else if flags.printing || flags.resuming {
        PrinterState::Printing
    } else if flags.closed_or_error {
        PrinterState::error(error_code::DISCONNECTED, NO_PRINTER)
    } else if flags.operational && flags.ready {
        PrinterState::Idle
    } else {
        PrinterState::Busy
    }
}

/// Whether OctoPrint is cancelling (the job is ending, not by finishing).
pub fn is_cancelling(info: &StateInfo) -> bool {
    info.flags.cancelling || info.text.as_deref() == Some("Cancelling")
}

/// One normalized look at OctoPrint.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub state: PrinterState,
    /// OctoPrint said it is cancelling.
    pub cancelling: bool,
    pub temps: Vec<Temperature>,
    /// Job completion in percent, if a job is loaded.
    pub completion: Option<f32>,
    pub eta_s: Option<u64>,
    /// The loaded job's file (its path on OctoPrint), if any.
    pub file: Option<String>,
}

impl Snapshot {
    /// From OctoPrint's state, readings and job progress.
    pub fn new(
        info: &StateInfo,
        readings: &BTreeMap<String, Value>,
        job: &api::JobInfo,
        progress: &api::Progress,
    ) -> Self {
        let text = info.text.as_deref().unwrap_or("");
        Snapshot {
            state: map_state(text, &info.flags, info.error.as_deref()),
            cancelling: is_cancelling(info),
            temps: temperatures(readings),
            completion: progress
                .completion
                .filter(|c| c.is_finite())
                .map(|c| c.clamp(0.0, 100.0) as f32),
            eta_s: progress
                .print_time_left
                .filter(|t| t.is_finite() && *t >= 0.0)
                .map(|t| t as u64),
            file: job.file.path.clone().or_else(|| job.file.name.clone()),
        }
    }

    /// OctoPrint has no operational printer (`409` from `/api/printer`):
    /// the state comes from `/api/connection`'s text.
    pub fn without_printer(connection_state: Option<&str>) -> Self {
        let text = connection_state.unwrap_or("Closed");
        Snapshot {
            state: map_state(text, &Flags::default(), None),
            cancelling: false,
            temps: Vec::new(),
            completion: None,
            eta_s: None,
            file: None,
        }
    }
}

/// Heater readings (`tool0`, `bed`, `chamber`) as normalized temperatures.
/// A heater with no actual reading is left out.
pub fn temperatures(readings: &BTreeMap<String, Value>) -> Vec<Temperature> {
    let mut out = Vec::new();
    for (key, value) in readings {
        let Some(heater) = heater(key) else { continue };
        let Some(r) = api::reading(value) else {
            continue;
        };
        let Some(actual) = r.actual.filter(|a| a.is_finite()) else {
            continue;
        };
        out.push(Temperature {
            heater,
            actual_c: actual as f32,
            target_c: r.target.filter(|t| t.is_finite()).unwrap_or(0.0) as f32,
        });
    }
    out
}

/// `tool<n>` → nozzle n, `bed`, `chamber`.
pub fn heater(key: &str) -> Option<Heater> {
    match key {
        "bed" => Some(Heater::Bed),
        "chamber" => Some(Heater::Chamber),
        _ => key
            .strip_prefix("tool")
            .and_then(|n| n.parse::<u8>().ok())
            .map(Heater::Nozzle),
    }
}

/// The OctoPrint name of a heater (`tool<n>`, `bed`, `chamber`).
pub fn heater_key(h: Heater) -> String {
    match h {
        Heater::Nozzle(n) => format!("tool{n}"),
        Heater::Bed => "bed".into(),
        Heater::Chamber => "chamber".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags() -> Flags {
        Flags::default()
    }

    /// Required name (M2-03): every OctoPrint state maps, with a fault
    /// reason where it is one.
    #[test]
    fn octoprint_maps_every_state() {
        let f = flags();
        let want: &[(&str, PrinterState)] = &[
            ("Operational", PrinterState::Idle),
            ("Starting", PrinterState::Preparing),
            ("Starting print from SD", PrinterState::Preparing),
            ("Starting to send file to SD", PrinterState::Preparing),
            ("Printing", PrinterState::Printing),
            ("Printing from SD", PrinterState::Printing),
            ("Sending file to SD", PrinterState::Printing),
            ("Resuming", PrinterState::Printing),
            ("Pausing", PrinterState::Paused),
            ("Paused", PrinterState::Paused),
            ("Finishing", PrinterState::Finishing),
            ("Cancelling", PrinterState::Busy),
            ("Transferring file to SD", PrinterState::Busy),
            ("Opening serial connection", PrinterState::Busy),
            ("Detecting serial connection", PrinterState::Busy),
            ("Detecting baudrate", PrinterState::Busy),
            ("Connecting", PrinterState::Busy),
            (
                "Offline",
                PrinterState::error(error_code::DISCONNECTED, NO_PRINTER),
            ),
            (
                "Closed",
                PrinterState::error(error_code::DISCONNECTED, NO_PRINTER),
            ),
            (
                "Error",
                PrinterState::error(error_code::FIRMWARE, "OctoPrint reports a printer error"),
            ),
            (
                "Offline after error",
                PrinterState::error(error_code::FIRMWARE, "OctoPrint reports a printer error"),
            ),
            (
                "Closed with error",
                PrinterState::error(error_code::FIRMWARE, "OctoPrint reports a printer error"),
            ),
        ];
        assert_eq!(want.len(), KNOWN_STATES.len(), "a state is not tested");
        for (text, state) in want {
            assert!(KNOWN_STATES.contains(text), "{text} not in KNOWN_STATES");
            assert_eq!(&map_state(text, &f, None), state, "{text}");
        }
        // OctoPrint's error text becomes the message.
        assert_eq!(
            map_state("Error", &f, Some("Thermal Runaway, system stopped!")),
            PrinterState::error(error_code::FIRMWARE, "Thermal Runaway, system stopped!")
        );
        assert_eq!(
            map_state("Error: MINTEMP triggered", &f, None),
            PrinterState::error(error_code::FIRMWARE, "MINTEMP triggered")
        );
        // The error flag wins over "Operational".
        let err = Flags {
            operational: true,
            error: true,
            ..flags()
        };
        assert!(map_state("Operational", &err, None).is_error());
    }

    #[test]
    fn unknown_texts_fall_back_to_the_flags() {
        let s = |f: Flags| map_state("Some new state", &f, None);
        assert_eq!(
            s(Flags {
                printing: true,
                ..flags()
            }),
            PrinterState::Printing
        );
        assert_eq!(
            s(Flags {
                paused: true,
                ..flags()
            }),
            PrinterState::Paused
        );
        assert_eq!(
            s(Flags {
                operational: true,
                ready: true,
                ..flags()
            }),
            PrinterState::Idle
        );
        assert_eq!(
            s(Flags {
                closed_or_error: true,
                ..flags()
            }),
            PrinterState::error(error_code::DISCONNECTED, NO_PRINTER)
        );
        assert!(
            s(Flags {
                error: true,
                ..flags()
            })
            .is_error()
        );
        assert_eq!(s(flags()), PrinterState::Busy);
    }

    #[test]
    fn heaters_and_temperatures() {
        assert_eq!(heater("tool0"), Some(Heater::Nozzle(0)));
        assert_eq!(heater("tool1"), Some(Heater::Nozzle(1)));
        assert_eq!(heater("bed"), Some(Heater::Bed));
        assert_eq!(heater("chamber"), Some(Heater::Chamber));
        assert_eq!(heater("time"), None);
        assert_eq!(heater_key(Heater::Nozzle(2)), "tool2");
        let mut r = BTreeMap::new();
        r.insert("time".into(), serde_json::json!(1));
        r.insert(
            "tool0".into(),
            serde_json::json!({"actual": 200.5, "target": 200}),
        );
        r.insert(
            "bed".into(),
            serde_json::json!({"actual": null, "target": 60}),
        );
        let t = temperatures(&r);
        assert_eq!(
            t,
            vec![Temperature {
                heater: Heater::Nozzle(0),
                actual_c: 200.5,
                target_c: 200.0
            }]
        );
    }
}
