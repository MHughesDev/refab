//! A spy driver: records every call that could act on a printer, and lets
//! the test push driver events (a pause with no reason, for instance).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use refab_driver::{
    Axes, BoxStream, BuildVolume, CameraKind, Capabilities, Heater, HeaterInfo, JobLocation, Jpeg,
    LocalJob, PreparedJob, PrinterDriver, PrinterEvent, PrinterState, RelativeMove, async_trait,
    error_code,
};
use refab_protocol::events::PrinterDiscovered;
use refab_protocol::{DriverName, PrinterId, Secret};
use tokio::sync::{broadcast, watch};

use crate::drivers::DriverFactory;
use crate::registry::PrinterConfig;

/// What the spy saw and the printer it pretends to be.
#[derive(Clone)]
pub(crate) struct Spy {
    calls: Arc<Mutex<Vec<String>>>,
    state: Arc<Mutex<PrinterState>>,
    events: broadcast::Sender<PrinterEvent>,
    /// While `true`, `prepare_job` waits.
    hold_prepare: Arc<watch::Sender<bool>>,
    /// While `true`, a query never answers.
    hold_query: Arc<AtomicBool>,
}

impl Default for Spy {
    fn default() -> Self {
        Spy {
            calls: Arc::default(),
            state: Arc::new(Mutex::new(PrinterState::Offline)),
            events: broadcast::channel(256).0,
            hold_prepare: Arc::new(watch::channel(false).0),
            hold_query: Arc::default(),
        }
    }
}

impl Spy {
    /// Every call that reached a driver, in order (`state` and `events`
    /// excluded: they act on nothing).
    pub(crate) fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn record(&self, call: String) {
        self.calls.lock().unwrap().push(call);
    }

    fn set(&self, state: PrinterState) {
        *self.state.lock().unwrap() = state.clone();
        let _ = self.events.send(PrinterEvent::State(state));
    }

    /// The printer changes state on its own.
    pub(crate) fn push_state(&self, state: PrinterState) {
        self.set(state);
    }

    /// Make `prepare_job` wait (`true`) or let it finish (`false`).
    pub(crate) fn hold_prepare(&self, hold: bool) {
        self.hold_prepare.send_replace(hold);
    }

    /// Make a query never answer (`true`), or answer `unsupported`.
    pub(crate) fn hold_query(&self, hold: bool) {
        self.hold_query.store(hold, Ordering::SeqCst);
    }

    /// The printer reports an event.
    pub(crate) fn push(&self, event: PrinterEvent) {
        let _ = self.events.send(event);
    }
}

fn caps() -> Capabilities {
    Capabilities {
        firmware_name: "Spy".into(),
        firmware_version: "1".into(),
        build_volume: BuildVolume {
            x_mm: 220.0,
            y_mm: 220.0,
            z_mm: 250.0,
        },
        nozzle_count: 1,
        heaters: vec![
            HeaterInfo {
                heater: Heater::Nozzle(0),
                max_temp_c: 260.0,
            },
            HeaterInfo {
                heater: Heater::Bed,
                max_temp_c: 110.0,
            },
        ],
        sd_upload: false,
        auto_temp_report: false,
        filament_sensor: false,
        auto_bed_leveling: false,
        camera: CameraKind::None,
        material_slots: 0,
        supports_raw_gcode: true,
        detected: Default::default(),
    }
}

pub(crate) struct SpyDriver(pub(crate) Spy);

#[async_trait]
impl PrinterDriver for SpyDriver {
    async fn connect(&mut self) -> refab_driver::Result<Capabilities> {
        self.0.record("connect".into());
        self.0.set(PrinterState::Idle);
        Ok(caps())
    }

    async fn disconnect(&mut self) -> refab_driver::Result<()> {
        self.0.record("disconnect".into());
        self.0.set(PrinterState::Offline);
        Ok(())
    }

    fn events(&self) -> BoxStream<'static, PrinterEvent> {
        let rx = self.0.events.subscribe();
        futures::stream::unfold(rx, |mut rx| async move {
            loop {
                match rx.recv().await {
                    Ok(event) => return Some((event, rx)),
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            }
        })
        .boxed()
    }

    async fn state(&self) -> refab_driver::Result<PrinterState> {
        Ok(self.0.state.lock().unwrap().clone())
    }

