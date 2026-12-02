//! Driver settings.

use std::time::Duration;

use refab_driver::BuildVolume;

/// How the driver talks to one Marlin printer. The defaults suit a stock
/// Ender 3; the bridge core fills the printer-specific values (limits, build
/// volume) from the printer's settings.
#[derive(Clone, Debug, PartialEq)]
pub struct MarlinConfig {
    /// How long the driver waits for the `ok` to a line. Every `busy:`
    /// keepalive (and, while a heat-and-wait command such as `M109` runs,
    /// every temperature report) restarts the wait. Silence past it is the
    /// `timeout` error.
    pub reply_timeout: Duration,
    /// How long `connect` keeps trying to get the first `ok` (the board may
    /// be resetting after the port opened).
    pub connect_timeout: Duration,
    /// How often `connect` repeats `M110` while the printer has not answered.
    pub hello_interval: Duration,
    /// After the first `ok`, how long the line must stay quiet before
    /// capability detection starts (drains boot messages and the answers to
    /// repeated `M110`s).
    pub settle: Duration,
    /// Temperature report interval: `M155 S<seconds>` when the firmware
    /// reports on its own, otherwise how often `M105` is sent. Whole seconds,
    /// at least 1.
    pub temp_report_interval: Duration,
    /// How many sent lines are kept for `Resend:`.
    pub resend_window: usize,
    /// Marlin sends an `ok` after each `Resend:` request; that `ok` is not
    /// the answer to a line and is skipped.
    pub ok_after_resend: bool,
    /// Build volume when the firmware does not report it.
    pub build_volume: BuildVolume,
    /// The printer's own maximum hotend temperature (each hotend).
    pub nozzle_max_temp_c: f32,
    /// The printer's own maximum bed temperature; `None` if it has no bed
    /// heater.
    pub bed_max_temp_c: Option<f32>,
    /// The printer's own maximum chamber temperature; `None` if it has no
    /// chamber heater.
    pub chamber_max_temp_c: Option<f32>,
    /// Whether `send_gcode` may be used at all (`Capabilities::
    /// supports_raw_gcode`). Whether the user allows it is the safety gate's
    /// decision.
    pub supports_raw_gcode: bool,
}

impl Default for MarlinConfig {
    fn default() -> Self {
        MarlinConfig {
            reply_timeout: Duration::from_secs(30),
            connect_timeout: Duration::from_secs(15),
            hello_interval: Duration::from_secs(2),
            settle: Duration::from_millis(250),
            temp_report_interval: Duration::from_secs(2),
            resend_window: 32,
            ok_after_resend: true,
            // Ender 3 printable area (its bed is 235 mm, the printable
            // area is smaller).
            build_volume: BuildVolume {
                x_mm: 220.0,
                y_mm: 220.0,
                z_mm: 250.0,
            },
            // Stock Ender 3 limits, a margin below the firmware's own cut-off.
            nozzle_max_temp_c: 260.0,
            bed_max_temp_c: Some(110.0),
            chamber_max_temp_c: None,
            supports_raw_gcode: true,
        }
    }
}

impl MarlinConfig {
    /// The report interval in whole seconds (at least 1).
    pub fn temp_report_secs(&self) -> u64 {
        self.temp_report_interval.as_secs().max(1)
    }
}
