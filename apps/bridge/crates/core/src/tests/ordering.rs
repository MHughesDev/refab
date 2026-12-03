//! A stop never waits for a scan (G-07; safety policy, "Bridge local gate"):
//! a start's file is scanned outside the gate's lock, and rules 1 and 2
//! still decide every command exactly once.
//!
//! These run on a multi-threaded runtime in real time: a held scan blocks
//! its worker thread, as a long scan of a big file does on the bridge.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use refab_protocol::commands::{Empty, SetTemperature};
use refab_protocol::events::Heater;
use refab_protocol::{AckStatus, CommandBody, RejectReason};

use super::spy::{PerPrinterSpies, Spy};
use super::*;

const WAIT: Duration = Duration::from_secs(10);

/// The first pre-scan from now on blocks until released.
struct HeldScan {
    entered: mpsc::Receiver<()>,
    release: mpsc::Sender<()>,
    scans: Arc<AtomicUsize>,
}

impl HeldScan {
    fn new(h: &Harness) -> Self {
        let (entered_tx, entered) = mpsc::channel();
        let (release, release_rx) = mpsc::channel::<()>();
        let release_rx = Mutex::new(release_rx);
        let scans = Arc::new(AtomicUsize::new(0));
        let count = scans.clone();
        h.core.set_scan_hook(Some(Arc::new(move || {
            if count.fetch_add(1, Ordering::SeqCst) == 0 {
                let _ = entered_tx.send(());
                let _ = release_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(30));
            }
        })));
        HeldScan {
            entered,
            release,
            scans,
        }
    }

    /// Wait until the held scan has begun.
    async fn entered(&self) {
        for _ in 0..2000 {
            if self.entered.try_recv().is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("the scan never began");
    }

    fn release(&self) {
        self.release.send(()).unwrap();
    }

    fn scans(&self) -> usize {
        self.scans.load(Ordering::SeqCst)
    }
}

/// Hand `command` to the core on a task of its own, as the link does.
fn spawn_handle(h: &Harness, command: Command) -> tokio::task::JoinHandle<Ack> {
    let core = h.core.clone();
    tokio::spawn(async move { core.handle(command).await })
}

fn heater_off() -> CommandBody {
    CommandBody::PrinterSetTemperature(SetTemperature {
        heater: Heater::Nozzle,
        index: 0,
        target_c: 0.0,
    })
}

fn starts(spy: &Spy) -> usize {
    spy.calls()
        .iter()
        .filter(|c| c.starts_with("start_job"))
        .count()
}

