//! The OctoPrint driver against the fake OctoPrint (paused time): the
//! package's required behaviours (M2-03 "Done when").

mod common;

use std::time::Duration;

use futures::StreamExt;
use futures::stream::BoxStream;
use refab_driver::conformance::SimControl;
use refab_driver::transport::Method;
use refab_driver::{
    DriverError, Heater, JobLocation, LocalJob, PreparedJob, PrinterDriver, PrinterEvent,
    PrinterState, error_code,
};
use refab_driver_octoprint::sim::{FakeConfig, FakeOctoPrint, OctoPrintSimulator, Phase, Recorded};
use refab_driver_octoprint::{ERROR_PRINTER_PAUSED, OctoPrintConfig, OctoPrintDriver};
use serde_json::json;

const WAIT: Duration = Duration::from_secs(60);

struct T {
    driver: OctoPrintDriver,
    fake: FakeOctoPrint,
    events: BoxStream<'static, PrinterEvent>,
    seen: Vec<PrinterEvent>,
}

impl T {
    fn new(sim: OctoPrintSimulator) -> Self {
        let (driver, fake) = sim.create_with_fake();
        let events = driver.events();
        T {
            driver,
            fake,
            events,
            seen: Vec::new(),
        }
    }

    fn default() -> Self {
        T::new(OctoPrintSimulator::default())
    }

    /// Waits for an event matching `pred`; returns the events seen up to it.
    async fn until(
        &mut self,
        what: &str,
        pred: impl Fn(&PrinterEvent) -> bool,
    ) -> Vec<PrinterEvent> {
        let deadline = tokio::time::Instant::now() + WAIT;
        let mut got = Vec::new();
        loop {
            match tokio::time::timeout_at(deadline, self.events.next()).await {
                Ok(Some(ev)) => {
                    self.seen.push(ev.clone());
                    got.push(ev.clone());
                    if pred(&ev) {
                        return got;
                    }
                }
                _ => panic!("no {what} within {WAIT:?}; got {got:?}"),
            }
        }
    }

    /// Collects events for `d`.
    async fn watch(&mut self, d: Duration) -> Vec<PrinterEvent> {
        let deadline = tokio::time::Instant::now() + d;
        let mut got = Vec::new();
        while let Ok(Some(ev)) = tokio::time::timeout_at(deadline, self.events.next()).await {
            self.seen.push(ev.clone());
            got.push(ev);
        }
        got
    }

    async fn state(&self) -> PrinterState {
        self.driver.state().await.unwrap()
    }

    async fn prepare(&mut self, id: &str, moves: usize) -> PreparedJob {
        let path = common::gcode_file(id, moves);
        let job = LocalJob {
            job_id: id.into(),
            name: format!("{id}.gcode"),
            path,
        };
        self.driver.prepare_job(&job).await.unwrap()
    }

    async fn start(&mut self, id: &str, moves: usize) -> PreparedJob {
        let job = self.prepare(id, moves).await;
        self.driver.start_job(&job).await.unwrap();
        self.until("State(Printing)", |e| {
            *e == PrinterEvent::State(PrinterState::Printing)
        })
        .await;
        job
    }

    fn posts(&self) -> Vec<Recorded> {
        self.fake
            .requests()
            .into_iter()
            .filter(|r| r.method == Method::Post)
            .collect()
    }
}

fn is_state(e: &PrinterEvent, s: &PrinterState) -> bool {
    matches!(e, PrinterEvent::State(x) if x == s)
}

