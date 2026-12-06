//! The Marlin USB driver against the fake Marlin device, on paused tokio
//! time. Test names follow work package M1-03's "Done when" list.

mod common;

use std::time::Duration;

use common::{
    JobFile, Rig, connected, cube_fixture, job_file, move_line, moves, numbered, progress,
};
use refab_driver::{
    Axes, DriverError, Heater, LocalJob, PrinterDriver, PrinterEvent, PrinterState, RelativeMove,
    error_code,
};
use refab_driver_marlin_usb::framing::strip_comment;
use refab_driver_marlin_usb::sim::{FakeMarlinConfig, Fault, Firmware, Trigger};
use refab_driver_marlin_usb::{ERROR_PRINTER_PAUSED, ERROR_PROTOCOL, MarlinConfig};
use tokio::time::Instant;

fn fw1() -> FakeMarlinConfig {
    FakeMarlinConfig {
        firmware: Firmware::ender3_marlin_1_1(),
        ..FakeMarlinConfig::default()
    }
}

async fn default_rig() -> Rig {
    connected(FakeMarlinConfig::default(), MarlinConfig::default()).await
}

fn is_error(e: &PrinterEvent, code: &str) -> bool {
    matches!(e, PrinterEvent::State(PrinterState::Error { code: c, .. }) if c == code)
}

// ---------------------------------------------------------------------------
// Framing and flow
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn line_numbers_sequential_and_m110_reset() {
    let mut rig = default_rig().await;
    let file = job_file(&moves(10));
    let from = rig.events.mark();
    rig.start(&file).await;
    rig.events
        .wait(from, "JobFinished", |e| *e == PrinterEvent::JobFinished)
        .await;

    let received = rig.device.received();
    // Every line the driver sends is numbered, with a valid checksum.
    let lines: Vec<(u32, String)> = received
        .iter()
        .map(|l| numbered(l).unwrap_or_else(|| panic!("unnumbered line {l}")))
        .collect();
    // Two runs of numbers, each starting at `N0 M110 N0`: the handshake (and
    // the power check before the job) and the job. Within each, every number
    // is the previous one plus one.
    let resets: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, (_, g))| g == "M110 N0")
        .map(|(i, _)| i)
        .collect();
    assert_eq!(resets, vec![0, 5], "{received:?}");
    assert_eq!(received[0], "N0 M110 N0*125");
    assert_eq!(received[5], "N0 M110 N0*125");
    assert_eq!(lines[1].1, "M115");
    assert_eq!(lines[2].1, "M155 S2");
    assert_eq!(lines[3].1, "M104 S42");
    assert_eq!(lines[4].1, "M104 S0");
    for run in [&lines[..5], &lines[5..]] {
        for (i, (n, _)) in run.iter().enumerate() {
            assert_eq!(*n as usize, i, "{run:?}");
        }
    }
    // The job: G90, G92 E0, ten moves, then M400.
    let job: Vec<&str> = lines[6..].iter().map(|(_, g)| g.as_str()).collect();
    assert_eq!(job.len(), 13);
    assert_eq!(job[0], "G90");
    assert_eq!(job[2], move_line(0));
    assert_eq!(*job.last().unwrap(), "M400");
}

#[tokio::test(start_paused = true)]
async fn resend_rewinds_to_line() {
    let mut rig = default_rig().await;
    rig.device.on(Trigger::Move(5), Fault::ChecksumError);
    rig.device.on(Trigger::Move(8), Fault::ChecksumError);
    let file = job_file(&moves(10));
    let from = rig.events.mark();
    rig.start(&file).await;
    rig.events
        .wait(from, "JobFinished", |e| *e == PrinterEvent::JobFinished)
        .await;
    assert_eq!(rig.device.pending_faults(), 0);

    // The corrupted lines were sent twice, with the same number…
    let received = rig.device.received();
    for i in [4, 7] {
        let sent: Vec<&String> = received
            .iter()
            .filter(|l| numbered(l).is_some_and(|(_, g)| g == move_line(i)))
            .collect();
        assert_eq!(sent.len(), 2, "move {i}: {sent:?}");
        assert_eq!(sent[0], sent[1]);
    }
    // …and every move ran exactly once, in order.
    let expected: Vec<String> = (0..10).map(move_line).collect();
    assert_eq!(rig.moves_executed(), expected);
    assert!(
        !rig.events
            .since(from)
            .iter()
            .any(|e| matches!(e, PrinterEvent::State(PrinterState::Error { .. }))),
    );
}

