//! A network printer's key never reaches a log (CLAUDE.md rule 5,
//! ADR-0045): a wrong key refused, the right one accepted, a key typed in
//! the tray, a key changed by `printer.update`, then the printer removed.
//! Every event is captured at TRACE level, `log` records included, with
//! the real (test-protected) secret store and the fake Moonraker. Its own
//! test binary, so no other test registers log callsites during the capture.

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use refab_bridge_core::cache::{ChunkStream, DownloadError};
use refab_bridge_core::keep_awake::RecordingPower;
use refab_bridge_core::network;
use refab_bridge_core::registry::PrinterConfig;
use refab_bridge_core::secrets::{Protector, SecretError};
use refab_bridge_core::sink::MemorySink;
use refab_bridge_core::{
    AccessCodeStore, BridgeCore, CoreConfig, CoreDeps, Downloader, DriverFactory,
    ProtectedAccessCodeStore, ProtectedKeyStore, TimeSource,
};
use refab_config::sync::config_sync;
use refab_driver::transport::memory::MemoryRequestTransport;
use refab_driver::transport::{Request, RequestTransport, Response};
use refab_driver::{PrinterDriver, TokioClock, TransportError, async_trait};
use refab_driver_moonraker::sim::{FakeMoonraker, FakeMoonrakerConfig};
use refab_driver_moonraker::{MoonrakerConfig, MoonrakerDriver};
use refab_link::{CommandHandler, DeviceIdentity, DeviceKey, DeviceKeyStore};
use refab_protocol::commands::{Connection, Empty, PrinterAdd, PrinterUpdate};
use refab_protocol::events::{PrinterDiscovered, PrinterState};
use refab_protocol::ids::KeyId;
use refab_protocol::token::{TokenKeySet, TokenSigner};
use refab_protocol::{
    AckStatus, BridgeBody, Command, CommandBody, DeviceId, DriverName, MessageId, Outcome,
    PrinterId, Secret, Timestamp,
};
use zeroize::Zeroizing;

const T0: i64 = 1_796_212_800;
const KEY: &str = "n3twork-k3y-0f-the-v0ron";
const WRONG_KEY: &str = "wr0ng-k3y-typed-first";
const TRAY_KEY: &str = "tr4y-n3twork-k3y-77";
const IDENTITY: &str = "cpu:10000000a1b2c3d4";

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

struct NoDownloads;

impl Downloader for NoDownloads {
    fn get(&self, _url: &Secret) -> BoxFuture<'static, Result<ChunkStream, DownloadError>> {
        Box::pin(async { Err(DownloadError::Status(404)) })
    }
}

/// Adds the key header, as the real HTTP transport does, and logs each
/// request at TRACE the way a careless transport might: the request's
/// Debug output must not carry the key.
struct WithKey {
    inner: MemoryRequestTransport,
    key: Option<Secret>,
}

#[async_trait]
impl RequestTransport for WithKey {
    async fn send(&self, request: Request) -> Result<Response, TransportError> {
        let request = match &self.key {
            Some(k) => request.header("X-Api-Key", k.expose().to_owned()),
            None => request,
        };
        tracing::trace!(method = ?request.method, path = %request.path, "request");
        self.inner.send(request).await
    }
}

struct SimNet(FakeMoonraker);

impl DriverFactory for SimNet {
    fn supports(&self, name: &DriverName) -> bool {
        name.as_str() == "moonraker"
    }

    fn create(
        &self,
        _printer: &PrinterId,
        config: &PrinterConfig,
        access_code: Option<Secret>,
    ) -> Result<Box<dyn PrinterDriver>, String> {
        let (http, ws, _cable) = self.0.wire();
        let sent = access_code.is_some();
        let driver = MoonrakerDriver::new(
            Box::new(WithKey {
                inner: http,
                key: access_code,
            }),
            Box::new(ws),
            TokioClock::shared(),
            MoonrakerConfig::default(),
        )
        .with_api_key_sent(sent);
        Ok(refab_bridge_core::drivers::moonraker_driver(config, driver))
    }

    fn discover(&self) -> Vec<PrinterDiscovered> {
        Vec::new()
    }
}

struct Run {
    core: BridgeCore,
    sink: Arc<MemorySink>,
    next: u32,
}

fn id(prefix: &str, n: u32) -> String {
    format!("{prefix}_01JD7X8K3M5N6P7Q8R9S0T{n:04}")
}

