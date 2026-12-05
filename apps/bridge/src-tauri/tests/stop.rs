//! Stop Printer from the tray reaches the bridge core directly, so it works
//! while the server is down (safety policy, "Human-only actions"). It is a
//! normal `printer.emergency_stop` with a fresh ID and a 60 s expiry through
//! the core's command path: the gate still applies rules 1 (expiry) and 2
//! (run once), and only an accepted stop reaches the driver.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use refab_bridge::stop::{STOP_LIFETIME, emergency_stop_command, tray_stop};
use refab_bridge_core::driver::null::{NullConfig, NullDriver, spawn_null_printer};
use refab_bridge_core::driver::{
    Axes, BoxStream, Capabilities, Heater, Jpeg, LocalJob, PreparedJob, PrinterDriver,
    PrinterEvent, PrinterState, RelativeMove, async_trait,
};
use refab_bridge_core::keep_awake::NoopPower;
use refab_bridge_core::link::{CommandHandler, DeviceIdentity, DeviceKey, MemoryKeyStore};
use refab_bridge_core::protocol::commands::{Connection, Empty, PrinterAdd};
use refab_bridge_core::protocol::events::PrinterDiscovered;
use refab_bridge_core::protocol::{
    AckStatus, Command, CommandBody, DeviceId, DriverName, KeyId, MessageId, PrinterId, Secret,
    Timestamp, TokenKeySet, TokenSigner,
};
use refab_bridge_core::registry::PrinterConfig;
use refab_bridge_core::secrets::MemoryAccessCodeStore;
use refab_bridge_core::sink::MemorySink;
use refab_bridge_core::{
    BridgeCore, CoreConfig, CoreDeps, DriverFactory, HttpDownloader, TimeSource,
};

/// The real clock with no known offset to hub time: the server is down and
/// the link never synced it.
struct NoServerClock;

impl TimeSource for NoServerClock {
    fn now(&self) -> Timestamp {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        Timestamp::from_unix_seconds(secs).unwrap()
    }

    fn clock_offset_s(&self) -> Option<i64> {
        None
    }
}

/// A simulated printer whose driver records what reached it.
struct Recording {
    inner: NullDriver,
    calls: Arc<Mutex<Vec<&'static str>>>,
}

#[async_trait]
impl PrinterDriver for Recording {
    async fn connect(&mut self) -> refab_bridge_core::driver::Result<Capabilities> {
        self.inner.connect().await
    }
    async fn disconnect(&mut self) -> refab_bridge_core::driver::Result<()> {
        self.inner.disconnect().await
    }
    fn events(&self) -> BoxStream<'static, PrinterEvent> {
        self.inner.events()
    }
    async fn state(&self) -> refab_bridge_core::driver::Result<PrinterState> {
        self.inner.state().await
    }
    async fn prepare_job(
        &mut self,
        job: &LocalJob,
    ) -> refab_bridge_core::driver::Result<PreparedJob> {
        self.calls.lock().unwrap().push("prepare_job");
        self.inner.prepare_job(job).await
    }
    async fn start_job(&mut self, job: &PreparedJob) -> refab_bridge_core::driver::Result<()> {
        self.calls.lock().unwrap().push("start_job");
        self.inner.start_job(job).await
    }
    async fn pause(&mut self) -> refab_bridge_core::driver::Result<()> {
        self.calls.lock().unwrap().push("pause");
        self.inner.pause().await
    }
    async fn resume(&mut self) -> refab_bridge_core::driver::Result<()> {
        self.calls.lock().unwrap().push("resume");
        self.inner.resume().await
    }
    async fn cancel(&mut self) -> refab_bridge_core::driver::Result<()> {
        self.calls.lock().unwrap().push("cancel");
        self.inner.cancel().await
    }
    async fn emergency_stop(&mut self) -> refab_bridge_core::driver::Result<()> {
        self.calls.lock().unwrap().push("emergency_stop");
        self.inner.emergency_stop().await
    }
    async fn set_temperature(
        &mut self,
        heater: Heater,
        celsius: f32,
    ) -> refab_bridge_core::driver::Result<()> {
        self.calls.lock().unwrap().push("set_temperature");
        self.inner.set_temperature(heater, celsius).await
    }
    async fn home(&mut self, axes: Axes) -> refab_bridge_core::driver::Result<()> {
        self.calls.lock().unwrap().push("home");
        self.inner.home(axes).await
    }
    async fn move_axes(&mut self, mv: RelativeMove) -> refab_bridge_core::driver::Result<()> {
        self.calls.lock().unwrap().push("move_axes");
        self.inner.move_axes(mv).await
    }
    async fn send_gcode(&mut self, line: &str) -> refab_bridge_core::driver::Result<()> {
        self.calls.lock().unwrap().push("send_gcode");
        self.inner.send_gcode(line).await
    }
    async fn snapshot(&self) -> refab_bridge_core::driver::Result<Option<Jpeg>> {
        self.inner.snapshot().await
    }
}

