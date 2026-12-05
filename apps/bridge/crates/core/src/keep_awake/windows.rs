//! `SetThreadExecutionState` on a thread of its own.
//!
//! The execution state belongs to the thread that set it and ends with it,
//! while tokio moves tasks between threads; so one long-lived thread owns it
//! and takes requests over a channel.
//!
//! FFI: `unsafe` is allowed in this module only.
#![allow(unsafe_code)]

use std::sync::Mutex;
use std::sync::mpsc::{self, Sender};
use std::thread;

use windows::Win32::System::Power::{
    ES_CONTINUOUS, ES_SYSTEM_REQUIRED, EXECUTION_STATE, SetThreadExecutionState,
};

use super::PowerControl;

/// Set this thread's execution state: keep the system awake, or let it
/// sleep. `false` when Windows refused.
pub fn set_execution_state(awake: bool) -> bool {
    let flags = if awake {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    // SAFETY: a plain Win32 call with valid flags; no pointers.
    let previous: EXECUTION_STATE = unsafe { SetThreadExecutionState(flags) };
    previous.0 != 0
}

/// Keeps the system awake through a dedicated thread.
#[derive(Debug)]
pub struct WindowsPower {
    tx: Mutex<Sender<bool>>,
}

impl WindowsPower {
    /// Start the thread. It ends (and the state with it) when this is dropped.
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel::<bool>();
        thread::Builder::new()
            .name("refab-keep-awake".into())
            .spawn(move || {
                for awake in rx {
                    if !set_execution_state(awake) {
                        tracing::warn!(awake, "SetThreadExecutionState failed");
                    }
                }
                set_execution_state(false);
            })
            .expect("the keep-awake thread starts");
        WindowsPower { tx: Mutex::new(tx) }
    }
}

impl PowerControl for WindowsPower {
    fn set_awake(&self, awake: bool) {
        let _ = self
            .tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send(awake);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Windows CI (`bridge-windows`, `just test-bridge`): the call compiles,
    /// links and succeeds.
    #[test]
    fn set_thread_execution_state_runs() {
        assert!(set_execution_state(true));
        assert!(set_execution_state(false));
        let power = WindowsPower::start();
        power.set_awake(true);
        power.set_awake(false);
    }
}
