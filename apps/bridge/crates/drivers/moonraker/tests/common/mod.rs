//! Helpers shared by the moonraker driver's integration tests.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures::StreamExt;
use refab_driver::{BoxStream, LocalJob, PrinterDriver, PrinterEvent, PrinterState};

/// Longest any wait in these tests may take (tokio time).
pub const WAIT: Duration = Duration::from_secs(600);

/// A G-code file in the temp directory, removed on drop. Plain moves only.
pub struct JobFile {
    pub job: LocalJob,
}

impl JobFile {
    pub fn new(moves: usize) -> Self {
        Self::with_text(&moves_text(moves))
    }

    pub fn with_text(text: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let job_id = format!("mr-{}-{n}", std::process::id());
        let path: PathBuf = std::env::temp_dir().join(format!("refab-moonraker-{job_id}.gcode"));
        std::fs::write(&path, text).unwrap();
        JobFile {
            job: LocalJob {
                job_id: job_id.clone(),
                name: format!("{job_id}.gcode"),
                path,
            },
        }
    }
}

impl Drop for JobFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.job.path);
    }
}

pub fn moves_text(moves: usize) -> String {
    let mut text = String::from("; test job\nG90\nG92 E0\n");
    for i in 0..moves {
        text.push_str(&format!("G1 X{}.0 Y10.0 F3000\n", 10 + i % 100));
    }
    text
}

/// Waits for an event matching `pred`; returns every event seen up to and
/// including it.
pub async fn wait_for(
    events: &mut BoxStream<'static, PrinterEvent>,
    what: &str,
    pred: impl Fn(&PrinterEvent) -> bool,
) -> Vec<PrinterEvent> {
    let mut seen = Vec::new();
    let found = tokio::time::timeout(WAIT, async {
        while let Some(e) = events.next().await {
            let hit = pred(&e);
            seen.push(e);
            if hit {
                return true;
            }
        }
        false
    })
    .await;
    assert!(matches!(found, Ok(true)), "no {what}; events: {seen:?}");
    seen
}

/// Waits until the driver's state matches.
pub async fn wait_state(
    driver: &dyn PrinterDriver,
    what: &str,
    pred: impl Fn(&PrinterState) -> bool,
) {
    let r = tokio::time::timeout(WAIT, async {
        loop {
            if pred(&driver.state().await.unwrap()) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        r.is_ok(),
        "state never became {what}: {}",
        driver.state().await.unwrap()
    );
}

/// Records every event for `window`.
pub async fn collect(
    events: &mut BoxStream<'static, PrinterEvent>,
    window: Duration,
) -> Vec<PrinterEvent> {
    let mut seen = Vec::new();
    let _ = tokio::time::timeout(window, async {
        while let Some(e) = events.next().await {
            seen.push(e);
        }
    })
    .await;
    seen
}

pub fn progressed(e: &PrinterEvent) -> bool {
    matches!(e, PrinterEvent::Telemetry { progress_pct: Some(p), .. } if *p > 0.0)
}