#[tokio::test(start_paused = true)]
async fn resend_outside_window_is_error() {
    let mut rig = default_rig().await;
    rig.device.on(Trigger::Move(5), Fault::Resend(9999));
    let file = job_file(&moves(10));
    let from = rig.events.mark();
    let prepared = rig.start(&file).await;
    rig.events
        .wait(from, "State(Error protocol)", |e| {
            is_error(e, ERROR_PROTOCOL)
        })
        .await;
    let events = rig.events.since(from).to_vec();
    let failed = events
        .iter()
        .position(|e| matches!(e, PrinterEvent::JobFailed { .. }))
        .expect("JobFailed");
    let error = events
        .iter()
        .position(|e| is_error(e, ERROR_PROTOCOL))
        .unwrap();
    assert!(failed < error, "JobFailed comes before the error state");
    assert!(!events.contains(&PrinterEvent::JobFinished));

    rig.run_for(Duration::from_secs(30)).await;
    // Nothing after the bad line runs; the driver re-syncs with M110.
    assert_eq!(rig.moves_executed().len(), 4);
    assert_eq!(rig.device.received().last().unwrap(), "N0 M110 N0*125");
    assert!(matches!(
        rig.driver.start_job(&prepared).await,
        Err(DriverError::WrongState { .. })
    ));
    // A reconnect clears the error.
    rig.driver.connect().await.unwrap();
    assert_eq!(rig.driver.state().await.unwrap(), PrinterState::Idle);
}

// ---------------------------------------------------------------------------
// busy: and timeouts
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn busy_extends_timeout() {
    let config = MarlinConfig {
        reply_timeout: Duration::from_secs(10),
        ..MarlinConfig::default()
    };
    let mut rig = connected(FakeMarlinConfig::default(), config).await;
    // One move holds the printer for a minute, six reply timeouts; the
    // printer says `busy: processing` every 2 s meanwhile.
    rig.device
        .on(Trigger::Move(3), Fault::Busy(Duration::from_secs(60)));
    let file = job_file(&moves(6));
    let from = rig.events.mark();
    let started = Instant::now();
    rig.start(&file).await;
    rig.events
        .wait(from, "JobFinished", |e| *e == PrinterEvent::JobFinished)
        .await;
    assert!(Instant::now() - started >= Duration::from_secs(60));
    assert!(
        !rig.events
            .since(from)
            .iter()
            .any(|e| matches!(e, PrinterEvent::State(PrinterState::Error { .. })))
    );
    assert_eq!(rig.moves_executed().len(), 6);
}

#[tokio::test(start_paused = true)]
async fn busy_without_keepalive_times_out() {
    // The same long move from a printer that sends no `busy:` keepalives.
    let device = FakeMarlinConfig {
        busy_interval: Duration::from_secs(3600),
        ..FakeMarlinConfig::default()
    };
    let config = MarlinConfig {
        reply_timeout: Duration::from_secs(10),
        ..MarlinConfig::default()
    };
    let mut rig = connected(device, config).await;
    rig.device
        .on(Trigger::Move(3), Fault::Busy(Duration::from_secs(60)));
    let file = job_file(&moves(6));
    let from = rig.events.mark();
    rig.start(&file).await;
    rig.events
        .wait(from, "timeout", |e| is_error(e, error_code::TIMEOUT))
        .await;
}

#[tokio::test(start_paused = true)]
async fn silence_past_timeout_is_error() {
    let timeout = Duration::from_secs(10);
    let config = MarlinConfig {
        reply_timeout: timeout,
        ..MarlinConfig::default()
    };
    let mut rig = connected(FakeMarlinConfig::default(), config).await;
    // The power check passes on the home, so the job starts at once.
    rig.driver.home(Axes::ALL).await.unwrap();
    rig.device.on(Trigger::Move(4), Fault::Silence);
    let file = job_file(&moves(10));
    let from = rig.events.mark();
    let started = Instant::now();
    rig.start(&file).await;
    rig.events
        .wait(from, "timeout", |e| is_error(e, error_code::TIMEOUT))
        .await;
    // Paused time: the error comes exactly one reply timeout after the
    // unanswered line (sent after M110 and three 5 ms moves).
    let elapsed = Instant::now() - started;
    assert!(
        elapsed >= timeout && elapsed <= timeout + Duration::from_millis(50),
        "{elapsed:?}"
    );
    assert!(matches!(
        rig.driver.state().await.unwrap(),
        PrinterState::Error { code, .. } if code == error_code::TIMEOUT
    ));
    assert!(!rig.events.since(from).contains(&PrinterEvent::JobFinished));
    assert!(rig.driver.pause().await.is_err());
}

// ---------------------------------------------------------------------------
// Capabilities and temperatures
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn connect_reads_capabilities_from_each_fixture() {
    for (device, version, parser) in [
        (FakeMarlinConfig::default(), "2.0.8.2", true),
        (fw1(), "1.1.6", false),
    ] {
        let rig = connected(device, MarlinConfig::default()).await;
        let report = rig.driver.firmware_report().unwrap();
        assert_eq!(report.firmware_version, version);
        assert_eq!(report.emergency_parser(), parser);
        assert_eq!(report.machine_type.as_deref(), Some("Ender-3"));
    }
}

