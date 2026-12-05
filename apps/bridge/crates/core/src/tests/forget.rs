//! `config.sync` is the whole set of the bridge's printers (G-07;
//! bridge-hub protocol, "Delivery rules"): a printer it does not name is
//! forgotten as by `printer.remove`.

use std::sync::Arc;

use refab_protocol::commands::SetTemperature;
use refab_protocol::events::Heater;
use refab_protocol::{CommandBody, RejectReason};

use super::spy::{PerPrinterSpies, SpyDrivers};
use super::*;

/// Files in the job cache.
fn cached(h: &Harness) -> usize {
    std::fs::read_dir(h.dir.path().join("job_cache"))
        .map(|d| d.count())
        .unwrap_or(0)
}

fn disconnected(spy: &super::spy::Spy) -> bool {
    spy.calls().contains(&"disconnect".to_owned())
}

#[tokio::test(start_paused = true)]
async fn config_sync_forgets_absent_printers() {
    let spies = Arc::new(PerPrinterSpies::default());
    let mut h = Harness::new(spies.clone());
    let a = h.printer.clone();
    let b = PrinterId::parse(&format!("prn_{}", ulid(2))).unwrap();
    h.other_printers.push(b.clone());
    h.sync().await;
    h.add_printer(Some("12345678")).await;
    h.core.set_allow_auto_approve(&a, true).unwrap();
    let file = gcode(10);
    h.prepare(&file).await;
    h.printer = b.clone();
    h.add_printer(Some("87654321")).await;
    h.printer = a.clone();
    // The server's sync after the adds names both.
    h.sync().await;
    assert!(h.codes.get(&a).unwrap().is_some());
    assert!(cached(&h) > 0);

    // A sync that names only B: A is forgotten.
    h.other_printers.clear();
    h.sync_only(std::slice::from_ref(&b)).await;
    h.wait_until("A's driver stopped", |_| disconnected(&spies.spy(&a)))
        .await;
    h.wait_until("A's key deleted", |h| h.codes.get(&a).unwrap().is_none())
        .await;
    assert_eq!(h.core.printer_ids(), vec![b.clone()]);
    assert!(!h.core.allow_auto_approve(&a), "local settings dropped");
    assert_eq!(cached(&h), 0, "its cached file dropped");
    // B is untouched.
    assert!(!disconnected(&spies.spy(&b)));
    assert!(h.codes.get(&b).unwrap().is_some());
    // A command for A finds no printer.
    let off = h.cmd(CommandBody::PrinterSetTemperature(SetTemperature {
        heater: Heater::Nozzle,
        index: 0,
        target_c: 0.0,
    }));
    Harness::rejected(&h.send(off).await, RejectReason::NotAllowed);

    // An empty list forgets every printer.
    h.sync_only(&[]).await;
    h.wait_until("B's driver stopped", |_| disconnected(&spies.spy(&b)))
        .await;
    h.wait_until("B's key deleted", |h| h.codes.get(&b).unwrap().is_none())
        .await;
    assert!(h.core.printer_ids().is_empty());

    // Gone from the registry too: a restart brings neither back.
    h.restart().await;
    assert!(h.core.snapshot_now().printers.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_forgotten_printer_with_a_job_is_cancelled_and_cooled_first() {
    let drivers = SpyDrivers::default();
    let spy = drivers.0.clone();
    let mut h = Harness::ready(Arc::new(drivers)).await;
    h.print(&gcode(10)).await;
    let before = spy.calls().len();

    h.sync_only(&[]).await;
    h.wait_until("the driver stopped", |_| disconnected(&spy))
        .await;
    let calls: Vec<String> = spy.calls().into_iter().skip(before).collect();
    let at = |prefix: &str| calls.iter().position(|c| c.starts_with(prefix));
    let (cancel, heat, disconnect) = (
        at("cancel").expect("cancelled"),
        at("set_temperature").expect("heaters off"),
        at("disconnect").unwrap(),
    );
    assert!(cancel < heat && heat < disconnect, "{calls:?}");
    assert!(
        calls
            .iter()
            .filter(|c| c.starts_with("set_temperature"))
            .all(|c| c.ends_with(" 0")),
        "{calls:?}"
    );
    assert!(h.core.printer_ids().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_stale_config_sync_forgets_nothing() {
    let drivers = SpyDrivers::default();
    let spy = drivers.0.clone();
    let mut h = Harness::ready(Arc::new(drivers)).await;
    h.sync().await;
    // An older version naming no printer: `stale`, nothing forgotten.
    let mut stale = h.sync_body(&[]);
    stale.config_version = 1;
    let command = h.cmd(CommandBody::ConfigSync(stale));
    let id = command.id().clone();
    Harness::accepted(&h.send(command).await);
    assert!(matches!(h.result(&id).await, Outcome::Error { code, .. } if code == "stale"));
    h.run_for(std::time::Duration::from_secs(5)).await;
    assert!(!disconnected(&spy));
    assert_eq!(h.core.printer_ids(), vec![h.printer.clone()]);
    // Still driven.
    h.wait_state(PrinterState::Idle).await;
}

/// A sync the server built before it stored a printer can arrive after the
/// printer's `printer.add` (G-07 runs commands as they come): it does not
/// forget that printer. Once a sync names it, a later one without it does;
/// and the first sync after a reconnection forgets an add the server did
/// not keep.
#[tokio::test(start_paused = true)]
async fn a_sync_built_before_an_add_does_not_forget_the_new_printer() {
    let spies = Arc::new(PerPrinterSpies::default());
    let mut h = Harness::new(spies.clone());
    let a = h.printer.clone();
    h.sync_only(&[]).await;
    h.add_printer(Some("12345678")).await;

    // The older sync, without A, after the add: A is kept.
    h.sync_only(&[]).await;
    h.run_for(std::time::Duration::from_secs(5)).await;
    assert!(!disconnected(&spies.spy(&a)));
    assert!(h.codes.get(&a).unwrap().is_some(), "its key kept");
    assert_eq!(h.core.printer_ids(), vec![a.clone()]);

    // A sync names it; a later one without it forgets it.
    h.sync_only(std::slice::from_ref(&a)).await;
    h.sync_only(&[]).await;
    h.wait_until("A's key deleted", |h| h.codes.get(&a).unwrap().is_none())
        .await;
    assert!(h.core.printer_ids().is_empty());

    // Added again, then the connection drops before any sync names it: the
    // next connection's sync forgets it.
    h.add_printer(Some("12345678")).await;
    h.core.set_cloud_connected(false);
    h.core.set_cloud_connected(true);
    h.sync_only(&[]).await;
    h.wait_until("A's key deleted again", |h| {
        h.codes.get(&a).unwrap().is_none()
    })
    .await;
    assert!(h.core.printer_ids().is_empty());
}
