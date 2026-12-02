//! Helpers for the driver tests: job files, event waits, line parsing.

#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures::stream::BoxStream;
use futures::{FutureExt, StreamExt};
use refab_driver::{LocalJob, PreparedJob, PrinterDriver, PrinterEvent, PrinterState};
use refab_driver_marlin_usb::framing::checksum;
use refab_driver_marlin_usb::sim::{self, FakeMarlinConfig, FakeMarlinHandle};
use refab_driver_marlin_usb::{MarlinConfig, MarlinDriver};
use tokio::time::Instant;

/// A G-code file in the temp directory, removed on drop.
pub struct JobFile {
    pub job: LocalJob,
}

impl Drop for JobFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.job.path);
    }
}

pub fn job_file(text: &str) -> JobFile {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let job_id = format!("marlin-test-{}-{n}", std::process::id());
    let path = std::env::temp_dir().join(format!("refab-{job_id}.gcode"));
    std::fs::write(&path, text).unwrap();
    JobFile {
        job: LocalJob {
            job_id: job_id.clone(),
            name: format!("{job_id}.gcode"),
            path,
        },
    }
}

/// The `i`-th move of [`moves`] (0-based), as the device executes it.
pub fn move_line(i: usize) -> String {
    format!("G1 X{} Y{} F3000", 10 + i % 100, 10 + (i / 100) % 100)
}

/// A job of `n` plain moves (nothing heats).
pub fn moves(n: usize) -> String {
    let mut text = String::from("; test job\nG90\nG92 E0\n");
    for i in 0..n {
        text.push_str(&move_line(i));
        text.push_str(" ; move\n");
    }
    text
}

pub fn cube_fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cube_20mm.gcode")
}

pub struct Rig {
    pub driver: MarlinDriver,
    pub device: FakeMarlinHandle,
    pub events: Events,
}

/// A fake device and a driver, connected.
pub async fn connected(device: FakeMarlinConfig, driver: MarlinConfig) -> Rig {
    let sim::Wired { mut driver, device } = sim::wire(device, driver);
    let events = Events::new(driver.events());
    driver.connect().await.expect("connect");
    assert_eq!(driver.state().await.unwrap(), PrinterState::Idle);
    Rig {
        driver,
        device,
        events,
    }
}

impl Rig {
    pub async fn start(&mut self, file: &JobFile) -> PreparedJob {
        let prepared = self.driver.prepare_job(&file.job).await.expect("prepare");
        self.driver.start_job(&prepared).await.expect("start");
        prepared
    }

    /// Lets simulated time run for `d`, recording events.
    pub async fn run_for(&mut self, d: Duration) {
        self.events.watch(d).await;
    }

    /// Moves of the test job the device has executed.
    pub fn moves_executed(&self) -> Vec<String> {
        self.device
            .executed()
            .into_iter()
            .filter(|l| l.starts_with("G1 X"))
            .collect()
    }
}

/// Every event seen, with waits on paused time.
pub struct Events {
    stream: BoxStream<'static, PrinterEvent>,
    pub seen: Vec<PrinterEvent>,
}

const WAIT: Duration = Duration::from_secs(600);

impl Events {
    pub fn new(stream: BoxStream<'static, PrinterEvent>) -> Self {
        Events {
            stream,
            seen: Vec::new(),
        }
    }

    /// Records the events already delivered, then returns the index after
    /// them: events from here on are "new".
    pub fn mark(&mut self) -> usize {
        while let Some(Some(e)) = self.stream.next().now_or_never() {
            self.seen.push(e);
        }
        self.seen.len()
    }

    async fn next(&mut self, deadline: Instant) -> Option<PrinterEvent> {
        match tokio::time::timeout_at(deadline, self.stream.next()).await {
            Ok(Some(e)) => {
                self.seen.push(e.clone());
                Some(e)
            }
            _ => None,
        }
    }

    /// Waits for an event (new since `from`) matching `pred`; panics after
    /// ten simulated minutes.
    pub async fn wait(
        &mut self,
        from: usize,
        what: &str,
        pred: impl Fn(&PrinterEvent) -> bool,
    ) -> PrinterEvent {
        if let Some(e) = self.seen[from..].iter().find(|e| pred(e)) {
            return e.clone();
        }
        let deadline = Instant::now() + WAIT;
        loop {
            match self.next(deadline).await {
                Some(e) if pred(&e) => return e,
                Some(_) => {}
                None => panic!(
                    "no {what} within {WAIT:?}; last events: {:?}",
                    &self.seen[self.seen.len().saturating_sub(10)..]
                ),
            }
        }
    }

    pub async fn wait_state(&mut self, from: usize, want: PrinterState) {
        let what = format!("State({want})");
        self.wait(from, &what, |e| *e == PrinterEvent::State(want.clone()))
            .await;
    }

    /// Waits until the job has reported progress above `pct`.
    pub async fn wait_progress(&mut self, from: usize, pct: f32) {
        self.wait(from, "progress", |e| progress(e).is_some_and(|p| p > pct))
            .await;
    }

    pub async fn watch(&mut self, d: Duration) {
        let deadline = Instant::now() + d;
        while Instant::now() < deadline {
            if self.next(deadline).await.is_none() {
                break;
            }
        }
    }

    pub fn since(&self, from: usize) -> &[PrinterEvent] {
        &self.seen[from..]
    }
}

pub fn progress(e: &PrinterEvent) -> Option<f32> {
    match e {
        PrinterEvent::Telemetry { progress_pct, .. } => *progress_pct,
        _ => None,
    }
}

/// `N<n> <gcode>*<cs>` → `(n, gcode)`, checking the checksum.
pub fn numbered(line: &str) -> Option<(u32, String)> {
    let rest = line.strip_prefix('N')?;
    let (body, cs) = line.rsplit_once('*')?;
    assert_eq!(
        checksum(body).to_string(),
        cs,
        "bad checksum on a line the driver sent: {line}"
    );
    let (n, gcode) = rest.split_once(' ')?;
    let gcode = gcode.rsplit_once('*').map_or(gcode, |(g, _)| g);
    Some((n.parse().ok()?, gcode.to_owned()))
}