#[tokio::test(start_paused = true)]
async fn connect_retries_m110_while_the_board_boots() {
    let device = FakeMarlinConfig {
        boot_time: Duration::from_secs(5),
        ..FakeMarlinConfig::default()
    };
    let rig = connected(device, MarlinConfig::default()).await;
    let m110s = rig
        .device
        .received()
        .iter()
        .filter(|l| *l == "N0 M110 N0*125")
        .count();
    assert!(m110s >= 3, "M110 repeated while booting ({m110s})");
    assert_eq!(
        rig.driver.firmware_report().unwrap().firmware_name,
        "Marlin"
    );
}

#[tokio::test(start_paused = true)]
async fn connect_times_out_when_nothing_answers() {
    let device = FakeMarlinConfig {
        boot_time: Duration::from_secs(3600),
        ..FakeMarlinConfig::default()
    };
    let config = MarlinConfig::default();
    let refab_driver_marlin_usb::sim::Wired { mut driver, .. } =
        refab_driver_marlin_usb::sim::wire(device, config.clone());
    let started = Instant::now();
    let err = driver.connect().await.unwrap_err();
    assert!(matches!(err, DriverError::Timeout(_)), "{err}");
    // A silent port says why in plain words: it may have halted, and how
    // to reset it (printer-driver-interface.md, "Connecting").
    assert!(
        err.to_string().contains("nothing answered for 15 s"),
        "{err}"
    );
    assert!(err.to_string().contains("reset button"), "{err}");
    assert_eq!(Instant::now() - started, config.connect_timeout);
    assert_eq!(driver.state().await.unwrap(), PrinterState::Offline);
}

fn nozzle_reading(e: &PrinterEvent) -> Option<f32> {
    match e {
        PrinterEvent::Telemetry { temps, .. } => temps
            .iter()
            .find(|t| t.heater == Heater::Nozzle(0))
            .map(|t| t.actual_c),
        _ => None,
    }
}

#[tokio::test(start_paused = true)]
async fn m155_reports_parsed() {
    let mut rig = default_rig().await;
    assert!(rig.device.executed().contains(&"M155 S2".to_owned()));
    let from = rig.events.mark();
    rig.device.set_temperature(Heater::Nozzle(0), 215.5);
    let ev = rig
        .events
        .wait(from, "a report of 215.5", |e| {
            nozzle_reading(e) == Some(215.5)
        })
        .await;
    let PrinterEvent::Telemetry {
        temps,
        progress_pct,
        ..
    } = ev
    else {
        unreachable!()
    };
    assert!(temps.iter().any(|t| t.heater == Heater::Bed));
    assert_eq!(progress_pct, None, "no job");
    // Reports keep coming on their own; the driver never polls.
    rig.run_for(Duration::from_secs(10)).await;
    let reports = rig
        .events
        .since(from)
        .iter()
        .filter(|e| nozzle_reading(e).is_some())
        .count();
    assert!(reports >= 5, "{reports} reports in 10 s at M155 S2");
    assert!(!rig.device.executed().iter().any(|l| l == "M105"));
}

#[tokio::test(start_paused = true)]
async fn m105_fallback_without_autoreport() {
    let device = FakeMarlinConfig {
        firmware: Firmware::ender3_marlin_2().with_cap("AUTOREPORT_TEMP", false),
        ..FakeMarlinConfig::default()
    };
    let mut rig = connected(device, MarlinConfig::default()).await;
    assert!(!rig.driver.firmware_report().unwrap().auto_temp_report());
    assert!(!rig.device.executed().iter().any(|l| l.starts_with("M155")));
    let from = rig.events.mark();
    rig.device.set_temperature(Heater::Nozzle(0), 33.0);
    rig.events
        .wait(from, "an M105 reading of 33", |e| {
            nozzle_reading(e) == Some(33.0)
        })
        .await;
    rig.run_for(Duration::from_secs(10)).await;
    let polls = rig
        .device
        .executed()
        .iter()
        .filter(|l| *l == "M105")
        .count();
    assert!((5..=7).contains(&polls), "{polls} polls in ~10 s at 2 s");
    // (A pinned reading cannot rise: the power check would refuse the job.)
    rig.device.release_temperature(Heater::Nozzle(0));
    // Polls share the line with a job without disturbing it.
    let file = job_file(&moves(600));
    let job_from = rig.events.mark();
    rig.start(&file).await;
    rig.events
        .wait(job_from, "JobFinished", |e| *e == PrinterEvent::JobFinished)
        .await;
    assert_eq!(rig.moves_executed().len(), 600);
}

