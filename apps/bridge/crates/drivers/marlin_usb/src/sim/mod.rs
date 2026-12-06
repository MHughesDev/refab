//! The fake Marlin serial device (architecture part `marlin-sim`).
//!
//! A simulated Marlin printer on the device end of an in-memory serial link
//! ([`refab_driver::transport::memory::stream_link`], ADR-0020). It speaks the
//! host protocol the driver speaks to a real board: numbered lines with
//! checksums, `ok`, `Resend:`, `busy:` keepalives, `M115` capabilities (from a
//! firmware fixture), `M105`/`M155` temperature reports, heaters that warm up
//! over simulated time, `M112` (through the emergency parser when the
//! firmware has one), and `//action:` lines on request. Every command takes
//! simulated tokio time, so tests run on paused time and control commands
//! land mid-job.
//!
//! It is public so other packages (the bridge core, the end-to-end slice)
//! can run the real driver against it.
//!
//! # Script API
//!
//! ```no_run
//! use std::time::Duration;
//!
//! use refab_driver::{Heater, PrinterDriver};
//! use refab_driver_marlin_usb::MarlinConfig;
//! use refab_driver_marlin_usb::sim::{self, FakeMarlinConfig, Fault, Trigger};
//!
//! # async fn demo() {
//! // A driver wired to a fresh fake Ender 3 (Marlin 2.x firmware). Inside a
//! // tokio runtime, normally `#[tokio::test(start_paused = true)]`.
//! let sim::Wired { mut driver, device } =
//!     sim::wire(FakeMarlinConfig::default(), MarlinConfig::default());
//! driver.connect().await.unwrap();
//!
//! // Faults fire once, on the first received line that matches.
//! device.on(Trigger::Move(5), Fault::ChecksumError); // the driver resends it
//! device.on(Trigger::Move(9), Fault::Busy(Duration::from_secs(60)));
//! device.on(Trigger::Containing("X15 ".into()), Fault::Resend(9999));
//! device.on(Trigger::LineNumber(3), Fault::Drop); // the line is lost
//! device.on(Trigger::Next, Fault::Silence); // stops answering
//! device.on(
//!     Trigger::Move(20),
//!     Fault::Halt("Thermal Runaway, system stopped! Heater_ID: 0".into()),
//! );
//!
//! // Right now:
//! device.send_line("//action:pause"); // any line to the host
//! device.runout(); // the filament runout host action
//! device.set_temperature(Heater::Nozzle(0), 215.0); // pin a reading
//! device.release_temperature(Heater::Nozzle(0));
//! device.go_silent();
//! device.halt("Heating failed, system stopped! Heater_ID: 0");
//! device.unplug(); // pull the USB cable
//! device.replug();
//!
//! // What it saw:
//! let _raw: Vec<String> = device.received(); // e.g. "N1 G90*17"
//! let _ran: Vec<String> = device.executed(); // e.g. "G90"
//! let _opens: usize = device.connections();
//! let _halted: bool = device.is_halted();
//! # }
//! ```
//!
//! Firmware: [`Firmware::ender3_marlin_2`] (emergency parser, host actions,
//! automatic temperature reports) is the default;
//! [`Firmware::ender3_marlin_1_1`] has no emergency parser;
//! [`Firmware::ender3_bltouch`] has a probe and a saved bilinear mesh. Each
//! answers `M503` (and the BLTouch build `M420 V`) from its fixture. A `Cap:` value can
//! be changed with [`Firmware::with_cap`].

mod device;
mod script;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use refab_driver::conformance::{SimPrinter, Simulator};
use refab_driver::transport::memory::{MemoryStreamTransport, stream_link};
use refab_driver::{SharedClock, TokioClock};
use tokio::sync::mpsc;

pub use script::{FakeMarlinHandle, Fault, Trigger};

use crate::caps::M115Report;
use crate::{MarlinConfig, MarlinDriver, fixtures};

