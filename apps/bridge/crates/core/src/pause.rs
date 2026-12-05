//! Why a printer is paused (protocol `PauseReason`; rulings in
//! `docs/plan/README.md`, safety policy gate rule 8).
//!
//! The driver's `PrinterState::Paused` carries no reason; the core assigns
//! one. Only a pause the core itself commanded (`job.pause`, or the
//! `on_server_disconnect: pause` setting) is `command`. Every other pause is a
//! fault, and resuming after it needs a person:
//! - `FilamentRunout` → `runout`;
//! - `ThermalWarning` → `thermal`;
//! - `PrinterError { code: "printer_paused" }` → `panel`;
//! - any other `PrinterError` → `error`;
//! - a `Paused` with no preceding event → `panel` (conservative).
//!
//! The printer core adds the two the driver cannot see: a lost printer
//! (`error`) and a USB print interrupted by a bridge restart or sleep
//! (`interrupted`). A reason never weakens: a fault arriving during a
//! commanded pause turns it into that fault.

use refab_driver::PrinterEvent;
use refab_protocol::events::PauseReason;

/// The `PrinterError` code of a pause the printer started itself (its
/// screen, a button, `M600`): the printer-driver spec's
/// `PrinterError{code:"printer_paused"}`.
pub const PRINTER_PAUSED: &str = "printer_paused";

/// The fault reason a driver event stands for, if it is a fault event.
pub fn fault_reason(event: &PrinterEvent) -> Option<PauseReason> {
    match event {
        PrinterEvent::FilamentRunout => Some(PauseReason::Runout),
        PrinterEvent::ThermalWarning { .. } => Some(PauseReason::Thermal),
        PrinterEvent::PrinterError { code, .. } if code == PRINTER_PAUSED => {
            Some(PauseReason::Panel)
        }
        PrinterEvent::PrinterError { .. } => Some(PauseReason::Error),
        _ => None,
    }
}

/// Tracks the reason of the current or coming pause.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PauseTracker {
    commanded: bool,
    pending_fault: Option<PauseReason>,
    reason: Option<PauseReason>,
}

impl PauseTracker {
    /// A tracker restored after a restart, paused for `reason`.
    pub fn paused(reason: PauseReason) -> Self {
        PauseTracker {
            reason: Some(reason),
            ..Self::default()
        }
    }

    /// The core is about to pause the print itself.
    pub fn expect_command_pause(&mut self) {
        self.commanded = true;
    }

    /// The commanded pause did not happen.
    pub fn command_pause_failed(&mut self) {
        self.commanded = false;
    }

    /// A fault event arrived. `paused`: the printer is paused already.
    pub fn on_fault(&mut self, reason: PauseReason, paused: bool) {
        if paused {
            if matches!(self.reason, None | Some(PauseReason::Command)) {
                self.reason = Some(reason);
            }
        } else if self.pending_fault.is_none() {
            self.pending_fault = Some(reason);
        }
    }

    /// A fault the core decided not to pause for (setting `notify`) and the
    /// printer did not pause for either.
    pub fn drop_pending_fault(&mut self) {
        self.pending_fault = None;
    }

    /// Whether a fault is waiting for its pause.
    pub fn has_pending_fault(&self) -> bool {
        self.pending_fault.is_some()
    }

    /// The driver reports `Paused`: decide and keep the reason.
    pub fn on_paused(&mut self) -> PauseReason {
        let reason = match (self.pending_fault.take(), self.commanded, self.reason) {
            (Some(fault), _, _) => fault,
            // Already paused (a repeated state): keep what it was.
            (None, _, Some(current)) if !self.commanded => current,
            (None, true, _) => PauseReason::Command,
            (None, false, _) => PauseReason::Panel,
        };
        self.commanded = false;
        self.reason = Some(reason);
        reason
    }

    /// The print runs again.
    pub fn on_running(&mut self) {
        self.reason = None;
        self.commanded = false;
    }

    /// The job ended; forget everything.
    pub fn on_job_end(&mut self) {
        *self = PauseTracker::default();
    }

    /// The current pause reason, while paused.
    pub fn reason(&self) -> Option<PauseReason> {
        self.reason
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use refab_driver::Heater;

    fn error(code: &str) -> PrinterEvent {
        PrinterEvent::PrinterError {
            code: code.into(),
            message: "m".into(),
        }
    }

    #[test]
    fn printer_paused_code_matches_the_marlin_driver() {
        assert_eq!(
            PRINTER_PAUSED,
            refab_driver_marlin_usb::ERROR_PRINTER_PAUSED
        );
    }

    #[test]
    fn fault_events_map_to_reasons() {
        assert_eq!(
            fault_reason(&PrinterEvent::FilamentRunout),
            Some(PauseReason::Runout)
        );
        assert_eq!(
            fault_reason(&PrinterEvent::ThermalWarning {
                heater: Some(Heater::Bed),
                message: "heating failed".into()
            }),
            Some(PauseReason::Thermal)
        );
        assert_eq!(
            fault_reason(&error(PRINTER_PAUSED)),
            Some(PauseReason::Panel)
        );
        assert_eq!(fault_reason(&error("firmware")), Some(PauseReason::Error));
        assert_eq!(fault_reason(&PrinterEvent::JobFinished), None);
    }

    #[test]
    fn only_a_commanded_pause_is_command() {
        let mut t = PauseTracker::default();
        t.expect_command_pause();
        assert_eq!(t.on_paused(), PauseReason::Command);
        assert!(!t.on_paused().is_fault());
        t.on_running();

        // No preceding event: panel, a fault.
        assert_eq!(t.on_paused(), PauseReason::Panel);
        t.on_running();

        t.on_fault(PauseReason::Runout, false);
        assert_eq!(t.on_paused(), PauseReason::Runout);
        t.on_running();

        // A fault wins over a command pause in flight.
        t.expect_command_pause();
        t.on_fault(PauseReason::Thermal, false);
        assert_eq!(t.on_paused(), PauseReason::Thermal);
    }

    #[test]
    fn a_reason_never_weakens() {
        let mut t = PauseTracker::default();
        t.expect_command_pause();
        assert_eq!(t.on_paused(), PauseReason::Command);
        t.on_fault(PauseReason::Runout, true);
        assert_eq!(t.reason(), Some(PauseReason::Runout));
        t.on_fault(PauseReason::Error, true);
        assert_eq!(t.reason(), Some(PauseReason::Runout));
        // A repeated Paused keeps the fault.
        assert_eq!(t.on_paused(), PauseReason::Runout);
        t.on_job_end();
        assert_eq!(t.reason(), None);
        assert_eq!(
            PauseTracker::paused(PauseReason::Interrupted).reason(),
            Some(PauseReason::Interrupted)
        );
    }

    #[test]
    fn a_dropped_fault_does_not_taint_a_later_command_pause() {
        let mut t = PauseTracker::default();
        t.on_fault(PauseReason::Error, false);
        assert!(t.has_pending_fault());
        t.drop_pending_fault();
        t.expect_command_pause();
        assert_eq!(t.on_paused(), PauseReason::Command);
    }
}