// ---------------------------------------------------------------------------
// Streaming, pause, resume, cancel
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn streams_20mm_cube_to_completion() {
    let mut rig = default_rig().await;
    let path = cube_fixture();
    let text = std::fs::read_to_string(&path).unwrap();
    let gcode: Vec<String> = text
        .lines()
        .filter_map(strip_comment)
        .map(str::to_owned)
        .collect();
    let job = LocalJob {
        job_id: "cube".into(),
        name: "cube_20mm.gcode".into(),
        path,
    };
    let prepared = rig.driver.prepare_job(&job).await.unwrap();
    assert_eq!(prepared.size_bytes, text.len() as u64);
    let from = rig.events.mark();
    rig.driver.start_job(&prepared).await.unwrap();
    rig.events
        .wait(from, "JobFinished", |e| *e == PrinterEvent::JobFinished)
        .await;
    rig.events.wait_state(from, PrinterState::Idle).await;

    let events = rig.events.since(from).to_vec();
    // Progress: from 0 to 100, never down, in many steps.
    let pcts: Vec<f32> = events.iter().filter_map(progress).collect();
    assert_eq!(pcts.first(), Some(&0.0));
    assert_eq!(pcts.last(), Some(&100.0));
    assert!(pcts.windows(2).all(|w| w[0] <= w[1]), "{pcts:?}");
    assert!(pcts.len() >= 90, "{} progress events", pcts.len());
    // Layers from the slicer's `;LAYER:` comments.
    let max_layer = events
        .iter()
        .filter_map(|e| match e {
            PrinterEvent::Telemetry { layer, .. } => *layer,
            _ => None,
        })
        .max();
    assert_eq!(max_layer, Some(99));
    // States: Printing, Finishing, Idle; JobFinished before Idle.
    let states: Vec<&PrinterState> = events
        .iter()
        .filter_map(|e| match e {
            PrinterEvent::State(s) => Some(s),
            _ => None,
        })
        .collect();
    assert_eq!(
        states,
        vec![
            &PrinterState::Printing,
            &PrinterState::Finishing,
            &PrinterState::Idle
        ]
    );
    // The printer ran every G-code line of the file, once, in order, then
    // the driver's M400.
    let executed = rig.device.executed();
    let start = executed.iter().rposition(|l| l == "M110 N0").unwrap() + 1;
    let mut expected = gcode.clone();
    expected.push("M400".into());
    assert_eq!(executed[start..].to_vec(), expected);
    // It heated and waited (temperature reports during M109 kept the
    // connection alive).
    assert!(gcode.iter().any(|l| l.starts_with("M109")));
}

#[tokio::test(start_paused = true)]
async fn pause_resume_mid_stream() {
    let mut rig = default_rig().await;
    let file = job_file(&moves(300));
    let from = rig.events.mark();
    rig.start(&file).await;
    rig.events.wait_progress(from, 20.0).await;

    rig.driver.pause().await.unwrap();
    assert_eq!(rig.driver.state().await.unwrap(), PrinterState::Paused);
    rig.run_for(Duration::from_secs(1)).await;
    let at_pause = rig.moves_executed().len();
    assert!(at_pause > 0 && at_pause < 300);
    rig.run_for(Duration::from_secs(60)).await;
    assert_eq!(
        rig.moves_executed().len(),
        at_pause,
        "no lines while paused"
    );
    assert_eq!(rig.driver.state().await.unwrap(), PrinterState::Paused);

    let resumed = rig.events.mark();
    rig.driver.resume().await.unwrap();
    rig.events
        .wait(resumed, "JobFinished", |e| *e == PrinterEvent::JobFinished)
        .await;
    let expected: Vec<String> = (0..300).map(move_line).collect();
    assert_eq!(rig.moves_executed(), expected, "every move once, in order");
    // Pausing twice or resuming while printing is refused.
    assert!(matches!(
        rig.driver.resume().await,
        Err(DriverError::WrongState { .. })
    ));
}

#[tokio::test(start_paused = true)]
async fn cancel_stops_stream() {
    let mut rig = default_rig().await;
    let file = job_file(&moves(300));
    let from = rig.events.mark();
    rig.start(&file).await;
    rig.events.wait_progress(from, 20.0).await;

    let cancelled = rig.events.mark();
    rig.driver.cancel().await.unwrap();
    assert_eq!(rig.driver.state().await.unwrap(), PrinterState::Idle);
    rig.run_for(Duration::from_secs(1)).await;
    let at_cancel = rig.moves_executed().len();
    rig.run_for(Duration::from_secs(60)).await;
    assert_eq!(rig.moves_executed().len(), at_cancel);
    assert!(at_cancel < 300);
    let after = rig.events.since(cancelled);
    assert!(!after.contains(&PrinterEvent::JobFinished));
    assert!(!after.iter().any(|e| progress(e).is_some()));

    // The printer takes a new job.
    let next = job_file(&moves(5));
    let again = rig.events.mark();
    rig.start(&next).await;
    rig.events
        .wait(again, "JobFinished", |e| *e == PrinterEvent::JobFinished)
        .await;
}

