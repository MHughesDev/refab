//! The job runtime: the wiring between the job state machine and the Device
//! Hub. Filled in with the job services.

/// The job runtime, set on [`crate::state::AppState`] once the hub runs.
#[derive(Debug)]
pub struct Runtime {
    _private: (),
}