    async fn prepare_job(&mut self, job: &LocalJob) -> refab_driver::Result<PreparedJob> {
        self.0.record(format!("prepare_job {}", job.job_id));
        let mut held = self.0.hold_prepare.subscribe();
        let _ = held.wait_for(|hold| !*hold).await;
        Ok(PreparedJob {
            job_id: job.job_id.clone(),
            location: JobLocation::Local(job.path.clone()),
            size_bytes: 0,
        })
    }

    async fn start_job(&mut self, job: &PreparedJob) -> refab_driver::Result<()> {
        let file = match &job.location {
            JobLocation::Local(path) => path.display().to_string(),
            JobLocation::Remote(name) => name.clone(),
        };
        self.0.record(format!("start_job {} {file}", job.job_id));
        self.0.set(PrinterState::Printing);
        Ok(())
    }

    async fn pause(&mut self) -> refab_driver::Result<()> {
        self.0.record("pause".into());
        self.0.set(PrinterState::Paused);
        Ok(())
    }

    async fn resume(&mut self) -> refab_driver::Result<()> {
        self.0.record("resume".into());
        self.0.set(PrinterState::Printing);
        Ok(())
    }

    async fn cancel(&mut self) -> refab_driver::Result<()> {
        self.0.record("cancel".into());
        self.0.set(PrinterState::Idle);
        Ok(())
    }

    async fn emergency_stop(&mut self) -> refab_driver::Result<()> {
        self.0.record("emergency_stop".into());
        self.0.set(PrinterState::error(
            error_code::EMERGENCY_STOP,
            "emergency stop",
        ));
        Ok(())
    }

    async fn set_temperature(&mut self, heater: Heater, celsius: f32) -> refab_driver::Result<()> {
        self.0.record(format!("set_temperature {heater} {celsius}"));
        Ok(())
    }

    async fn home(&mut self, axes: Axes) -> refab_driver::Result<()> {
        self.0.record(format!("home {axes:?}"));
        Ok(())
    }

    async fn move_axes(&mut self, mv: RelativeMove) -> refab_driver::Result<()> {
        self.0.record(format!("move {mv:?}"));
        Ok(())
    }

    async fn send_gcode(&mut self, line: &str) -> refab_driver::Result<()> {
        self.0.record(format!("send_gcode {line}"));
        Ok(())
    }

    async fn query(
        &mut self,
        query: refab_driver::PrinterQuery,
        _allow: &(dyn Fn(&str) -> bool + Send + Sync),
    ) -> refab_driver::Result<refab_driver::QueryAnswer> {
        self.0.record(format!("query {query}"));
        if self.0.hold_query.load(Ordering::SeqCst) {
            futures::future::pending::<()>().await;
        }
        Err(refab_driver::DriverError::Unsupported(format!(
            "the {query} query: the spy answers none"
        )))
    }

    async fn snapshot(&self) -> refab_driver::Result<Option<Jpeg>> {
        self.0.record("snapshot".into());
        Ok(None)
    }
}

/// Each printer is driven by a spy of its own.
#[derive(Default)]
pub(crate) struct PerPrinterSpies(Mutex<std::collections::BTreeMap<PrinterId, Spy>>);

impl PerPrinterSpies {
    /// The spy of `printer` (the same across its drivers).
    pub(crate) fn spy(&self, printer: &PrinterId) -> Spy {
        self.0
            .lock()
            .unwrap()
            .entry(printer.clone())
            .or_default()
            .clone()
    }
}

impl DriverFactory for PerPrinterSpies {
    fn supports(&self, name: &DriverName) -> bool {
        name.as_str() == "marlin_usb"
    }

    fn create(
        &self,
        printer: &PrinterId,
        _config: &PrinterConfig,
        _access_code: Option<Secret>,
    ) -> Result<Box<dyn PrinterDriver>, String> {
        Ok(Box::new(SpyDriver(self.spy(printer))))
    }

    fn discover(&self) -> Vec<PrinterDiscovered> {
        Vec::new()
    }
}

/// Every printer is driven by a spy sharing one [`Spy`].
#[derive(Clone, Default)]
pub(crate) struct SpyDrivers(pub(crate) Spy);

impl DriverFactory for SpyDrivers {
    fn supports(&self, name: &DriverName) -> bool {
        name.as_str() == "marlin_usb"
    }

    fn create(
        &self,
        _printer: &PrinterId,
        _config: &PrinterConfig,
        _access_code: Option<Secret>,
    ) -> Result<Box<dyn PrinterDriver>, String> {
        Ok(Box::new(SpyDriver(self.0.clone())))
    }

    fn discover(&self) -> Vec<PrinterDiscovered> {
        Vec::new()
    }
}