// ---------------------------------------------------------------------------
// Emergency stop
// ---------------------------------------------------------------------------

/// Starts a job whose 5th move keeps the printer busy for 30 s, and waits
/// until that move is on the printer.
async fn rig_busy_on_move_5(device: FakeMarlinConfig) -> (Rig, JobFile) {
    let mut rig = connected(device, MarlinConfig::default()).await;
    rig.device
        .on(Trigger::Move(5), Fault::Busy(Duration::from_secs(30)));
    let file = job_file(&moves(50));
    rig.start(&file).await;
    while !rig.device.executed().contains(&move_line(4)) {
        rig.run_for(Duration::from_millis(10)).await;
    }
    (rig, file)
}

#[tokio::test(start_paused = true)]
async fn estop_sends_m112_ahead_of_queue() {
    let (mut rig, _file) = rig_busy_on_move_5(FakeMarlinConfig::default()).await;
    // Queue a manual command behind the busy line: it waits for the `ok`.
    tokio::select! {
        biased;
        r = rig.driver.set_temperature(Heater::Bed, 50.0) => panic!("answered early: {r:?}"),
        () = tokio::time::sleep(Duration::from_millis(100)) => {}
    }
    let received_before = rig.device.received().len();

    let from = rig.events.mark();
    let started = Instant::now();
    tokio::time::timeout(Duration::from_millis(100), rig.driver.emergency_stop())
        .await
        .expect("emergency_stop returns at once")
        .unwrap();
    assert!(Instant::now() - started < Duration::from_millis(100));
    rig.events
        .wait(from, "State(Error emergency_stop)", |e| {
            is_error(e, error_code::EMERGENCY_STOP)
        })
        .await;

    // The next thing on the wire after the busy line is a bare M112: not
    // the queued M140, not the next move.
    rig.run_for(Duration::from_secs(60)).await;
    let received = rig.device.received();
    assert_eq!(received.len(), received_before + 1, "{received:?}");
    assert_eq!(received.last().unwrap(), "M112");
    assert!(!rig.device.executed().iter().any(|l| l.starts_with("M140")));
    // Marlin 2's emergency parser halted the printer at once, mid-move.
    assert!(rig.device.is_halted());
    assert_eq!(rig.moves_executed().len(), 5);
    // Stays stopped; nothing runs until a reconnect.
    assert!(matches!(
        rig.driver.state().await.unwrap(),
        PrinterState::Error { code, .. } if code == error_code::EMERGENCY_STOP
    ));
    assert!(rig.driver.home(Axes::ALL).await.is_err());
    assert!(!rig.events.since(from).contains(&PrinterEvent::JobFinished));
    rig.driver.connect().await.unwrap();
    assert_eq!(rig.driver.state().await.unwrap(), PrinterState::Idle);
    assert!(!rig.device.is_halted(), "reconnect resets the board");
}

#[tokio::test(start_paused = true)]
async fn estop_without_emergency_parser_halts_after_the_current_line() {
    let (mut rig, _file) = rig_busy_on_move_5(fw1()).await;
    rig.driver.emergency_stop().await.unwrap();
    // The driver stops at once; this firmware acts on M112 only when the
    // busy line is done (the hardware checklist measures this).
    assert!(!rig.device.is_halted());
    rig.run_for(Duration::from_secs(31)).await;
    assert!(rig.device.is_halted());
    assert_eq!(rig.device.received().last().unwrap(), "M112");
    assert_eq!(rig.moves_executed().len(), 5);
}

