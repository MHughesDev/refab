//! The driver conformance suite (refab_driver::conformance) against the fake
//! Moonraker, on both made-up printers.

use refab_driver::conformance;
use refab_driver_moonraker::sim::{FakeMoonrakerConfig, MoonrakerSimulator, SimModel};

#[tokio::test(start_paused = true)]
async fn conformance_suite_passes_voron() {
    let report = conformance::run(MoonrakerSimulator::default())
        .await
        .unwrap_or_else(|f| panic!("{f}"));
    assert_eq!(report.passed, conformance::SCENARIOS);
}

#[tokio::test(start_paused = true)]
async fn conformance_suite_passes_ender3() {
    let sim = MoonrakerSimulator {
        printer: FakeMoonrakerConfig {
            model: SimModel::Ender3,
            ..FakeMoonrakerConfig::default()
        },
        ..MoonrakerSimulator::default()
    };
    let report = conformance::run(sim)
        .await
        .unwrap_or_else(|f| panic!("{f}"));
    assert_eq!(report.passed, conformance::SCENARIOS);
}
