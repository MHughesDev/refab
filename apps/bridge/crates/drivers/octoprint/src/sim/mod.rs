//! A fake OctoPrint for tests: the REST API over the in-memory request
//! transport and the push socket over the in-memory message link, answering
//! with the hand-written responses in [`fixtures`] (patched with the fake's
//! state, temperatures and progress). Printing takes simulated time, so
//! tests run under paused tokio time.
//!
//! Nothing here is copied from OctoPrint, its plugins, Obico or Kiln: the
//! fixtures were written from OctoPrint's public API documentation.

mod fake;

pub use fake::{FakeConfig, FakeControl, FakeOctoPrint, Phase, Recorded};

use std::sync::Arc;

use refab_driver::TokioClock;
use refab_driver::conformance::{SimPrinter, Simulator};

use crate::config::{ApiKey, OctoPrintConfig};
use crate::driver::OctoPrintDriver;

/// The hand-written recorded responses.
pub mod fixtures {
    pub const VERSION: &str = include_str!("fixtures/version.json");
    pub const CONNECTION_OPERATIONAL: &str = include_str!("fixtures/connection_operational.json");
    pub const CONNECTION_CLOSED: &str = include_str!("fixtures/connection_closed.json");
    pub const PRINTER_PROFILES: &str = include_str!("fixtures/printerprofiles.json");
    pub const PRINTER_OPERATIONAL: &str = include_str!("fixtures/printer_operational.json");
    pub const JOB_IDLE: &str = include_str!("fixtures/job_idle.json");
    pub const JOB_PRINTING: &str = include_str!("fixtures/job_printing.json");
    pub const LOGIN: &str = include_str!("fixtures/login.json");
    pub const UPLOAD: &str = include_str!("fixtures/upload.json");
    pub const PUSH_CONNECTED: &str = include_str!("fixtures/push_connected.json");
    pub const PUSH_CURRENT_PRINTING: &str = include_str!("fixtures/push_current_printing.json");
    pub const PUSH_EVENT_PRINT_DONE: &str = include_str!("fixtures/push_event_print_done.json");
    pub const PUSH_EVENT_FIRMWARE_DATA: &str =
        include_str!("fixtures/push_event_firmware_data.json");
}

/// The conformance simulator: a fresh fake OctoPrint and a driver wired to
/// it for each scenario. `unplug` is the OctoPrint host going away (powered
/// off): its job is gone when it comes back.
#[derive(Clone, Debug, Default)]
pub struct OctoPrintSimulator {
    pub fake: FakeConfig,
    pub driver: OctoPrintConfig,
    /// Give the driver no push socket transport (polling only).
    pub polling_only: bool,
}

impl OctoPrintSimulator {
    /// A fake and a driver wired to it (for tests that also script the fake).
    pub fn create_with_fake(&self) -> (OctoPrintDriver, FakeOctoPrint) {
        let (fake, http, push) = FakeOctoPrint::start(self.fake.clone());
        let push: Option<Box<dyn refab_driver::MessageTransport>> = if self.polling_only {
            None
        } else {
            Some(Box::new(push))
        };
        let driver = OctoPrintDriver::new(
            Arc::new(http),
            push,
            ApiKey::new(self.fake.api_key.clone()),
            TokioClock::shared(),
            self.driver.clone(),
        );
        (driver, fake)
    }
}

impl Simulator for OctoPrintSimulator {
    fn create(&mut self) -> SimPrinter {
        let (driver, fake) = self.create_with_fake();
        SimPrinter {
            driver: Box::new(driver),
            control: Box::new(fake.control()),
        }
    }
}