/// The firmware the fake device reports and behaves as.
#[derive(Clone, Debug, PartialEq)]
pub struct Firmware {
    /// The full `M115` reply, `ok` included.
    pub m115: String,
    /// The same, parsed.
    pub report: M115Report,
    /// The full `M503` reply, `ok` included; `None` answers
    /// `Unknown command`.
    pub m503: Option<String>,
    /// The full `M420 V` reply, `ok` included; `None` (firmware without
    /// levelling) answers `Unknown command`.
    pub m420_v: Option<String>,
}

impl Firmware {
    /// From an `M115` reply. Panics if it has no `FIRMWARE_NAME` (a broken
    /// test fixture).
    pub fn from_m115(m115: &str) -> Firmware {
        let report = M115Report::parse(m115.lines()).expect("M115 fixture has FIRMWARE_NAME");
        Firmware {
            m115: m115.to_owned(),
            report,
            m503: None,
            m420_v: None,
        }
    }

    /// The same firmware answering `M503` (and `M420 V`, if `Some`) with
    /// these replies.
    pub fn with_settings(mut self, m503: &str, m420_v: Option<&str>) -> Firmware {
        self.m503 = Some(m503.to_owned());
        self.m420_v = m420_v.map(str::to_owned);
        self
    }

    /// Stock Ender 3, Marlin 1.1.x: no emergency parser.
    pub fn ender3_marlin_1_1() -> Firmware {
        Firmware::from_m115(fixtures::M115_ENDER3_MARLIN_1_1)
            .with_settings(fixtures::M503_ENDER3_MARLIN_1_1, None)
    }

    /// Stock Ender 3, Marlin 2.x: emergency parser and host actions.
    pub fn ender3_marlin_2() -> Firmware {
        Firmware::from_m115(fixtures::M115_ENDER3_MARLIN_2)
            .with_settings(fixtures::M503_ENDER3_MARLIN_2, None)
    }

    /// An Ender 3 with a BLTouch, Marlin 2.x: bilinear levelling with a
    /// saved mesh, a probe offset and bed PID.
    pub fn ender3_bltouch() -> Firmware {
        Firmware::from_m115(fixtures::M115_ENDER3_BLTOUCH).with_settings(
            fixtures::M503_ENDER3_BLTOUCH,
            Some(fixtures::M420V_ENDER3_BLTOUCH),
        )
    }

    /// The same firmware with `Cap:<name>` set to `on` (added if missing).
    pub fn with_cap(self, name: &str, on: bool) -> Firmware {
        let prefix = format!("Cap:{name}:");
        let value = format!("{prefix}{}", u8::from(on));
        let mut lines: Vec<String> = self.m115.lines().map(str::to_owned).collect();
        match lines.iter().position(|l| l.starts_with(&prefix)) {
            Some(i) => lines[i] = value,
            None => {
                let at = lines
                    .iter()
                    .position(|l| l.trim() == "ok")
                    .unwrap_or(lines.len());
                lines.insert(at, value);
            }
        }
        let mut text = lines.join("\n");
        text.push('\n');
        Firmware {
            m503: self.m503,
            m420_v: self.m420_v,
            ..Firmware::from_m115(&text)
        }
    }

    pub(crate) fn extruders(&self) -> u8 {
        self.report.extruder_count.unwrap_or(1).max(1)
    }
}

/// How the fake device behaves.
#[derive(Clone, Debug, PartialEq)]
pub struct FakeMarlinConfig {
    pub firmware: Firmware,
    /// Simulated time per move (`G0`–`G3`).
    pub move_time: Duration,
    /// Simulated time for other commands.
    pub command_time: Duration,
    /// Simulated time for `G28` (`G29` takes five times as long).
    pub home_time: Duration,
    /// `busy: processing` every this long while a command runs.
    pub busy_interval: Duration,
    /// How fast heaters warm (cooling is a quarter of it).
    pub heat_rate_c_per_s: f32,
    pub ambient_c: f32,
    /// After a connection opens, the board ignores input this long (a USB
    /// reset), then prints `start`.
    pub boot_time: Duration,
    /// Send `ok` after a `Resend:` request, as Marlin does.
    pub ok_after_resend: bool,
    /// Opening the port resets the board (DTR), as on most boards: each
    /// connection boots fresh. `false` is a board that keeps running (an
    /// Ender-3 V2 Neo): no boot, and a halt carries over to the next
    /// connection, silent, until [`FakeMarlinHandle::reset`].
    pub resets_on_connect: bool,
}