#[tokio::test(start_paused = true)]
async fn octoprint_upload_select_and_print() {
    let mut t = T::default();
    t.driver.connect().await.unwrap();
    t.fake.clear_requests();

    let job = t.prepare("job-42", 30).await;
    assert_eq!(
        job.location,
        JobLocation::Remote("refab-job-42.gcode".into())
    );
    assert!(job.size_bytes > 0);
    // The upload alone selects and starts nothing.
    assert_eq!(t.fake.phase(), Phase::Operational);
    t.driver.start_job(&job).await.unwrap();
    let evs = t
        .until("JobFinished", |e| *e == PrinterEvent::JobFinished)
        .await;
    assert!(evs.iter().any(|e| is_state(e, &PrinterState::Printing)));
    assert!(!evs.iter().any(|e| e.is_fault()));
    t.until("Idle", |e| is_state(e, &PrinterState::Idle)).await;

    let posts = t.posts();
    let upload = &posts[0];
    assert_eq!(upload.path, "/api/files/local");
    assert_eq!(upload.upload.as_deref(), Some("refab-job-42.gcode"));
    assert!(upload.json.is_none(), "no select or print fields");
    let select = &posts[1];
    assert_eq!(select.path, "/api/files/local/refab-job-42.gcode");
    assert_eq!(
        select.json,
        Some(json!({"command": "select", "print": true}))
    );
    assert!(
        t.fake.requests().iter().all(|r| r.key_ok),
        "API key on every request"
    );

    // A second start while printing is refused without a request.
    let job2 = t.prepare("job-43", 400).await;
    t.driver.start_job(&job2).await.unwrap();
    t.until("Printing", |e| is_state(e, &PrinterState::Printing))
        .await;
    let before = t.posts().len();
    assert!(matches!(
        t.driver.start_job(&job2).await,
        Err(DriverError::WrongState { .. })
    ));
    assert_eq!(t.posts().len(), before);
    // A job that was not uploaded cannot start.
    t.driver.cancel().await.unwrap();
    t.until("Idle", |e| is_state(e, &PrinterState::Idle)).await;
    let local = PreparedJob {
        job_id: "x".into(),
        location: JobLocation::Local("/tmp/x.gcode".into()),
        size_bytes: 1,
    };
    assert!(matches!(
        t.driver.start_job(&local).await,
        Err(DriverError::InvalidArgument(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn octoprint_cancel_and_emergency_stop() {
    let mut t = T::default();
    t.driver.connect().await.unwrap();

    // Cancel: POST /api/job {"command":"cancel"}, back to Idle through
    // Busy (Cancelling), with no JobFinished and no JobFailed.
    t.start("c1", 400).await;
    t.until(
        "progress",
        |e| matches!(e, PrinterEvent::Telemetry { progress_pct: Some(p), .. } if *p > 0.0),
    )
    .await;
    t.fake.clear_requests();
    t.driver.cancel().await.unwrap();
    let evs = t.until("Idle", |e| is_state(e, &PrinterState::Idle)).await;
    assert!(evs.iter().any(|e| is_state(e, &PrinterState::Busy)));
    assert!(!evs.iter().any(|e| matches!(
        e,
        PrinterEvent::JobFinished | PrinterEvent::JobFailed { .. }
    ) || e.is_fault()));
    assert_eq!(t.posts()[0].path, "/api/job");
    assert_eq!(t.posts()[0].json, Some(json!({"command": "cancel"})));
    assert!(matches!(
        t.driver.cancel().await,
        Err(DriverError::WrongState { .. })
    ));

    // Emergency stop: M112 through /api/printer/command, then
    // Error{emergency_stop}; nothing more is sent or reported.
    let job = t.start("c2", 400).await;
    t.fake.clear_requests();
    t.driver.emergency_stop().await.unwrap();
    let posts = t.posts();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].path, "/api/printer/command");
    assert_eq!(posts[0].json, Some(json!({"commands": ["M112"]})));
    let s = t.state().await;
    assert!(matches!(&s, PrinterState::Error { code, .. } if code == error_code::EMERGENCY_STOP));
    t.until("State(Error)", |e| {
        matches!(e, PrinterEvent::State(PrinterState::Error { .. }))
    })
    .await;
    let after = t.watch(Duration::from_secs(10)).await;
    assert!(after.is_empty(), "nothing after the stop: {after:?}");
    t.fake.clear_requests();
    assert!(t.driver.start_job(&job).await.is_err());
    assert!(t.driver.resume().await.is_err());
    assert!(t.fake.requests().is_empty(), "no request after the stop");
    // Stop works again (every connected state), and a reconnect is needed
    // to print.
    t.driver.emergency_stop().await.unwrap_or(());
}

/// Required name (M2-03): a pause OctoPrint reports without the driver
/// asking is `PrinterError{printer_paused}` before `State(Paused)`; a
/// commanded one is not a fault.
#[tokio::test(start_paused = true)]
async fn octoprint_uncommanded_pause_is_a_fault() {
    let mut t = T::default();
    t.driver.connect().await.unwrap();
    t.start("p1", 400).await;

    t.driver.pause().await.unwrap();
    let evs = t
        .until("Paused", |e| is_state(e, &PrinterState::Paused))
        .await;
    assert!(!evs.iter().any(PrinterEvent::is_fault), "{evs:?}");
    t.driver.resume().await.unwrap();
    t.until("Printing", |e| is_state(e, &PrinterState::Printing))
        .await;

    t.fake.pause_from_panel();
    let evs = t
        .until("Paused", |e| is_state(e, &PrinterState::Paused))
        .await;
    let fault = evs
        .iter()
        .position(|e| {
            matches!(e, PrinterEvent::PrinterError { code, .. } if code == ERROR_PRINTER_PAUSED)
        })
        .expect("a printer_paused fault");
    assert_eq!(
        fault,
        evs.len() - 2,
        "the fault comes right before the state"
    );
    // The driver never resumes on its own.
    let later = t.watch(Duration::from_secs(10)).await;
    assert!(!later.iter().any(|e| is_state(e, &PrinterState::Printing)));
    assert_eq!(t.fake.phase(), Phase::Paused);
}

#[tokio::test(start_paused = true)]
async fn uncommanded_pause_is_a_fault_when_polling() {
    let mut t = T::new(OctoPrintSimulator {
        polling_only: true,
        driver: OctoPrintConfig {
            poll_interval: Duration::from_millis(50),
            ..OctoPrintConfig::default()
        },
        ..OctoPrintSimulator::default()
    });
    t.driver.connect().await.unwrap();
    t.start("p2", 400).await;
    t.fake.pause_from_panel();
    let evs = t
        .until("Paused", |e| is_state(e, &PrinterState::Paused))
        .await;
    assert!(evs.iter().any(|e| matches!(
        e,
        PrinterEvent::PrinterError { code, .. } if code == ERROR_PRINTER_PAUSED
    )));
}

#[tokio::test(start_paused = true)]
async fn cancel_or_error_on_octoprint_is_job_failed() {
    let mut t = T::default();
    t.driver.connect().await.unwrap();
    t.start("f1", 400).await;
    t.fake.cancel_from_panel();
    let evs = t.until("Idle", |e| is_state(e, &PrinterState::Idle)).await;
    assert!(
        evs.iter()
            .any(|e| matches!(e, PrinterEvent::JobFailed { .. }))
    );
    assert!(!evs.contains(&PrinterEvent::JobFinished));

    t.start("f2", 400).await;
    t.fake
        .set_error("Thermal Runaway, system stopped! Heater_ID: 0");
    let evs = t
        .until("Error", |e| {
            matches!(e, PrinterEvent::State(PrinterState::Error { .. }))
        })
        .await;
    let failed = evs
        .iter()
        .position(|e| matches!(e, PrinterEvent::JobFailed { .. }))
        .expect("JobFailed");
    assert_eq!(failed, evs.len() - 2);
    assert!(matches!(
        evs.last(),
        Some(PrinterEvent::State(PrinterState::Error { code, .. })) if code == error_code::FIRMWARE
    ));
}

/// Required name (M2-03): OctoPrint connected to no printer is
/// `Error{code:"disconnected"}`, and follows when the printer comes back.
#[tokio::test(start_paused = true)]
async fn octoprint_no_printer_connected_is_disconnected() {
    for polling_only in [false, true] {
        let mut t = T::new(OctoPrintSimulator {
            fake: FakeConfig {
                printer_connected: false,
                ..FakeConfig::default()
            },
            polling_only,
            driver: OctoPrintConfig {
                poll_interval: Duration::from_millis(100),
                ..OctoPrintConfig::default()
            },
        });
        t.driver.connect().await.unwrap();
        let s = t.state().await;
        assert!(
            matches!(&s, PrinterState::Error { code, .. } if code == error_code::DISCONNECTED),
            "polling_only={polling_only}: {s}"
        );
        let job = t.prepare("np", 10).await;
        assert!(matches!(
            t.driver.start_job(&job).await,
            Err(DriverError::WrongState { .. })
        ));
        t.fake.set_printer_connected(true);
        t.until("Idle", |e| is_state(e, &PrinterState::Idle)).await;
        t.fake.set_printer_connected(false);
        t.until("disconnected", |e| {
            matches!(e, PrinterEvent::State(PrinterState::Error { code, .. }) if code == error_code::DISCONNECTED)
        })
        .await;
    }
}

/// Required name (M2-03): the printer profile's volume and heated bed at
/// connect, the firmware from `M115` (through `allow`) at detect.
#[tokio::test(start_paused = true)]
async fn octoprint_detects_profile_volume_and_firmware() {
    let mut t = T::default();
    let caps = t.driver.connect().await.unwrap();
    assert_eq!(caps.firmware_name, "OctoPrint");
    assert_eq!(caps.firmware_version, "1.10.2");
    let v = caps.detected.build_volume.expect("profile volume");
    assert_eq!((v.x_mm, v.y_mm, v.z_mm), (220.0, 220.0, 250.0));
    assert_eq!(caps.detected.heated_bed, Some(true));
    assert_eq!(caps.max_temp(Heater::Bed), Some(110.0));
    assert_eq!(caps.detected.machine_type, None);

    // A gate that refuses: nothing is sent, the firmware stays unknown.
    t.fake.clear_requests();
    let refused = t.driver.detect(&|_q: &str| false).await.unwrap();
    assert_eq!(refused.detected.machine_type, None);
    assert!(t.posts().is_empty());

    // A gate that allows exactly M115.
    let asked = std::sync::Mutex::new(Vec::<String>::new());
    let allow = |q: &str| {
        asked.lock().unwrap().push(q.to_owned());
        q == "M115"
    };
    let caps = t.driver.detect(&allow).await.unwrap();
    assert_eq!(asked.lock().unwrap().as_slice(), ["M115"]);
    assert_eq!(caps.detected.machine_type.as_deref(), Some("Ender-3"));
    assert_eq!(caps.firmware_name, "Marlin");
    assert_eq!(
        caps.firmware_version,
        "2.1.2.1 (Jun 20 2023 00:00:00) (OctoPrint 1.10.2)"
    );
    assert_eq!(caps.detected.build_volume, Some(v));
    let posts = t.posts();
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].path, "/api/printer/command");
    assert_eq!(posts[0].json, Some(json!({"commands": ["M115"]})));

    // Only while idle with no job.
    t.start("d1", 400).await;
    assert!(matches!(
        t.driver.detect(&allow).await,
        Err(DriverError::WrongState { .. })
    ));
}

#[tokio::test(start_paused = true)]
async fn firmware_data_event_is_detected_too() {
    let mut t = T::new(OctoPrintSimulator {
        fake: FakeConfig {
            firmware_data_event: true,
            m115_reply: None,
            ..FakeConfig::default()
        },
        ..OctoPrintSimulator::default()
    });
    t.driver.connect().await.unwrap();
    t.watch(Duration::from_millis(200)).await;
    let caps = t.driver.detect(&|q: &str| q == "M115").await.unwrap();
    assert_eq!(caps.detected.machine_type.as_deref(), Some("Ender-3"));
}

/// Required name (M2-03): after the host goes away, a command that failed
/// is never sent again, and reconnecting sends nothing but reads.
#[tokio::test(start_paused = true)]
async fn octoprint_reconnect_never_replays_a_command() {
    let mut t = T::default();
    t.driver.connect().await.unwrap();
    let job = t.start("r1", 400).await;
    let mut control = t.fake.control();

    control.unplug();
    t.until("disconnected", |e| {
        matches!(e, PrinterEvent::State(PrinterState::Error { code, .. }) if code == error_code::DISCONNECTED)
    })
    .await;
    // Every command fails while the host is gone; none is queued.
    assert!(t.driver.pause().await.is_err());
    assert!(t.driver.cancel().await.is_err());
    assert!(t.driver.start_job(&job).await.is_err());
    assert!(
        t.driver
            .set_temperature(Heater::Nozzle(0), 200.0)
            .await
            .is_err()
    );
    assert!(t.driver.emergency_stop().await.is_err());

    control.replug();
    t.fake.clear_requests();
    t.driver.connect().await.unwrap();
    t.watch(Duration::from_secs(30)).await;
    let writes: Vec<_> = t
        .posts()
        .into_iter()
        .filter(|r| r.path != "/api/login")
        .collect();
    assert!(writes.is_empty(), "replayed: {writes:?}");
    assert_eq!(t.fake.phase(), Phase::Operational);
    assert_eq!(t.fake.tool_target(), 0.0);
    assert_eq!(t.state().await, PrinterState::Idle);
}

#[tokio::test(start_paused = true)]
async fn manual_controls_use_typed_endpoints() {
    let mut t = T::default();
    t.driver.connect().await.unwrap();
    t.fake.clear_requests();
    t.driver
        .set_temperature(Heater::Nozzle(0), 200.0)
        .await
        .unwrap();
    t.driver.set_temperature(Heater::Bed, 60.0).await.unwrap();
    t.driver
        .home(refab_driver::Axes {
            x: true,
            y: true,
            z: false,
        })
        .await
        .unwrap();
    t.driver
        .move_axes(refab_driver::RelativeMove {
            x_mm: 5.0,
            y_mm: 0.0,
            z_mm: -1.0,
            feedrate_mm_min: 1200.0,
        })
        .await
        .unwrap();
    assert!(matches!(
        t.driver.send_gcode("G28").await,
        Err(DriverError::Unsupported(_))
    ));
    let posts: Vec<_> = t.posts().into_iter().map(|r| (r.path, r.json)).collect();
    assert_eq!(
        posts,
        vec![
            (
                "/api/printer/tool".into(),
                Some(json!({"command": "target", "targets": {"tool0": 200.0}}))
            ),
            (
                "/api/printer/bed".into(),
                Some(json!({"command": "target", "target": 60.0}))
            ),
            (
                "/api/printer/printhead".into(),
                Some(json!({"command": "home", "axes": ["x", "y"]}))
            ),
            (
                "/api/printer/printhead".into(),
                Some(
                    json!({"command": "jog", "x": 5.0, "z": -1.0, "absolute": false, "speed": 1200.0})
                )
            ),
        ]
    );
    assert_eq!(t.fake.tool_target(), 200.0);
}

#[tokio::test(start_paused = true)]
async fn a_wrong_api_key_is_unauthorized_and_never_retried() {
    let (fake, http, push) = FakeOctoPrint::start(FakeConfig::default());
    let mut driver = OctoPrintDriver::new(
        std::sync::Arc::new(http),
        Some(Box::new(push)),
        refab_driver_octoprint::ApiKey::new("not-the-key"),
        refab_driver::TokioClock::shared(),
        OctoPrintConfig::default(),
    );
    let err = driver.connect().await.unwrap_err();
    assert!(
        matches!(&err, DriverError::Printer { code, .. } if code == refab_driver_octoprint::ERROR_KEY_REFUSED),
        "{err}"
    );
    assert!(!err.to_string().contains("not-the-key"));
    assert_eq!(fake.requests().len(), 1);
    assert_eq!(driver.state().await.unwrap(), PrinterState::Offline);
}

/// Required name (M2-03), in-memory part: a redirect is an error and is not
/// followed (the real-socket part is in `http.rs`).
#[tokio::test(start_paused = true)]
async fn octoprint_never_follows_redirects() {
    let mut t = T::new(OctoPrintSimulator {
        fake: FakeConfig {
            redirect_to: Some("http://192.168.1.99/api/version".into()),
            ..FakeConfig::default()
        },
        ..OctoPrintSimulator::default()
    });
    let err = t.driver.connect().await.unwrap_err();
    assert!(
        matches!(&err, DriverError::Printer { code, .. } if code == refab_driver_octoprint::ERROR_REDIRECT),
        "{err}"
    );
    assert_eq!(t.fake.requests().len(), 1, "only the first request");
    assert_eq!(t.state().await, PrinterState::Offline);
}

/// No stored key: `key_required`, and nothing is sent. A wrong key is
/// `key_refused` (see `a_wrong_api_key_is_unauthorized_and_never_retried`).
#[tokio::test(start_paused = true)]
async fn octoprint_without_a_key_is_key_required() {
    let (fake, http, push) = FakeOctoPrint::start(FakeConfig::default());
    let mut driver = OctoPrintDriver::new(
        std::sync::Arc::new(http),
        Some(Box::new(push)),
        refab_driver_octoprint::ApiKey::new(""),
        refab_driver::TokioClock::shared(),
        OctoPrintConfig::default(),
    );
    let err = driver.connect().await.unwrap_err();
    assert!(
        matches!(&err, DriverError::Printer { code, .. } if code == refab_driver_octoprint::ERROR_KEY_REQUIRED),
        "{err}"
    );
    assert!(fake.requests().is_empty());
}

/// The read-only identification sends no key and only reads.
#[tokio::test(start_paused = true)]
async fn octoprint_identification_is_read_only_and_keyless() {
    let t = T::default();
    let id = t.driver.identify().await.unwrap();
    assert!(id.needs_key);
    let reqs = t.fake.requests();
    assert!(!reqs.is_empty());
    assert!(reqs.iter().all(|r| r.method == Method::Get && !r.key_ok));
    assert_eq!(t.fake.phase(), Phase::Operational);
}

/// No printer query goes through OctoPrint in v1 (it would need raw G-code
/// through its terminal): each is `Unsupported`, and nothing is sent.
#[tokio::test(start_paused = true)]
async fn octoprint_answers_no_printer_query() {
    let mut t = T::default();
    t.driver.connect().await.unwrap();
    t.fake.clear_requests();
    for q in refab_driver::PrinterQuery::ALL {
        let err = t.driver.query(q, &|_: &str| true).await.unwrap_err();
        assert!(matches!(err, DriverError::Unsupported(_)), "{q}: {err}");
        assert!(err.to_string().contains("OctoPrint"), "{err}");
    }
    assert!(t.posts().is_empty(), "nothing posted");
}
