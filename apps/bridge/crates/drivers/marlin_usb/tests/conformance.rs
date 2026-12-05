//! The driver conformance suite (refab_driver::conformance) against the fake
//! Marlin device, on both stock Ender 3 firmware lines.

use refab_driver::conformance;
use refab_driver_marlin_usb::sim::{FakeMarlinConfig, Firmware, MarlinSimulator};

#[tokio::test(start_paused = true)]
async fn conformance_suite_passes_marlin_2() {
    let report = conformance::run(MarlinSimulator::default())
        .await
        .unwrap_or_else(|f| panic!("{f}"));
    assert_eq!(report.passed, conformance::SCENARIOS);
}

#[tokio::test(start_paused = true)]
async fn conformance_suite_passes_marlin_1_1_without_emergency_parser() {
    let sim = MarlinSimulator {
        device: FakeMarlinConfig {
            firmware: Firmware::ender3_marlin_1_1(),
            ..FakeMarlinConfig::default()
        },
        ..MarlinSimulator::default()
    };
    let report = conformance::run(sim)
        .await
        .unwrap_or_else(|f| panic!("{f}"));
    assert_eq!(report.passed, conformance::SCENARIOS);
}

#[tokio::test(start_paused = true)]
async fn conformance_suite_passes_without_autoreport() {
    let sim = MarlinSimulator {
        device: FakeMarlinConfig {
            firmware: Firmware::ender3_marlin_2().with_cap("AUTOREPORT_TEMP", false),
            ..FakeMarlinConfig::default()
        },
        ..MarlinSimulator::default()
    };
    conformance::run(sim)
        .await
        .unwrap_or_else(|f| panic!("{f}"));
}
