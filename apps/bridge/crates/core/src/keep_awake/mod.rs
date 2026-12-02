//! Keep the PC awake while it streams a USB print (architecture part
//! `keep-awake`; configuration `bridge.keep_awake`; architecture risk
//! "Windows sleep / USB power saving breaks USB streaming").
//!
//! [`KeepAwake`] decides; a [`PowerControl`] does it. On Windows that is
//! `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)` on a
//! thread of its own ([`platform_power`]); elsewhere a no-op. Tests use
//! [`RecordingPower`].

#[cfg(windows)]
mod windows;

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use refab_config::KeepAwake as KeepAwakeMode;
use refab_protocol::PrinterId;

#[cfg(windows)]
pub use self::windows::WindowsPower;

/// Asks the OS to keep the system awake, or lets it sleep again.
pub trait PowerControl: Send + Sync + 'static {
    /// `true`: keep the system awake until called with `false`.
    fn set_awake(&self, awake: bool);
}

/// Does nothing (platforms other than Windows).
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopPower;

impl PowerControl for NoopPower {
    fn set_awake(&self, _awake: bool) {}
}

/// Records every request. The test seam.
#[derive(Debug, Default)]
pub struct RecordingPower {
    calls: Mutex<Vec<bool>>,
}

impl RecordingPower {
    /// No calls yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Every `set_awake` argument, in order.
    pub fn calls(&self) -> Vec<bool> {
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The last request (`false` before any).
    pub fn is_awake(&self) -> bool {
        self.calls().last().copied().unwrap_or(false)
    }
}

impl PowerControl for RecordingPower {
    fn set_awake(&self, awake: bool) {
        self.calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(awake);
    }
}

/// The platform's power control: `SetThreadExecutionState` on Windows, a
/// no-op elsewhere.
pub fn platform_power() -> Arc<dyn PowerControl> {
    #[cfg(windows)]
    {
        Arc::new(WindowsPower::start())
    }
    #[cfg(not(windows))]
    {
        Arc::new(NoopPower)
    }
}

struct State {
    mode: KeepAwakeMode,
    usb_prints: BTreeSet<PrinterId>,
    applied: Option<bool>,
}

/// Decides when the PC must stay awake: never, while any USB print runs
/// (the default), or always.
pub struct KeepAwake {
    control: Arc<dyn PowerControl>,
    state: Mutex<State>,
}

impl KeepAwake {
    /// Mode `during_usb_prints` (the default) until `config.sync` says
    /// otherwise; nothing requested yet.
    pub fn new(control: Arc<dyn PowerControl>) -> Self {
        KeepAwake {
            control,
            state: Mutex::new(State {
                mode: KeepAwakeMode::DuringUsbPrints,
                usb_prints: BTreeSet::new(),
                applied: None,
            }),
        }
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        change(&mut state);
        let awake = match state.mode {
            KeepAwakeMode::Never => false,
            KeepAwakeMode::Always => true,
            KeepAwakeMode::DuringUsbPrints => !state.usb_prints.is_empty(),
        };
        if state.applied != Some(awake) {
            state.applied = Some(awake);
            tracing::info!(awake, "keep-awake");
            self.control.set_awake(awake);
        }
    }

    /// The `bridge.keep_awake` setting from the last `config.sync`.
    pub fn set_mode(&self, mode: KeepAwakeMode) {
        self.update(|s| s.mode = mode);
    }

    /// A USB print started (`true`) or ended (`false`) on `printer`.
    pub fn usb_print(&self, printer: &PrinterId, active: bool) {
        self.update(|s| {
            if active {
                s.usb_prints.insert(printer.clone());
            } else {
                s.usb_prints.remove(printer);
            }
        });
    }

    /// Whether the PC is being kept awake now.
    pub fn is_awake(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .applied
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn printer(n: u8) -> PrinterId {
        PrinterId::parse(&format!("prn_01JD7X8K3M5N6P7Q8R9S0T1V2{n}")).unwrap()
    }

    #[test]
    fn awake_during_usb_prints_only() {
        let power = Arc::new(RecordingPower::new());
        let keep = KeepAwake::new(power.clone());
        keep.usb_print(&printer(1), true);
        keep.usb_print(&printer(2), true);
        keep.usb_print(&printer(1), false);
        assert!(keep.is_awake());
        keep.usb_print(&printer(2), false);
        assert!(!keep.is_awake());
        assert_eq!(power.calls(), [true, false]);
    }

    #[test]
    fn modes_never_and_always() {
        let power = Arc::new(RecordingPower::new());
        let keep = KeepAwake::new(power.clone());
        keep.set_mode(KeepAwakeMode::Never);
        keep.usb_print(&printer(1), true);
        assert!(!keep.is_awake());
        keep.set_mode(KeepAwakeMode::Always);
        keep.usb_print(&printer(1), false);
        assert!(keep.is_awake());
        keep.set_mode(KeepAwakeMode::DuringUsbPrints);
        assert_eq!(power.calls(), [false, true, false]);
    }

    #[test]
    fn noop_and_platform_power_do_not_panic() {
        NoopPower.set_awake(true);
        let power = platform_power();
        power.set_awake(true);
        power.set_awake(false);
    }
}