impl Default for FakeMarlinConfig {
    fn default() -> Self {
        FakeMarlinConfig {
            firmware: Firmware::ender3_marlin_2(),
            move_time: Duration::from_millis(5),
            command_time: Duration::from_millis(1),
            home_time: Duration::from_secs(1),
            busy_interval: Duration::from_secs(2),
            heat_rate_c_per_s: 20.0,
            ambient_c: 22.0,
            boot_time: Duration::ZERO,
            ok_after_resend: true,
            resets_on_connect: true,
        }
    }
}

/// Spawns a fake device on a new in-memory serial link and returns the
/// host's end (for the driver) and the device's handle. Must be called
/// inside a tokio runtime.
pub fn spawn_device(config: FakeMarlinConfig) -> (MemoryStreamTransport, FakeMarlinHandle) {
    spawn_device_with_clock(config, TokioClock::shared())
}

/// [`spawn_device`] with a chosen clock.
pub fn spawn_device_with_clock(
    config: FakeMarlinConfig,
    clock: SharedClock,
) -> (MemoryStreamTransport, FakeMarlinHandle) {
    let (transport, port, plug) = stream_link();
    let (inject_tx, inject_rx) = mpsc::unbounded_channel();
    let record = Arc::new(Mutex::new(script::Record::default()));
    let device = device::Device {
        config,
        clock,
        record: record.clone(),
        inject: inject_rx,
        handles_alive: true,
    };
    tokio::spawn(device.serve(port));
    (
        transport,
        FakeMarlinHandle {
            record,
            inject: inject_tx,
            plug,
        },
    )
}

/// A driver wired to a fake device.
#[derive(Debug)]
pub struct Wired {
    pub driver: MarlinDriver,
    pub device: FakeMarlinHandle,
}

/// Spawns a fake device and a driver connected to it by an in-memory serial
/// link (not yet `connect`ed). Must be called inside a tokio runtime.
pub fn wire(device: FakeMarlinConfig, driver: MarlinConfig) -> Wired {
    let clock = TokioClock::shared();
    let (transport, handle) = spawn_device_with_clock(device, clock.clone());
    Wired {
        driver: MarlinDriver::new(Box::new(transport), clock, driver),
        device: handle,
    }
}

/// The conformance [`Simulator`]: each printer is a fresh fake device and a
/// driver wired to it.
#[derive(Clone, Debug, Default)]
pub struct MarlinSimulator {
    pub device: FakeMarlinConfig,
    pub driver: MarlinConfig,
}

impl Simulator for MarlinSimulator {
    fn create(&mut self) -> SimPrinter {
        let Wired { driver, device } = wire(self.device.clone(), self.driver.clone());
        SimPrinter {
            driver: Box::new(driver),
            control: Box::new(device.plug()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firmware_caps_can_be_changed() {
        let fw = Firmware::ender3_marlin_2();
        assert!(fw.report.auto_temp_report());
        let off = fw.with_cap("AUTOREPORT_TEMP", false);
        assert!(!off.report.auto_temp_report());
        assert!(off.m115.trim_end().ends_with("ok"));
        let added = Firmware::ender3_marlin_1_1().with_cap("HOST_ACTION_COMMANDS", true);
        assert!(added.report.host_action_commands());
        assert!(added.m115.trim_end().ends_with("ok"));
    }
}