/// A bridge with printers A (the harness printer) and B, each on its own
/// spy, settings synced for both.
async fn two_printers() -> (Harness, Arc<PerPrinterSpies>, PrinterId) {
    let spies = Arc::new(PerPrinterSpies::default());
    let mut h = Harness::new(spies.clone());
    let a = h.printer.clone();
    let b = PrinterId::parse(&format!("prn_{}", ulid(2))).unwrap();
    h.other_printers.push(b.clone());
    h.sync().await;
    h.add_printer(None).await;
    h.printer = b.clone();
    h.add_printer(None).await;
    h.printer = a;
    (h, spies, b)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_for_another_printer_does_not_wait_for_a_scan() {
    let (mut h, spies, b) = two_printers().await;
    let file = gcode(20);
    let job = h.prepare(&file).await;
    let start = h.start_cmd(&job, &file);
    let held = HeldScan::new(&h);
    let start_task = spawn_handle(&h, start);
    held.entered().await;

    // An emergency stop for printer B while A's file is being scanned.
    let a = h.printer.clone();
    h.printer = b.clone();
    let stop = h.cmd(CommandBody::PrinterEmergencyStop(Empty {}));
    let ack = tokio::time::timeout(WAIT, h.send(stop))
        .await
        .expect("the stop waited for the scan");
    Harness::accepted(&ack);
    assert!(!start_task.is_finished(), "the scan is still held");
    h.wait_until("B stopped", |_| {
        spies.spy(&b).calls().contains(&"emergency_stop".to_owned())
    })
    .await;

    // The start, scanned outside the lock, is then decided as usual.
    held.release();
    let ack = tokio::time::timeout(WAIT, start_task)
        .await
        .unwrap()
        .unwrap();
    Harness::accepted(&ack);
    assert_eq!(held.scans(), 1);
    h.wait_until("A printing", |_| starts(&spies.spy(&a)) == 1)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_that_overtakes_a_start_wins() {
    let (mut h, spies, _) = two_printers().await;
    let file = gcode(20);
    let job = h.prepare(&file).await;
    let start = h.start_cmd(&job, &file);
    let held = HeldScan::new(&h);
    // Received (and noted) before the stop.
    let start_task = spawn_handle(&h, start);
    held.entered().await;

    // A heater off for the same printer, received after it, accepted first.
    let off = h.cmd(heater_off());
    let ack = tokio::time::timeout(WAIT, h.send(off)).await.unwrap();
    Harness::accepted(&ack);

    held.release();
    let ack = tokio::time::timeout(WAIT, start_task)
        .await
        .unwrap()
        .unwrap();
    Harness::rejected(&ack, RejectReason::NotAllowed);
    assert_eq!(
        ack.detail.as_deref(),
        Some("a stop for this printer came after it")
    );
    h.run_for(Duration::from_millis(100)).await;
    assert_eq!(starts(&spies.spy(&h.printer)), 0, "never started");

    // A start received after the stop runs as usual.
    let start = h.start_cmd(&job, &file);
    h.core.set_scan_hook(None);
    Harness::accepted(&h.send(start).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_duplicate_start_during_a_scan_runs_once() {
    let (mut h, spies, _) = two_printers().await;
    let file = gcode(20);
    let job = h.prepare(&file).await;
    let start = h.start_cmd(&job, &file);
    let held = HeldScan::new(&h);
    let first = spawn_handle(&h, start.clone());
    held.entered().await;

    // The same command again: its scan is not held, so it is decided first.
    let ack = tokio::time::timeout(WAIT, h.send(start)).await.unwrap();
    Harness::accepted(&ack);
    held.release();
    let ack = tokio::time::timeout(WAIT, first).await.unwrap().unwrap();
    assert_eq!(ack.status, AckStatus::Duplicate, "{ack:?}");

    h.wait_until("printing", |h| starts(&spies.spy(&h.printer)) == 1)
        .await;
    h.run_for(Duration::from_millis(100)).await;
    assert_eq!(starts(&spies.spy(&h.printer)), 1, "one run");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_expires_during_its_scan_is_expired() {
    let (mut h, spies, _) = two_printers().await;
    let file = gcode(20);
    let job = h.prepare(&file).await;
    let start = h.start_cmd(&job, &file);
    let held = HeldScan::new(&h);
    let task = spawn_handle(&h, start);
    held.entered().await;

    // It expires (60 s) while its file is scanned: decided when checked.
    *h.time.now.lock().unwrap() += 120;
    held.release();
    let ack = tokio::time::timeout(WAIT, task).await.unwrap().unwrap();
    assert_eq!(ack.status, AckStatus::Expired, "{ack:?}");
    h.run_for(Duration::from_millis(100)).await;
    assert_eq!(starts(&spies.spy(&h.printer)), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settings_changed_during_the_scan_are_the_ones_checked() {
    let (mut h, spies, _) = two_printers().await;
    let file = gcode(20); // M104 S200
    let job = h.prepare(&file).await;
    let start = h.start_cmd(&job, &file);
    let held = HeldScan::new(&h);
    let task = spawn_handle(&h, start);
    held.entered().await;

    // The person lowers the nozzle cap below the file's 200 °C meanwhile.
    h.printer_settings.safety.max_nozzle_c = Some(190);
    h.sync().await;
    held.release();
    let ack = tokio::time::timeout(WAIT, task).await.unwrap().unwrap();
    Harness::rejected(&ack, RejectReason::GcodeScan);
    assert_eq!(held.scans(), 2, "scanned again for the new settings");
    h.run_for(Duration::from_millis(100)).await;
    assert_eq!(starts(&spies.spy(&h.printer)), 0);
}

#[test]
fn the_link_and_the_gate_agree_on_what_is_stop_direction() {
    use refab_gate::ActionClass;
    use refab_protocol::GcodeLine;
    use refab_protocol::commands::{Axis, Home, JobRef, JobResume, RawGcode};
    let job = JobId::parse(&format!("job_{}", ulid(1))).unwrap();
    let heat = |heater, target_c| {
        CommandBody::PrinterSetTemperature(SetTemperature {
            heater,
            index: 0,
            target_c,
        })
    };
    let bodies = [
        CommandBody::JobPause(JobRef {
            job_id: job.clone(),
        }),
        CommandBody::JobCancel(JobRef {
            job_id: job.clone(),
        }),
        CommandBody::PrinterEmergencyStop(Empty {}),
        heat(Heater::Nozzle, 0.0),
        heat(Heater::Bed, 0.0),
        heat(Heater::Chamber, 0.0),
        heat(Heater::Nozzle, 200.0),
        CommandBody::JobResume(JobResume {
            job_id: job,
            token: None,
        }),
        CommandBody::PrinterHome(Home {
            axes: vec![Axis::X],
        }),
        CommandBody::PrinterGcode(RawGcode {
            line: GcodeLine::parse("M104 S0").unwrap(),
        }),
        CommandBody::DiscoveryScan(Empty {}),
    ];
    for body in bodies {
        assert_eq!(
            refab_link::is_stop_direction(&body),
            ActionClass::of(&body) == ActionClass::Stop,
            "{}",
            body.type_name()
        );
    }
}
