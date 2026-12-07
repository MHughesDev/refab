//! Bridge core tests: commands through the gate to real drivers (the fake
//! Marlin serial device) or a spy, with the job cache, local settings,
//! secrets and failure behaviour. Time is simulated
//! (`start_paused`), so prints of thousands of lines run in milliseconds.
//!
//! - `jobs`: prepare, start, finish, after-print, update;
//! - `faults`: runout, panel pauses, unplug, restart, sleep, cloud loss;
//! - `settings`: local settings and `config.sync`;
//! - `safety`: nothing reaches a driver without the gate; secrets.

mod capabilities;
mod faults;
mod forget;
mod jobs;
mod network;
mod ordering;
mod power;
mod query;
mod reconnect;
mod safety;
mod settings;
mod spy;
mod standing;
mod usb_watch;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use refab_config::sync::config_sync;
use refab_config::{ResolvedBridge, ResolvedPrinter};
use refab_driver::PrinterDriver;
use refab_driver_marlin_usb::MarlinConfig;
use refab_driver_marlin_usb::sim::{self, FakeMarlinConfig, FakeMarlinHandle};
use refab_link::{CommandHandler, DeviceIdentity, DeviceKey, DeviceKeyStore, MemoryKeyStore};
use refab_protocol::commands::{Connection, JobPrepare, JobRef, JobResume, JobStart, PrinterAdd};
use refab_protocol::events::{PrinterDiscovered, PrinterSnapshot, PrinterState};
use refab_protocol::ids::KeyId;
use refab_protocol::token::{
    Approval, ApprovalClaims, ApprovalToken, BedClear, TokenKeySet, TokenSigner,
};
use refab_protocol::{
    AccountId, Ack, AckStatus, BridgeBody, Command, CommandBody, DeviceId, DriverName, JobId,
    MessageId, Outcome, PrinterId, RejectReason, Secret, Sha256Hex, Timestamp, TokenId, UserId,
};
use tempfile::TempDir;

use crate::cache::tests::{FakeDownloader, sha};
use crate::drivers::DriverFactory;
use crate::keep_awake::RecordingPower;
use crate::registry::PrinterConfig;
use crate::secrets::{AccessCodeStore, MemoryAccessCodeStore};
use crate::sink::MemorySink;
use crate::time::TimeSource;
use crate::{BridgeCore, CoreConfig, CoreDeps};

/// 2026-12-02T12:00:00Z, the tests' wall clock.
pub(crate) const T0: i64 = 1_796_212_800;

const CROCKFORD: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A valid ULID made from `n`.
pub(crate) fn ulid(n: u128) -> String {
    let mut s = String::from("01JD7X8K3M");
    for i in (0..16).rev() {
        s.push(CROCKFORD[((n >> (i * 5)) & 31) as usize] as char);
    }
    s
}

/// The bridge clock, in sync with the hub (offset 0) unless a test says.
pub(crate) struct FakeTime {
    now: Mutex<i64>,
    offset: Mutex<Option<i64>>,
}

impl FakeTime {
    fn new() -> Self {
        FakeTime {
            now: Mutex::new(T0),
            offset: Mutex::new(Some(0)),
        }
    }
}

impl TimeSource for FakeTime {
    fn now(&self) -> Timestamp {
        Timestamp::from_unix_seconds(*self.now.lock().unwrap()).unwrap()
    }

    fn clock_offset_s(&self) -> Option<i64> {
        *self.offset.lock().unwrap()
    }
}

/// `marlin_usb` printers on fake Marlin devices; the newest device of each
/// printer is kept for the test to script.
#[derive(Default)]
pub(crate) struct SimDrivers {
    pub(crate) device: FakeMarlinConfig,
    devices: Mutex<BTreeMap<PrinterId, FakeMarlinHandle>>,
}

impl SimDrivers {
    pub(crate) fn device(&self, printer: &PrinterId) -> FakeMarlinHandle {
        self.devices.lock().unwrap()[printer].clone()
    }
}

impl DriverFactory for SimDrivers {
    fn supports(&self, name: &DriverName) -> bool {
        name.as_str() == "marlin_usb"
    }