// ---------------------------------------------------------------------------
// Faults from the printer
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn host_action_pause_from_printer() {
    let mut rig = default_rig().await;
    let file = job_file(&moves(300));
    let from = rig.events.mark();
    rig.start(&file).await;
    rig.events.wait_progress(from, 10.0).await;

    let paused = rig.events.mark();
    rig.device.send_line("//action:pause");
    rig.events.wait_state(paused, PrinterState::Paused).await;
    let events = rig.events.since(paused).to_vec();
    let fault = events
        .iter()
        .position(|e| matches!(e, PrinterEvent::PrinterError { code, .. } if code == ERROR_PRINTER_PAUSED))
        .expect("PrinterError printer_paused");
    let state = events
        .iter()
        .position(|e| *e == PrinterEvent::State(PrinterState::Paused))
        .unwrap();
    assert!(fault < state, "the fault event comes first: {events:?}");

    rig.run_for(Duration::from_secs(1)).await;
    let at_pause = rig.moves_executed().len();
    // The printer asking to resume does not resume: that is a person's call.
    rig.device.send_line("//action:resume");
    rig.run_for(Duration::from_secs(30)).await;
    assert_eq!(rig.moves_executed().len(), at_pause);
    assert_eq!(rig.driver.state().await.unwrap(), PrinterState::Paused);

    let resumed = rig.events.mark();
    rig.driver.resume().await.unwrap();
    rig.events
        .wait(resumed, "JobFinished", |e| *e == PrinterEvent::JobFinished)
        .await;
    assert_eq!(rig.moves_executed().len(), 300);
}

#[tokio::test(start_paused = true)]
async fn runout_host_action_is_runout_then_paused() {
    let mut rig = default_rig().await;
    let file = job_file(&moves(300));
    let from = rig.events.mark();
    rig.start(&file).await;
    rig.events.wait_progress(from, 10.0).await;
    let at = rig.events.mark();
    rig.device.runout();
    rig.events.wait_state(at, PrinterState::Paused).await;
    let events = rig.events.since(at);
    let runout = events
        .iter()
        .position(|e| *e == PrinterEvent::FilamentRunout)
        .expect("FilamentRunout");
    let state = events
        .iter()
        .position(|e| *e == PrinterEvent::State(PrinterState::Paused))
        .unwrap();
    assert!(runout < state);
    assert!(PrinterEvent::FilamentRunout.is_fault());
}

#[tokio::test(start_paused = true)]
async fn cancel_from_printer_stops_the_job() {
    let mut rig = default_rig().await;
    let file = job_file(&moves(300));
    let from = rig.events.mark();
    rig.start(&file).await;
    rig.events.wait_progress(from, 10.0).await;
    let at = rig.events.mark();
    rig.device.send_line("//action:cancel");
    rig.events.wait_state(at, PrinterState::Idle).await;
    assert!(
        rig.events
            .since(at)
            .iter()
            .any(|e| matches!(e, PrinterEvent::JobFailed { .. }))
    );
    rig.run_for(Duration::from_secs(1)).await;
    let n = rig.moves_executed().len();
    rig.run_for(Duration::from_secs(30)).await;
    assert_eq!(rig.moves_executed().len(), n);
}

#[tokio::test(start_paused = true)]
async fn thermal_error_then_halt_is_warning_then_error_state() {
    let mut rig = default_rig().await;
    rig.device.on(
        Trigger::Move(20),
        Fault::Halt("Thermal Runaway, system stopped! Heater_ID: 0".into()),
    );
    let file = job_file(&moves(100));
    let from = rig.events.mark();
    rig.start(&file).await;
    rig.events
        .wait(from, "firmware error", |e| {
            is_error(e, error_code::FIRMWARE)
        })
        .await;
    let events = rig.events.since(from);
    let warning = events
        .iter()
        .position(|e| {
            matches!(
                e,
                PrinterEvent::ThermalWarning {
                    heater: Some(Heater::Nozzle(0)),
                    ..
                }
            )
        })
        .expect("ThermalWarning");
    let error = events
        .iter()
        .position(|e| is_error(e, error_code::FIRMWARE))
        .unwrap();
    assert!(warning < error);
    assert!(!events.contains(&PrinterEvent::JobFinished));
    assert!(matches!(
        rig.driver.set_temperature(Heater::Bed, 0.0).await,
        Err(DriverError::WrongState { .. })
    ));
}

#[tokio::test(start_paused = true)]
async fn other_printer_error_is_a_fault_event() {
    let mut rig = default_rig().await;
    let from = rig.events.mark();
    rig.device.send_line("Error:Probing Failed");
    rig.events
        .wait(from, "PrinterError", |e| {
            matches!(e, PrinterEvent::PrinterError { message, .. } if message == "Probing Failed")
        })
        .await;
    assert_eq!(rig.driver.state().await.unwrap(), PrinterState::Idle);
}

