//! The driver's settings (timeouts and the defaults used where Klipper's
//! configuration cannot be read).

use std::sync::{Arc, RwLock};
use std::time::Duration;

use refab_driver::{BuildVolume, Capabilities, Heater};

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
    /// The person's temperature caps (G-07, ADR-0050), which the bridge
    /// core keeps current from every `config.sync`. With them, a target
    /// above a cap, or above 0 where the cap is unknown (a chamber, a heater
    /// the driver does not model), is refused as well as one over Klipper's
    /// `max_temp`. `None`: the driver on its own (its tests), `max_temp` only.
    pub user_caps: Option<UserCaps>,
}

/// The person's caps, °C; `None` = unknown (refuses any target above 0).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TempCaps {
    /// Every nozzle.
    pub nozzle_c: Option<f32>,
    /// The bed.
    pub bed_c: Option<f32>,
}

/// A shared handle on the person's [`TempCaps`]: the bridge core sets it,
/// the driver reads it at each check. Starts unknown.
#[derive(Clone, Debug, Default)]
pub struct UserCaps(Arc<RwLock<TempCaps>>);

impl UserCaps {
    /// A handle with both caps unknown.
    pub fn new() -> Self {
        UserCaps::default()
    }

    /// Replace the caps.
    pub fn set(&self, caps: TempCaps) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = caps;
    }

    /// The caps now.
    pub fn get(&self) -> TempCaps {
        *self.0.read().unwrap_or_else(|e| e.into_inner())
    }
}

impl PartialEq for UserCaps {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.get() == other.get()
    }
}

/// `celsius` for `heater` against the printer's own maximum and, when
/// given, the person's cap. A target of 0 needs only the heater to exist.
pub fn check_target(
    caps: &Capabilities,
    user: Option<TempCaps>,
    heater: Heater,
    celsius: f32,
) -> Result<(), String> {
    caps.check_temperature(heater, celsius)?;
    let Some(user) = user else {
        return Ok(());
    };
    if celsius == 0.0 {
        return Ok(());
    }
    let cap = match heater {
        Heater::Nozzle(_) => user.nozzle_c,
        Heater::Bed => user.bed_c,
        Heater::Chamber => None,
    };
    match cap {
        None => Err(format!(
            "{celsius} °C for {heater}: the person's cap is unknown"
        )),
        Some(cap) if celsius > cap => Err(format!(
            "{celsius} °C for {heater} is above the person's cap of {cap} °C"
        )),
        Some(_) => Ok(()),
    }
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
            user_caps: None,
        }
    }
}