    fn create(
        &self,
        printer: &PrinterId,
        _config: &PrinterConfig,
        _access_code: Option<Secret>,
    ) -> Result<Box<dyn PrinterDriver>, String> {
        let sim::Wired { driver, device } = sim::wire(self.device.clone(), MarlinConfig::default());
        self.devices.lock().unwrap().insert(printer.clone(), device);
        Ok(Box::new(driver))
    }

    fn discover(&self) -> Vec<PrinterDiscovered> {
        Vec::new()
    }
}

/// A slicer-like start, then `moves` moves (5 ms each on the fake device).
pub(crate) fn gcode(moves: usize) -> Vec<u8> {
    let mut text = String::from("; test job\nM140 S60\nM104 S200\nG28\nG1 Z0.3 F3000\n");
    for i in 0..moves {
        text.push_str(&format!(
            "G1 X{} Y{} E{} F1500\n",
            i % 100,
            (i / 100) % 100,
            i
        ));
    }
    text.push_str("M104 S0\nM140 S0\n");
    text.into_bytes()
}

/// Printer settings that pass every gate rule: caps 250 °C nozzle (printer
/// max 260) and 100 °C bed (printer max 110), bed-clear required,
/// `always_ask`.
pub(crate) fn printer_settings() -> ResolvedPrinter {
    let mut printer = ResolvedPrinter::default();
    printer.machine.max_nozzle_c = Some(260);
    printer.machine.max_bed_c = Some(110);
    printer.safety.max_nozzle_c = Some(250);
    printer.safety.max_bed_c = Some(100);
    printer
}

/// One bridge core with a paired identity, a fake clock, a recording sink,
/// on a temporary data folder.
pub(crate) struct Harness {
    pub(crate) dir: TempDir,
    pub(crate) time: Arc<FakeTime>,
    pub(crate) sink: Arc<MemorySink>,
    pub(crate) power: Arc<RecordingPower>,
    pub(crate) downloader: Arc<FakeDownloader>,
    pub(crate) codes: Arc<dyn AccessCodeStore>,
    pub(crate) identity: Arc<dyn DeviceKeyStore>,
    pub(crate) drivers: Arc<dyn DriverFactory>,
    pub(crate) core: BridgeCore,
    pub(crate) signer: TokenSigner,
    pub(crate) device_id: DeviceId,
    pub(crate) printer: PrinterId,
    pub(crate) printer_settings: ResolvedPrinter,
    pub(crate) bridge_settings: ResolvedBridge,
    /// More printers the harness `config.sync` names (it is the whole set).
    pub(crate) other_printers: Vec<PrinterId>,
    next: u128,
    config_version: u64,
}

/// Test-only signing key. Never use it anywhere else.
fn test_only_signer() -> TokenSigner {
    TokenSigner::from_secret_bytes(KeyId::parse("test-only-key-1").unwrap(), &[7; 32])
}

impl Harness {
    /// A paired bridge with the given drivers, no printers yet.
    pub(crate) fn new(drivers: Arc<dyn DriverFactory>) -> Self {
        Self::with_stores(
            drivers,
            Arc::new(MemoryAccessCodeStore::new()),
            None,
            tempfile::tempdir().unwrap(),
        )
    }