#[derive(Default)]
struct Drivers {
    calls: Arc<Mutex<Vec<&'static str>>>,
}

impl DriverFactory for Drivers {
    fn supports(&self, name: &DriverName) -> bool {
        name.as_str() == "null"
    }

    fn create(
        &self,
        _printer: &PrinterId,
        _config: &PrinterConfig,
        _access_code: Option<Secret>,
    ) -> Result<Box<dyn PrinterDriver>, String> {
        let (inner, _plug) = spawn_null_printer(NullConfig::default());
        Ok(Box::new(Recording {
            inner,
            calls: self.calls.clone(),
        }))
    }

    fn discover(&self) -> Vec<PrinterDiscovered> {
        Vec::new()
    }
}

fn ulid(n: u32) -> String {
    format!("01JD7X8K3M5N6P7Q8R9S{n:06}")
}

#[tokio::test(flavor = "multi_thread")]
async fn tray_stop_works_with_server_down() {
    let dir = tempfile::tempdir().unwrap();
    // A paired bridge (from an earlier session); test-only key material.
    let signer = TokenSigner::from_secret_bytes(KeyId::parse("test-only-key").unwrap(), &[7; 32]);
    let identity = Arc::new(MemoryKeyStore::with_identity(DeviceIdentity {
        device_id: DeviceId::parse(&format!("dev_{}", ulid(1))).unwrap(),
        key: DeviceKey::from_secret_bytes(&[3; 32]),
        token_keys: TokenKeySet {
            keys: vec![signer.public_key()],
        },
    }));
    let drivers = Arc::new(Drivers::default());
    let time = Arc::new(NoServerClock);
    let core = BridgeCore::start(
        CoreConfig::new(dir.path()),
        CoreDeps {
            identity,
            access_codes: Arc::new(MemoryAccessCodeStore::new()),
            time: time.clone(),
            sink: Arc::new(MemorySink::new()),
            drivers: drivers.clone(),
            downloader: Arc::new(HttpDownloader::new().unwrap()),
            power: Arc::new(NoopPower),
        },
    )
    .unwrap();

    // The printer the hub added earlier.
    let printer = PrinterId::parse(&format!("prn_{}", ulid(1))).unwrap();
    let now = time.now();
    let add = Command::new(
        MessageId::parse(&format!("cmd_{}", ulid(2))).unwrap(),
        now,
        now.checked_add_seconds(60).unwrap(),
        Some(printer.clone()),
        CommandBody::PrinterAdd(PrinterAdd {
            name: "Ender".into(),
            driver: DriverName::parse("null").unwrap(),
            connection: Connection::Usb {
                port: "SIM".into(),
                baud: None,
            },
            access_code: None,
            discovery_key: None,
        }),
    )
    .unwrap();
    assert_eq!(core.handle(add).await.status, AckStatus::Accepted);
    wait_for(|| core.printer_ids().contains(&printer)).await;

    // No server and no link exist in this test: the tray's Stop goes to the
    // core alone, is accepted by the gate and reaches the driver.
    let ack = tray_stop(&core, &printer, time.as_ref()).await;
    assert_eq!(ack.status, AckStatus::Accepted, "{ack:?}");
    wait_for(|| drivers.calls.lock().unwrap().contains(&"emergency_stop")).await;

    // It is an ordinary command: fresh ID, 60 s life.
    let stop = emergency_stop_command(&printer, time.as_ref());
    assert!(stop.id().as_str().starts_with("cmd_"));
    assert_ne!(stop.id(), &ack.command_id);
    assert_eq!(
        stop.ts().seconds_until(stop.expires_at()),
        STOP_LIFETIME.as_secs() as i64
    );
    // Rule 2: the same command twice runs once.
    let again = stop.clone();
    assert_eq!(core.handle(stop).await.status, AckStatus::Accepted);
    assert_eq!(core.handle(again).await.status, AckStatus::Duplicate);
    // Rule 1: an expired stop is refused and never reaches the printer.
    let old = time.now().checked_add_seconds(-120).unwrap();
    let stale = Command::new(
        MessageId::parse(&format!("cmd_{}", ulid(3))).unwrap(),
        old,
        old.checked_add_seconds(60).unwrap(),
        Some(printer.clone()),
        CommandBody::PrinterEmergencyStop(Empty {}),
    )
    .unwrap();
    assert_eq!(core.handle(stale).await.status, AckStatus::Expired);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let stops = drivers
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|c| **c == "emergency_stop")
        .count();
    assert_eq!(stops, 2);
    core.shutdown().await;
}

async fn wait_for(mut ok: impl FnMut() -> bool) {
    for _ in 0..200 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("timed out");
}
