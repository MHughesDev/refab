//! No secret reaches a log (CLAUDE.md rule 5): the device key, printer
//! access codes (relayed by `printer.add` and typed in the tray) and the
//! presigned download URL. Every event is captured at TRACE level, `log`
//! records included, through a whole pair → sync → add → prepare → print
//! run on the real secret stores (with a test-only protector) and the fake
//! Marlin device. Its own test binary, so no other test registers log
//! callsites while the capture runs.

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use futures::future::BoxFuture;
use refab_bridge_core::cache::{ChunkStream, DownloadError};
use refab_bridge_core::keep_awake::RecordingPower;
use refab_bridge_core::registry::PrinterConfig;
use refab_bridge_core::secrets::{Protector, SecretError};
use refab_bridge_core::sink::MemorySink;
use refab_bridge_core::{
    AccessCodeStore, BridgeCore, CoreConfig, CoreDeps, Downloader, DriverFactory,
    ProtectedAccessCodeStore, ProtectedKeyStore, TimeSource,
};
use refab_config::ResolvedPrinter;
use refab_config::sync::config_sync;
use refab_driver::PrinterDriver;
use refab_driver_marlin_usb::MarlinConfig;
use refab_driver_marlin_usb::sim::{self, FakeMarlinConfig};
use refab_link::{CommandHandler, DeviceIdentity, DeviceKey, DeviceKeyStore};
use refab_protocol::commands::{Connection, JobPrepare, JobStart, PrinterAdd, PrinterUpdate};
use refab_protocol::events::{PrinterDiscovered, PrinterState};
use refab_protocol::ids::KeyId;
use refab_protocol::token::{
    Approval, ApprovalClaims, ApprovalToken, BedClear, TokenKeySet, TokenSigner,
};
use refab_protocol::{
    AccountId, AckStatus, BridgeBody, Command, CommandBody, DeviceId, DriverName, JobId, MessageId,
    Outcome, PrinterId, Secret, Sha256Hex, Timestamp, TokenId, UserId,
};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const T0: i64 = 1_796_212_800;
const ACCESS_CODE: &str = "acc3ss-c0de-31337";
const TRAY_CODE: &str = "tr4y-typed-c0de-4242";
const URL_SECRET: &str = "sig=presigned-s3cr3t";

/// Collects everything the subscriber writes.
#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Test-only "encryption" (XOR behind a marker). Never use it anywhere else.
struct TestOnlyScrambler;

impl Protector for TestOnlyScrambler {
    fn protect(&self, plain: &[u8]) -> Result<Vec<u8>, SecretError> {
        let mut out = b"TEST-ONLY:".to_vec();
        out.extend(plain.iter().map(|b| b ^ 0x5a));
        Ok(out)
    }

    fn unprotect(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, SecretError> {
        let body = sealed
            .strip_prefix(b"TEST-ONLY:")
            .ok_or_else(|| SecretError::Unprotect("not sealed here".into()))?;
        Ok(Zeroizing::new(body.iter().map(|b| b ^ 0x5a).collect()))
    }
}

struct FixedTime;

impl TimeSource for FixedTime {
    fn now(&self) -> Timestamp {
        Timestamp::from_unix_seconds(T0).unwrap()
    }

    fn clock_offset_s(&self) -> Option<i64> {
        Some(0)
    }
}

#[derive(Default)]
struct FakeDownloader(Mutex<BTreeMap<String, Vec<u8>>>);

impl Downloader for FakeDownloader {
    fn get(&self, url: &Secret) -> BoxFuture<'static, Result<ChunkStream, DownloadError>> {
        let body = self.0.lock().unwrap().get(url.expose()).cloned();
        Box::pin(async move {
            let body = body.ok_or(DownloadError::Status(404))?;
            Ok(futures::stream::iter(vec![Ok(body)]).boxed())
        })
    }
}

struct SimDrivers;

impl DriverFactory for SimDrivers {
    fn supports(&self, name: &DriverName) -> bool {
        name.as_str() == "marlin_usb"
    }

    fn create(
        &self,
        _printer: &PrinterId,
        _config: &PrinterConfig,
        _access_code: Option<Secret>,
    ) -> Result<Box<dyn PrinterDriver>, String> {
        let sim::Wired { driver, .. } =
            sim::wire(FakeMarlinConfig::default(), MarlinConfig::default());
        Ok(Box::new(driver))
    }