    /// The same with chosen secret stores; `identity: None` = a memory
    /// store holding a test identity.
    pub(crate) fn with_stores(
        drivers: Arc<dyn DriverFactory>,
        codes: Arc<dyn AccessCodeStore>,
        identity: Option<Arc<dyn DeviceKeyStore>>,
        dir: TempDir,
    ) -> Self {
        let signer = test_only_signer();
        let device_id = DeviceId::parse(&format!("dev_{}", ulid(1))).unwrap();
        let identity = identity.unwrap_or_else(|| Arc::new(MemoryKeyStore::new()));
        if identity.load().unwrap().is_none() {
            identity
                .save(&DeviceIdentity {
                    device_id: device_id.clone(),
                    key: DeviceKey::from_secret_bytes(&[3; 32]),
                    token_keys: TokenKeySet {
                        keys: vec![signer.public_key()],
                    },
                })
                .unwrap();
        }
        let time = Arc::new(FakeTime::new());
        let sink = Arc::new(MemorySink::new());
        let power = Arc::new(RecordingPower::new());
        let downloader = Arc::new(FakeDownloader::default());
        let core = Self::start_core(
            &dir,
            &identity,
            &codes,
            &time,
            &sink,
            &drivers,
            &downloader,
            &power,
        );
        Harness {
            dir,
            time,
            sink,
            power,
            downloader,
            codes,
            identity,
            drivers,
            core,
            signer,
            device_id,
            printer: PrinterId::parse(&format!("prn_{}", ulid(1))).unwrap(),
            printer_settings: printer_settings(),
            bridge_settings: ResolvedBridge::default(),
            other_printers: Vec::new(),
            next: 1000,
            config_version: 0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn start_core(
        dir: &TempDir,
        identity: &Arc<dyn DeviceKeyStore>,
        codes: &Arc<dyn AccessCodeStore>,
        time: &Arc<FakeTime>,
        sink: &Arc<MemorySink>,
        drivers: &Arc<dyn DriverFactory>,
        downloader: &Arc<FakeDownloader>,
        power: &Arc<RecordingPower>,
    ) -> BridgeCore {
        BridgeCore::start(
            CoreConfig::new(dir.path()),
            CoreDeps {
                identity: identity.clone(),
                access_codes: codes.clone(),
                time: time.clone(),
                sink: sink.clone(),
                drivers: drivers.clone(),
                downloader: downloader.clone(),
                power: power.clone(),
            },
        )
        .unwrap()
    }

    /// Stop the core and start a new one on the same data folder (a bridge
    /// restart). Nothing in memory survives; settings come back with the
    /// next `config.sync`.
    pub(crate) async fn restart(&mut self) {
        self.core.shutdown().await;
        self.sink.clear();
        self.core = Self::start_core(
            &self.dir,
            &self.identity,
            &self.codes,
            &self.time,
            &self.sink,
            &self.drivers,
            &self.downloader,
            &self.power,
        );
    }

    pub(crate) fn fresh(&mut self) -> u128 {
        self.next += 1;
        self.next
    }

    pub(crate) fn msg_id(&mut self) -> MessageId {
        let n = self.fresh();
        MessageId::parse(&format!("cmd_{}", ulid(n))).unwrap()
    }

    /// A command for the harness printer (when printer-scoped), sent now,
    /// expiring in 60 s.
    pub(crate) fn cmd(&mut self, body: CommandBody) -> Command {
        let now = self.time.now();
        let printer = match body.scope() {
            refab_protocol::Scope::Device => None,
            _ => Some(self.printer.clone()),
        };
        Command::new(
            self.msg_id(),
            now,
            now.checked_add_seconds(60).unwrap(),
            printer,
            body,
        )
        .unwrap()
    }

    /// Hand `command` to the core as the link does; the ack.
    pub(crate) async fn send(&self, command: Command) -> Ack {
        self.core.handle(command).await
    }

    /// Send and expect it accepted; its ID.
    #[track_caller]
    pub(crate) fn accepted(ack: &Ack) {
        assert_eq!(ack.status, AckStatus::Accepted, "{ack:?}");
    }

    #[track_caller]
    pub(crate) fn rejected(ack: &Ack, reason: RejectReason) {
        assert_eq!(ack.status, AckStatus::Rejected { reason }, "{ack:?}");
    }

    /// The `result` of a command, once sent.
    pub(crate) fn result_of(&self, id: &MessageId) -> Option<Outcome> {
        self.sink
            .sent()
            .into_iter()
            .find_map(|(_, body)| match body {
                BridgeBody::Result(r) if &r.command_id == id => Some(r.outcome),
                _ => None,
            })
    }

    /// Wait (simulated time) for the `result` of a command.
    pub(crate) async fn result(&self, id: &MessageId) -> Outcome {
        let mut outcome = None;
        self.wait_until(&format!("a result for {id}"), |h| {
            outcome = h.result_of(id);
            outcome.is_some()
        })
        .await;
        outcome.unwrap()
    }

    /// Send, expect accepted, wait for an `ok` result.
    pub(crate) async fn run_ok(&mut self, body: CommandBody) {
        let command = self.cmd(body);
        self.run_ok_cmd(command).await;
    }

    /// Send a built command, expect accepted, wait for an `ok` result.
    pub(crate) async fn run_ok_cmd(&mut self, command: Command) {
        let id = command.id().clone();
        Self::accepted(&self.send(command).await);
        assert_eq!(self.result(&id).await, Outcome::Ok);
    }

    /// Poll `cond` every 10 ms of simulated time, for up to 10 simulated
    /// minutes.
    pub(crate) async fn wait_until(&self, what: &str, mut cond: impl FnMut(&Harness) -> bool) {
        for _ in 0..60_000 {
            if cond(self) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("timed out waiting for {what}");
    }

    /// Let simulated time run for `d`.
    pub(crate) async fn run_for(&self, d: Duration) {
        tokio::time::sleep(d).await;
    }

    /// The harness printer in the core's snapshot.
    pub(crate) fn snapshot(&self) -> PrinterSnapshot {
        self.core
            .snapshot_now()
            .printers
            .into_iter()
            .find(|p| p.printer_id == self.printer)
            .expect("the printer is in the snapshot")
    }

    pub(crate) fn state(&self) -> PrinterState {
        self.snapshot().state
    }

    pub(crate) async fn wait_state(&self, state: PrinterState) {
        self.wait_until(&format!("state {state:?}"), |h| h.state() == state)
            .await;
    }

    /// Every message of one kind sent so far.
    pub(crate) fn sent<T>(&self, pick: impl Fn(BridgeBody) -> Option<T>) -> Vec<T> {
        self.sink
            .sent()
            .into_iter()
            .filter_map(|(_, b)| pick(b))
            .collect()
    }

    /// Warnings sent to the cloud (`log`).
    pub(crate) fn notices(&self) -> Vec<String> {
        self.sent(|b| match b {
            BridgeBody::Log(l) => Some(l.message),
            _ => None,
        })
    }

    /// `config.sync` with the harness settings (a new version each time),
    /// for the harness printer and `other_printers`.
    pub(crate) async fn sync(&mut self) {
        let mut printers = vec![self.printer.clone()];
        printers.extend(self.other_printers.clone());
        self.sync_only(&printers).await;
    }

    /// `config.sync` naming only `printers`, each with the harness settings.
    pub(crate) async fn sync_only(&mut self, printers: &[PrinterId]) {
        let sync = self.sync_body(printers);
        self.run_ok(CommandBody::ConfigSync(sync)).await;
    }

    /// The next `config.sync` naming only `printers`.
    pub(crate) fn sync_body(
        &mut self,
        printers: &[PrinterId],
    ) -> refab_protocol::commands::ConfigSync {
        self.config_version += 1;
        let printers: Vec<_> = printers
            .iter()
            .map(|p| (p.clone(), self.printer_settings.clone()))
            .collect();
        config_sync(self.config_version, &self.bridge_settings, &printers)
    }

    /// `printer.add` of the harness printer (USB), then wait until idle.
    pub(crate) async fn add_printer(&mut self, access_code: Option<&str>) {
        let add = PrinterAdd {
            name: "Ender 3".into(),
            driver: DriverName::parse("marlin_usb").unwrap(),
            connection: Connection::Usb {
                port: "COM3".into(),
                baud: None,
            },
            access_code: access_code.map(Secret::new),
            discovery_key: None,
        };
        self.run_ok(CommandBody::PrinterAdd(add)).await;
        self.wait_state(PrinterState::Idle).await;
    }

    /// A paired bridge with the printer added, settings synced.
    pub(crate) async fn ready(drivers: Arc<dyn DriverFactory>) -> Self {
        let mut h = Harness::new(drivers);
        h.sync().await;
        h.add_printer(None).await;
        // As the server does: a sync naming the printer follows its add.
        h.sync().await;
        h
    }

    pub(crate) fn job_id(&mut self) -> JobId {
        let n = self.fresh();
        JobId::parse(&format!("job_{}", ulid(n))).unwrap()
    }

    pub(crate) fn url(job: &JobId) -> String {
        format!("https://files.test/{job}.gcode?sig=presigned")
    }

    /// `job.prepare` of `served` as a file claimed to hash to `claimed`;
    /// the command ID.
    pub(crate) async fn prepare_as(
        &mut self,
        job: &JobId,
        served: &[u8],
        claimed: &[u8],
    ) -> MessageId {
        let url = Self::url(job);
        self.downloader.serve(&url, served);
        let command = self.cmd(CommandBody::JobPrepare(JobPrepare {
            job_id: job.clone(),
            gcode_url: Secret::new(url),
            gcode_sha256: sha(claimed),
            size_bytes: claimed.len() as u64,
        }));
        let id = command.id().clone();
        Self::accepted(&self.send(command).await);
        id
    }

    /// Prepare `file` and expect it ready.
    pub(crate) async fn prepare(&mut self, file: &[u8]) -> JobId {
        let job = self.job_id();
        let id = self.prepare_as(&job, file, file).await;
        assert_eq!(self.result(&id).await, Outcome::Ok);
        job
    }

    /// Human approval with a per-print bed-clear confirmation, valid 5 min.
    pub(crate) fn human_claims(&mut self, job: &JobId, file_sha: Sha256Hex) -> ApprovalClaims {
        let n = self.fresh();
        let now = self.time.now();
        let user = UserId::parse(&format!("usr_{}", ulid(1))).unwrap();
        ApprovalClaims {
            token_id: TokenId::parse(&format!("tok_{}", ulid(n))).unwrap(),
            account_id: AccountId::parse(&format!("acc_{}", ulid(1))).unwrap(),
            device_id: self.device_id.clone(),
            printer_id: self.printer.clone(),
            job_id: job.clone(),
            gcode_sha256: file_sha,
            approval: Approval::Human {
                by_user: user.clone(),
                at: now,
            },
            bed_clear: Some(BedClear::Confirmed {
                by_user: user,
                at: now,
            }),
            issued_at: now,
            expires_at: now.checked_add_seconds(300).unwrap(),
        }
    }

    pub(crate) fn mint(&self, claims: ApprovalClaims) -> ApprovalToken {
        ApprovalToken::mint(claims, &self.signer).unwrap()
    }

    /// `job.start` with a valid human token for `file`.
    pub(crate) fn start_cmd(&mut self, job: &JobId, file: &[u8]) -> Command {
        let claims = self.human_claims(job, sha(file));
        let token = self.mint(claims);
        self.cmd(CommandBody::JobStart(JobStart {
            job_id: job.clone(),
            token,
        }))
    }

    /// Prepare and start `file`; wait until printing.
    pub(crate) async fn print(&mut self, file: &[u8]) -> JobId {
        let job = self.prepare(file).await;
        let start = self.start_cmd(&job, file);
        let id = start.id().clone();
        Self::accepted(&self.send(start).await);
        assert_eq!(self.result(&id).await, Outcome::Ok);
        self.wait_state(PrinterState::Printing).await;
        job
    }

    pub(crate) fn pause_cmd(&mut self, job: &JobId) -> Command {
        self.cmd(CommandBody::JobPause(JobRef {
            job_id: job.clone(),
        }))
    }

    pub(crate) fn cancel_cmd(&mut self, job: &JobId) -> Command {
        self.cmd(CommandBody::JobCancel(JobRef {
            job_id: job.clone(),
        }))
    }

    pub(crate) fn resume_cmd(&mut self, job: &JobId, token: Option<ApprovalToken>) -> Command {
        self.cmd(CommandBody::JobResume(JobResume {
            job_id: job.clone(),
            token,
        }))
    }

    /// A human token for a resume (no bed-clear: the print is on the bed).
    pub(crate) fn human_resume_token(&mut self, job: &JobId, file: &[u8]) -> ApprovalToken {
        let mut claims = self.human_claims(job, sha(file));
        claims.bed_clear = None;
        self.mint(claims)
    }
}

/// Lines the fake device executed after `from` (an index into
/// `executed()`).
pub(crate) fn executed_since(device: &FakeMarlinHandle, from: usize) -> Vec<String> {
    device.executed().into_iter().skip(from).collect()
}
