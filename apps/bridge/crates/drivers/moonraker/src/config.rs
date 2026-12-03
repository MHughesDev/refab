//! The driver's settings (timeouts and the defaults used where Klipper's
//! configuration cannot be read).

use std::time::Duration;

use refab_driver::BuildVolume;

/// Moonraker's default port.
pub const DEFAULT_PORT: u16 = 7125;

/// Moonraker driver settings. The defaults are the spec's.
#[derive(Clone, Debug, PartialEq)]
pub struct MoonrakerConfig {
    /// One HTTP request and its answer (an upload gets more, from the
    /// transport's own rule).
    pub request_timeout: Duration,
    /// An upload gets `request_timeout` plus one second per this many
    /// bytes (half the network transport's rate, so its own limit, with
    /// its clearer error, comes first).
    pub upload_bytes_per_second: u64,
    /// `printer/gcode/script` (typed controls, raw lines): Moonraker answers
    /// only when the commands have finished, and homing takes a while.
    pub gcode_timeout: Duration,
    /// The emergency stop over HTTP, before it is sent over the WebSocket.
    pub estop_timeout: Duration,
    /// The WebSocket subscription's answer at connect.
    pub subscribe_timeout: Duration,
    /// A job that has not started this long after `start_job` fails.
    pub start_timeout: Duration,
    /// How often the connection task checks its deadlines.
    pub tick: Duration,
    /// Used when Klipper's configuration cannot be read.
    pub default_build_volume: BuildVolume,
    pub default_nozzle_max_c: f32,
    pub default_bed_max_c: f32,
    /// Whether `send_gcode` may be used at all (`Capabilities::
    /// supports_raw_gcode`). Whether the user allows it is the gate's call.
    pub supports_raw_gcode: bool,
}

impl Default for MoonrakerConfig {
    fn default() -> Self {
        MoonrakerConfig {
            request_timeout: Duration::from_secs(30),
            upload_bytes_per_second: 128 * 1024,
            gcode_timeout: Duration::from_secs(120),
            estop_timeout: Duration::from_millis(1500),
            subscribe_timeout: Duration::from_secs(10),
            start_timeout: Duration::from_secs(30),
            tick: Duration::from_secs(1),
            default_build_volume: BuildVolume {
                x_mm: 220.0,
                y_mm: 220.0,
                z_mm: 250.0,
            },
            default_nozzle_max_c: 250.0,
            default_bed_max_c: 100.0,
            supports_raw_gcode: true,
        }
    }
}