    fn discover(&self) -> Vec<PrinterDiscovered> {
        Vec::new()
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha(bytes: &[u8]) -> Sha256Hex {
    Sha256Hex::parse(&hex(&Sha256::digest(bytes))).unwrap()
}

fn id(prefix: &str, n: u32) -> String {
    format!("{prefix}_01JD7X8K3M5N6P7Q8R9S0T{n:04}")
}

struct Run {
    core: BridgeCore,
    sink: Arc<MemorySink>,
    next: u32,
}

impl Run {
    fn cmd(&mut self, printer: Option<&PrinterId>, body: CommandBody) -> Command {
        self.next += 1;
        let now = Timestamp::from_unix_seconds(T0).unwrap();
        Command::new(
            MessageId::parse(&id("cmd", self.next)).unwrap(),
            now,
            Timestamp::from_unix_seconds(T0 + 60).unwrap(),
            printer.cloned(),
            body,
        )
        .unwrap()
    }

    async fn run(&mut self, printer: Option<&PrinterId>, body: CommandBody) -> Outcome {
        let command = self.cmd(printer, body);
        let command_id = command.id().clone();
        let ack = self.core.handle(command).await;
        assert_eq!(ack.status, AckStatus::Accepted, "{ack:?}");
        for _ in 0..10_000 {
            let found = self.sink.sent().into_iter().find_map(|(_, b)| match b {
                BridgeBody::Result(r) if r.command_id == command_id => Some(r.outcome),
                _ => None,
            });
            if let Some(outcome) = found {
                return outcome;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no result");
    }

    async fn wait_state(&self, state: PrinterState) {
        for _ in 0..10_000 {
            if self.core.snapshot_now().printers.first().map(|p| &p.state) == Some(&state) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never reached {state:?}");
    }
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn secrets_never_logged() {
    let capture = Capture::default();
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    // Everything on this thread (the whole current-thread runtime).
    let _guard = tracing::subscriber::set_default(subscriber);
    tracing_log::LogTracer::init().unwrap();

    // The real stores, sealed with a test-only protector.
    let dir = tempfile::tempdir().unwrap();
    let protector: Arc<dyn Protector> = Arc::new(TestOnlyScrambler);
    let identity = Arc::new(ProtectedKeyStore::new(
        dir.path().join("device.key"),
        protector.clone(),
    ));
    let codes = Arc::new(ProtectedAccessCodeStore::new(
        dir.path().join("access_codes"),
        protector,
    ));
    let signer = TokenSigner::from_secret_bytes(KeyId::parse("test-only-key-1").unwrap(), &[7; 32]);
    let device_id = DeviceId::parse(&id("dev", 1)).unwrap();
    let key = DeviceKey::from_secret_bytes(&[3; 32]);
    let key_hex = hex(key.to_secret_bytes().as_ref());
    let paired = DeviceIdentity {
        device_id: device_id.clone(),
        key,
        token_keys: TokenKeySet {
            keys: vec![signer.public_key()],
        },
    };
    identity.save(&paired).unwrap();
    // Even logged on purpose, the identity shows no key.
    tracing::info!(identity = ?identity.load().unwrap(), "paired");

    let sink = Arc::new(MemorySink::new());
    let downloader = Arc::new(FakeDownloader::default());
    let core = BridgeCore::start(
        CoreConfig::new(dir.path().join("data")),
        CoreDeps {
            identity: identity.clone(),
            access_codes: codes.clone(),
            time: Arc::new(FixedTime),
            sink: sink.clone(),
            drivers: Arc::new(SimDrivers),
            downloader: downloader.clone(),
            power: Arc::new(RecordingPower::new()),
        },
    )
    .unwrap();
    let mut run = Run {
        core,
        sink,
        next: 0,
    };
    let printer = PrinterId::parse(&id("prn", 1)).unwrap();

    let mut settings = ResolvedPrinter::default();
    settings.machine.max_nozzle_c = Some(260);
    settings.machine.max_bed_c = Some(110);
    settings.safety.max_nozzle_c = Some(250);
    settings.safety.max_bed_c = Some(100);
    let sync = config_sync(1, &Default::default(), &[(printer.clone(), settings)]);
    assert_eq!(
        run.run(None, CommandBody::ConfigSync(sync)).await,
        Outcome::Ok
    );

    // The access code relayed once by printer.add ...
    let add = PrinterAdd {
        name: "Ender 3".into(),
        driver: DriverName::parse("marlin_usb").unwrap(),
        connection: Connection::Usb {
            port: "COM3".into(),
            baud: None,
        },
        access_code: Some(Secret::new(ACCESS_CODE)),
        discovery_key: None,
    };
    assert_eq!(
        run.run(Some(&printer), CommandBody::PrinterAdd(add)).await,
        Outcome::Ok
    );
    assert_eq!(codes.get(&printer).unwrap().unwrap().expose(), ACCESS_CODE);
    // ... and one typed in the tray, then the driver rebuilt with it.
    run.core
        .set_access_code(&printer, &Secret::new(TRAY_CODE))
        .unwrap();
    let update = PrinterUpdate {
        name: Some("Ender 3 V2".into()),
        connection: None,
        access_code: None,
    };
    assert_eq!(
        run.run(Some(&printer), CommandBody::PrinterUpdate(update))
            .await,
        Outcome::Ok
    );
    run.wait_state(PrinterState::Idle).await;

    // The presigned URL: a failing download, then a good one.
    let file = b"M140 S60\nM104 S200\nG28\nG1 X10 Y10 F3000\nG1 X20 Y20\n".to_vec();
    let job = JobId::parse(&id("job", 1)).unwrap();
    let url = format!("https://files.test/{job}.gcode?{URL_SECRET}");
    let prepare = |url: &str| {
        CommandBody::JobPrepare(JobPrepare {
            job_id: job.clone(),
            gcode_url: Secret::new(url),
            gcode_sha256: sha(&file),
            size_bytes: file.len() as u64,
        })
    };
    assert!(matches!(
        run.run(Some(&printer), prepare(&url)).await,
        Outcome::Error { .. }
    ));
    downloader
        .0
        .lock()
        .unwrap()
        .insert(url.clone(), file.clone());
    assert_eq!(run.run(Some(&printer), prepare(&url)).await, Outcome::Ok);

    // A print, start to finish.
    let user = UserId::parse(&id("usr", 1)).unwrap();
    let now = Timestamp::from_unix_seconds(T0).unwrap();
    let claims = ApprovalClaims {
        token_id: TokenId::parse(&id("tok", 1)).unwrap(),
        account_id: AccountId::parse(&id("acc", 1)).unwrap(),
        device_id,
        printer_id: printer.clone(),
        job_id: job.clone(),
        gcode_sha256: sha(&file),
        approval: Approval::Human {
            by_user: user.clone(),
            at: now,
        },
        bed_clear: Some(BedClear::Confirmed {
            by_user: user,
            at: now,
        }),
        issued_at: now,
        expires_at: Timestamp::from_unix_seconds(T0 + 300).unwrap(),
    };
    let token = ApprovalToken::mint(claims, &signer).unwrap();
    let start = CommandBody::JobStart(JobStart { job_id: job, token });
    assert_eq!(run.run(Some(&printer), start).await, Outcome::Ok);
    run.wait_state(PrinterState::Idle).await;
    run.core.shutdown().await;

    let logs = String::from_utf8_lossy(&capture.0.lock().unwrap()).into_owned();
    // The capture works: our own events at every level are in it.
    for expected in [
        "command accepted",
        "printer connected",
        "job started",
        "DEBUG",
    ] {
        assert!(
            logs.contains(expected),
            "no {expected:?} in the capture:\n{logs}"
        );
    }
    for secret in [ACCESS_CODE, TRAY_CODE, key_hex.as_str(), URL_SECRET] {
        assert!(!logs.contains(secret), "{secret} leaked into the logs");
    }
    // Nor is any secret written in the clear to the data folder.
    for path in walk(dir.path()) {
        let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
        for secret in [ACCESS_CODE, TRAY_CODE, key_hex.as_str(), URL_SECRET] {
            assert!(!text.contains(secret), "{secret} in {}", path.display());
        }
    }
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}