/// An Ender-3 V2 Neo whose X axis never reaches its switch says why only in
/// the `echo:` line before the halt: the halt's message carries it
/// (printer-driver-interface.md, "Faults from the printer").
#[tokio::test(start_paused = true)]
async fn a_halt_says_what_the_printer_said_before_it() {
    let mut rig = default_rig().await;
    let from = rig.events.mark();
    rig.device.send_line("echo:Homing Failed");
    rig.device.send_line("Error:Printer halted. kill() called!");
    rig.events
        .wait(from, "firmware error", |e| {
            is_error(e, error_code::FIRMWARE)
        })
        .await;
    match rig.driver.state().await.unwrap() {
        PrinterState::Error { code, message } => {
            assert_eq!(code, error_code::FIRMWARE);
            assert_eq!(
                message,
                "Printer halted. kill() called! The printer said: Homing Failed"
            );
        }
        other => panic!("expected the firmware error, got {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn unplug_mid_print_emits_error() {
    let mut rig = default_rig().await;
    let file = job_file(&moves(300));
    let from = rig.events.mark();
    let prepared = rig.start(&file).await;
    rig.events.wait_progress(from, 20.0).await;

    let lost = rig.events.mark();
    rig.device.unplug();
    rig.events
        .wait(lost, "State(Error disconnected)", |e| {
            is_error(e, error_code::DISCONNECTED)
        })
        .await;
    assert!(matches!(
        rig.driver.state().await.unwrap(),
        PrinterState::Error { code, .. } if code == error_code::DISCONNECTED
    ));
    assert!(!rig.events.since(lost).contains(&PrinterEvent::JobFinished));
    assert!(rig.driver.pause().await.is_err());
    assert!(rig.driver.start_job(&prepared).await.is_err());
    assert!(rig.driver.connect().await.is_err(), "still unplugged");

    // Plugged back in: a clean start. The old job is not resumed or replayed.
    rig.device.replug();
    let executed_before = rig.device.executed().len();
    let back = rig.events.mark();
    rig.driver.connect().await.unwrap();
    rig.run_for(Duration::from_secs(60)).await;
    let after: Vec<String> = rig.device.executed()[executed_before..].to_vec();
    assert_eq!(after, vec!["M110 N0", "M115", "M155 S2"]);
    assert!(!rig.events.since(back).iter().any(|e| matches!(
        e,
        PrinterEvent::State(PrinterState::Printing | PrinterState::Paused)
    ) || progress(e).is_some()));
    assert_eq!(rig.driver.state().await.unwrap(), PrinterState::Idle);
}

// ---------------------------------------------------------------------------
// Manual control and job checks
// ---------------------------------------------------------------------------

#[tokio::test(start_paused = true)]
async fn manual_commands_become_marlin_gcode() {
    let mut rig = default_rig().await;
    let mark = rig.device.executed().len();
    rig.driver
        .set_temperature(Heater::Nozzle(0), 200.0)
        .await
        .unwrap();
    rig.driver.set_temperature(Heater::Bed, 60.5).await.unwrap();
    rig.driver
        .home(Axes {
            x: true,
            y: true,
            z: false,
        })
        .await
        .unwrap();
    rig.driver
        .move_axes(RelativeMove {
            x_mm: 1.0,
            y_mm: -2.5,
            z_mm: 0.0,
            feedrate_mm_min: 600.0,
        })
        .await
        .unwrap();
    rig.driver.send_gcode("M117 hello ; note").await.unwrap();
    assert_eq!(
        rig.device.executed()[mark..].to_vec(),
        vec![
            // The power check, once: the nozzle 20 °C above room, then off.
            "M104 S42",
            "M104 S0",
            "M104 T0 S200",
            "M140 S60.5",
            "G28 X Y",
            "G91",
            "G1 X1 Y-2.5 F600",
            "G90",
            "M117 hello",
        ]
    );
    for bad in [
        "M110 N5",
        "M112",
        "M105\nM500",
        "G1 X1*3",
        "; only a comment",
    ] {
        assert!(
            matches!(
                rig.driver.send_gcode(bad).await,
                Err(DriverError::InvalidArgument(_))
            ),
            "{bad:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn jog_while_paused_restores_the_jobs_modes() {
    let mut rig = default_rig().await;
    let text = format!("M83\n{}", moves(300));
    let file = job_file(&text);
    let from = rig.events.mark();
    rig.start(&file).await;
    rig.events.wait_progress(from, 10.0).await;
    rig.driver.pause().await.unwrap();
    rig.run_for(Duration::from_secs(1)).await;
    let mark = rig.device.executed().len();
    rig.driver
        .move_axes(RelativeMove {
            x_mm: 0.0,
            y_mm: 0.0,
            z_mm: 5.0,
            feedrate_mm_min: 300.0,
        })
        .await
        .unwrap();
    assert_eq!(
        rig.device.executed()[mark..].to_vec(),
        vec!["G91", "G1 Z5 F300", "G90", "M83"]
    );
    let resumed = rig.events.mark();
    rig.driver.resume().await.unwrap();
    rig.events
        .wait(resumed, "JobFinished", |e| *e == PrinterEvent::JobFinished)
        .await;
}

#[tokio::test(start_paused = true)]
async fn prepare_job_refuses_files_it_cannot_stream_safely() {
    let mut rig = default_rig().await;
    for text in [
        "M104 S300\nG1 X1\n",  // above the hotend's maximum
        "M140 S150\n",         // above the bed's maximum
        "G1 X1\nM117 a*b\n",   // `*` would be read as a checksum
        "; comments only\n\n", // nothing to print
    ] {
        let file = job_file(text);
        assert!(
            matches!(
                rig.driver.prepare_job(&file.job).await,
                Err(DriverError::InvalidArgument(_))
            ),
            "{text:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn prepare_job_is_refused_before_connect() {
    let refab_driver_marlin_usb::sim::Wired { mut driver, .. } =
        refab_driver_marlin_usb::sim::wire(FakeMarlinConfig::default(), MarlinConfig::default());
    let file = job_file(&moves(3));
    assert!(matches!(
        driver.prepare_job(&file.job).await,
        Err(DriverError::NotConnected)
    ));
}

// ---------------------------------------------------------------------------
// Power check (USB power only)
// ---------------------------------------------------------------------------

fn is_no_power(e: &DriverError) -> bool {
    matches!(e, DriverError::Printer { code, message }
        if code == "no_power" && message.contains("switch next to its power cord"))
}

fn count(rig: &Rig, line: &str) -> usize {
    rig.device.executed().iter().filter(|l| *l == line).count()
}

#[tokio::test(start_paused = true)]
async fn a_printer_without_power_is_refused_before_it_halts() {
    let mut rig = default_rig().await;
    // The power supply is off; the board runs on the PC's USB power.
    rig.device.power_supply(false);

    let err = rig.driver.home(Axes::ALL).await.unwrap_err();
    assert!(is_no_power(&err), "{err}");
    let err = rig
        .driver
        .set_temperature(Heater::Nozzle(0), 200.0)
        .await
        .unwrap_err();
    assert!(is_no_power(&err), "{err}");
    // Nothing of either action was sent, and the heaters were left off.
    let executed = rig.device.executed();
    assert!(
        !executed.iter().any(|l| l.starts_with("G28")),
        "{executed:?}"
    );
    assert!(
        !executed.contains(&"M104 T0 S200".to_owned()),
        "{executed:?}"
    );
    assert_eq!(executed.last().map(String::as_str), Some("M140 S0"));

    // Past Marlin's heater watch: the printer never halted.
    rig.run_for(Duration::from_secs(60)).await;
    assert!(!rig.device.is_halted());
    assert_eq!(rig.driver.state().await.unwrap(), PrinterState::Idle);

    // Switched on, the same home goes through.
    rig.device.power_supply(true);
    rig.driver.home(Axes::ALL).await.unwrap();
    assert_eq!(count(&rig, "G28 X Y Z"), 1);

    // Without the check (a raw G28), the unpowered printer halts itself,
    // as a real one does.
    rig.device.power_supply(false);
    let from = rig.events.mark();
    rig.driver.send_gcode("G28").await.ok();
    rig.events
        .wait(from, "the halt", |e| is_error(e, error_code::FIRMWARE))
        .await;
    assert!(rig.device.is_halted());
}

#[tokio::test(start_paused = true)]
async fn a_powered_printer_passes_the_check_and_homes() {
    let mut rig = default_rig().await;
    let mark = rig.device.executed().len();
    rig.driver.home(Axes::ALL).await.unwrap();
    assert_eq!(
        rig.device.executed()[mark..].to_vec(),
        vec!["M104 S42", "M104 S0", "G28 X Y Z"]
    );
}

#[tokio::test(start_paused = true)]
async fn a_heating_nozzle_counts_as_power() {
    let mut rig = default_rig().await;
    // Someone set the nozzle heating (a raw line, no check of its own).
    rig.driver.send_gcode("M104 S200").await.unwrap();
    rig.run_for(Duration::from_secs(3)).await;
    rig.driver.home(Axes::ALL).await.unwrap();
    // No pulse, and the target was never lowered.
    assert_eq!(count(&rig, "M104 S42"), 0);
    assert_eq!(count(&rig, "M104 S0"), 0);
    assert_eq!(count(&rig, "G28 X Y Z"), 1);
}

#[tokio::test(start_paused = true)]
async fn the_check_is_remembered_for_10_minutes() {
    let mut rig = default_rig().await;
    rig.driver.home(Axes::ALL).await.unwrap();
    rig.driver.home(Axes::ALL).await.unwrap();
    assert_eq!(count(&rig, "M104 S42"), 1);
    rig.run_for(Duration::from_secs(11 * 60)).await;
    rig.driver.home(Axes::ALL).await.unwrap();
    assert_eq!(count(&rig, "M104 S42"), 2);
    assert_eq!(count(&rig, "G28 X Y Z"), 3);
}