impl Run {
    async fn run(&mut self, printer: Option<&PrinterId>, body: CommandBody) -> Outcome {
        self.next += 1;
        let command = Command::new(
            MessageId::parse(&id("cmd", self.next)).unwrap(),
            Timestamp::from_unix_seconds(T0).unwrap(),
            Timestamp::from_unix_seconds(T0 + 60).unwrap(),
            printer.cloned(),
            body,
        )
        .unwrap();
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

fn add(key: &str) -> CommandBody {
    CommandBody::PrinterAdd(PrinterAdd {
        name: "Voron".into(),
        driver: DriverName::parse("moonraker").unwrap(),
        connection: Connection::Network {
            host: "192.168.1.50".into(),
            port: None,
            tls: false,
        },
        access_code: Some(Secret::new(key)),
        discovery_key: Some(network::discovery_key(
            "moonraker",
            Some(IDENTITY),
            "192.168.1.50",
            7125,
        )),
    })
}

#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn access_code_never_in_bridge_logs() {
    let capture = Capture::default();
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    tracing_log::LogTracer::init().unwrap();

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
    identity
        .save(&DeviceIdentity {
            device_id: DeviceId::parse(&id("dev", 1)).unwrap(),
            key: DeviceKey::from_secret_bytes(&[3; 32]),
            token_keys: TokenKeySet {
                keys: vec![signer.public_key()],
            },
        })
        .unwrap();

    let sim = FakeMoonraker::new(FakeMoonrakerConfig {
        api_key: Some(KEY.into()),
        ..FakeMoonrakerConfig::default()
    });
    let sink = Arc::new(MemorySink::new());
    let core = BridgeCore::start(
        CoreConfig::new(dir.path().join("data")),
        CoreDeps {
            identity,
            access_codes: codes.clone(),
            time: Arc::new(FixedTime),
            sink: sink.clone(),
            drivers: Arc::new(SimNet(sim.clone())),
            downloader: Arc::new(NoDownloads),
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
    let sync = config_sync(
        1,
        &Default::default(),
        &[(printer.clone(), Default::default())],
    );
    assert_eq!(
        run.run(None, CommandBody::ConfigSync(sync)).await,
        Outcome::Ok
    );

    // A wrong key: refused, and deleted.
    let outcome = run.run(Some(&printer), add(WRONG_KEY)).await;
    assert!(
        matches!(&outcome, Outcome::Error { code, .. } if code == network::code::KEY_REFUSED),
        "{outcome:?}"
    );
    assert!(codes.get(&printer).unwrap().is_none());
    // The right key: kept, sealed.
    assert_eq!(run.run(Some(&printer), add(KEY)).await, Outcome::Ok);
    run.wait_state(PrinterState::Idle).await;
    // A key typed in the tray (wrong here), then the right one by update.
    run.core
        .set_access_code(&printer, &Secret::new(TRAY_KEY))
        .unwrap();
    let update = PrinterUpdate {
        name: None,
        connection: None,
        access_code: Some(Secret::new(KEY)),
    };
    assert_eq!(
        run.run(Some(&printer), CommandBody::PrinterUpdate(update))
            .await,
        Outcome::Ok
    );
    run.wait_state(PrinterState::Idle).await;
    // Removed: the key goes with it.
    assert_eq!(
        run.run(Some(&printer), CommandBody::PrinterRemove(Empty {}))
            .await,
        Outcome::Ok
    );
    assert!(codes.get(&printer).unwrap().is_none());
    run.core.shutdown().await;

    let logs = String::from_utf8_lossy(&capture.0.lock().unwrap()).into_owned();
    for expected in ["command accepted", "printer connected", "request", "TRACE"] {
        assert!(
            logs.contains(expected),
            "no {expected:?} in the capture:\n{logs}"
        );
    }
    for secret in [KEY, WRONG_KEY, TRAY_KEY] {
        assert!(!logs.contains(secret), "{secret} leaked into the logs");
    }
    // Nor in the clear anywhere in the data folder, nor in what was sent
    // to the server.
    for path in walk(dir.path()) {
        let text = String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned();
        for secret in [KEY, WRONG_KEY, TRAY_KEY] {
            assert!(!text.contains(secret), "{secret} in {}", path.display());
        }
    }
    let sent = format!("{:?}", run.sink.sent());
    for secret in [KEY, WRONG_KEY, TRAY_KEY] {
        assert!(!sent.contains(secret), "{secret} sent to the server");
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
