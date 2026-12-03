//! The driver conformance suite (refab_driver::conformance) against the fake
//! OctoPrint: with the push socket, polling only, and with a push socket
//! that hangs up at once (the driver falls back to polling).

use std::time::Duration;

use refab_driver::conformance;
use refab_driver_octoprint::OctoPrintConfig;
use refab_driver_octoprint::sim::{FakeConfig, OctoPrintSimulator};

fn fast_polling() -> OctoPrintConfig {
    OctoPrintConfig {
        poll_interval: Duration::from_millis(50),
        ..OctoPrintConfig::default()
    }
}

#[tokio::test(start_paused = true)]
async fn conformance_suite_passes_with_the_push_socket() {
    let report = conformance::run(OctoPrintSimulator::default())
        .await
        .unwrap_or_else(|f| panic!("{f}"));
    assert_eq!(report.passed, conformance::SCENARIOS);
}

#[tokio::test(start_paused = true)]
async fn conformance_suite_passes_polling_only() {
    let sim = OctoPrintSimulator {
        polling_only: true,
        driver: fast_polling(),
        ..OctoPrintSimulator::default()
    };
    let report = conformance::run(sim)
        .await
        .unwrap_or_else(|f| panic!("{f}"));
    assert_eq!(report.passed, conformance::SCENARIOS);
}

#[tokio::test(start_paused = true)]
async fn conformance_suite_passes_when_the_push_socket_hangs_up() {
    let sim = OctoPrintSimulator {
        fake: FakeConfig {
            push_socket: false,
            ..FakeConfig::default()
        },
        driver: fast_polling(),
        ..OctoPrintSimulator::default()
    };
    let report = conformance::run(sim)
        .await
        .unwrap_or_else(|f| panic!("{f}"));
    assert_eq!(report.passed, conformance::SCENARIOS);
}
