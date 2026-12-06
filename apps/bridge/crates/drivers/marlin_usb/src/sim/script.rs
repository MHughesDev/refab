//! The fake device's script: faults to inject and what it recorded.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use refab_driver::Heater;
use refab_driver::transport::memory::PlugHandle;
use tokio::sync::mpsc;

/// Which received line a [`Fault`] applies to. Each fault fires once, on
/// the first line that matches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// The next line the device receives.
    Next,
    /// The next line framed with this line number (`N<n> …`).
    LineNumber(u32),
    /// The next line whose G-code contains this text (e.g. `"X15 "`).
    Containing(String),
    /// The `k`-th move (`G0`–`G3`) the device accepts on the current
    /// connection, counting from 1. Lines it rejected and resent lines do
    /// not count twice.
    Move(usize),
}

/// What happens to the line a [`Trigger`] picked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The line arrives corrupted: `Error:checksum mismatch, Last Line: <n>`,
    /// `Resend: <n+1>`, `ok`. The line is not executed.
    ChecksumError,
    /// The device answers `Resend: <n>` (and `ok`) instead of executing the
    /// line, as if out of step. A number the host no longer holds tests the
    /// host's resend window.
    Resend(u32),
    /// The line takes this much longer to execute; the device sends
    /// `echo:busy: processing` every `busy_interval` meanwhile.
    Busy(Duration),
    /// The line is lost on the wire: no answer at all.
    Drop,
    /// From this line on, the device answers nothing (not even temperature
    /// reports) until the next connection.
    Silence,
    /// The firmware halts on this line: `Error:<message>`, then
    /// `Error:Printer halted. kill() called!`.
    Halt(String),
}

/// Things done to the device right away (through [`FakeMarlinHandle`]).
#[derive(Clone, Debug)]
pub(crate) enum Inject {
    Line(String),
    Temperature(Heater, Option<f32>),
    Silence,
    Halt(String),
}

#[derive(Debug, Default)]
pub(crate) struct Record {
    pub(crate) received: Vec<String>,
    pub(crate) executed: Vec<String>,
    pub(crate) connections: usize,
    pub(crate) halted: bool,
    /// The printer's own power supply is off: the board runs on USB power,
    /// so heaters do not heat and homing fails (`echo:Homing Failed`, halt).
    pub(crate) no_power: bool,
    pub(crate) faults: Vec<(Trigger, Fault)>,
}

/// Scripts a running fake Marlin device and reads what it saw. Cloneable;
/// every clone talks to the same device.
#[derive(Clone, Debug)]
pub struct FakeMarlinHandle {
    pub(crate) record: Arc<Mutex<Record>>,
    pub(crate) inject: mpsc::UnboundedSender<Inject>,
    pub(crate) plug: PlugHandle,
}

impl FakeMarlinHandle {
    pub(crate) fn lock(&self) -> MutexGuard<'_, Record> {
        self.record.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Arms `fault` for the first line matching `trigger`.
    pub fn on(&self, trigger: Trigger, fault: Fault) {
        self.lock().faults.push((trigger, fault));
    }

    /// Faults armed and not fired yet.
    pub fn pending_faults(&self) -> usize {
        self.lock().faults.len()
    }

    /// Sends a line to the host now (e.g. `//action:pause`,
    /// `Error:Probing Failed`). Ignored while no connection is open.
    pub fn send_line(&self, line: impl Into<String>) {
        let _ = self.inject.send(Inject::Line(line.into()));
    }

    /// Filament runout as Marlin with host action commands reports it.
    pub fn runout(&self) {
        self.send_line("//action:out_of_filament T0");
    }

    /// Pins the measured temperature of `heater` (reported until
    /// [`release_temperature`](Self::release_temperature)).
    pub fn set_temperature(&self, heater: Heater, actual_c: f32) {
        let _ = self
            .inject
            .send(Inject::Temperature(heater, Some(actual_c)));
    }

    /// Lets the heater follow its target again.
    pub fn release_temperature(&self, heater: Heater) {
        let _ = self.inject.send(Inject::Temperature(heater, None));
    }

    /// The device stops answering anything until the next connection.
    pub fn go_silent(&self) {
        let _ = self.inject.send(Inject::Silence);
    }

    /// The firmware halts now with `Error:<message>` (thermal runaway…).
    pub fn halt(&self, message: impl Into<String>) {
        let _ = self.inject.send(Inject::Halt(message.into()));
    }

    /// Pulls the USB cable.
    pub fn unplug(&self) {
        self.plug.unplug();
    }

    /// Plugs it back in; the host has to connect again.
    pub fn replug(&self) {
        self.plug.replug();
    }

    /// The cable, for [`refab_driver::conformance::SimControl`].
    pub fn plug(&self) -> PlugHandle {
        self.plug.clone()
    }

    /// Every raw line received, all connections, in order.
    pub fn received(&self) -> Vec<String> {
        self.lock().received.clone()
    }

    /// Every command the device executed (G-code without line number and
    /// checksum), all connections, in order.
    pub fn executed(&self) -> Vec<String> {
        self.lock().executed.clone()
    }

    /// How many connections the host has opened.
    pub fn connections(&self) -> usize {
        self.lock().connections
    }

    /// Whether the firmware is halted (`M112` or a fatal error). A new
    /// connection resets it, unless the board does not reset on connect
    /// (`resets_on_connect: false`).
    pub fn is_halted(&self) -> bool {
        self.lock().halted
    }

    /// Switches the printer's own power supply on or off (on at first). The
    /// board keeps running on USB power either way.
    pub fn power_supply(&self, on: bool) {
        self.lock().no_power = !on;
    }

    /// The board's reset button: a halt that carried over (the board does
    /// not reset on connect) is gone from the next connection on.
    pub fn reset(&self) {
        self.lock().halted = false;
    }
}
