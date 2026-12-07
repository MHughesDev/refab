//! The bridge core: cloud link → gate → printer tasks.
//!
//! [`BridgeCore`] is the link's [`CommandHandler`]. Every command goes
//! through [`refab_gate::Gate::check`] first, with the bridge clock and its
//! offset to hub time, the last `config.sync`, the printer's local opt-in,
//! its state with the pause reason, its prepared or running job and, for a
//! start, the cached file. The ack is the gate's verdict. Only an accepted
//! command is executed, and only then does anything reach a printer task
//! and its driver. Two checks the gate leaves to the core come after it:
//! `job.pause`, `job.resume` and `job.cancel` must name the job running on
//! that printer, and a printer-scoped command needs a printer the bridge
//! knows (`not_allowed`, final).
//!
//! It is also the link's [`SnapshotProvider`], and the API the tray UI
//! (M1-06) calls: the local "Allow auto-approve" tick, access codes typed on
//! the PC, PC sleep and wake, the pending update.

mod network_ops;
mod usb_watch;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use refab_config::sync::from_settings;
use refab_config::{Actor as SettingsActor, OnServerDisconnect, ResolvedBridge};
use refab_driver::{Axes, Heater as DriverHeater, RelativeMove};
use refab_driver_moonraker::{TempCaps, UserCaps};
use refab_gate::{
    ActionClass, Context, FileStore, Gate, PreScan, PreparedJob as GatePreparedJob, ScanPolicy,
    SyncedConfig, start_scan_policy,
};
use refab_link::{CommandHandler, DeviceKeyStore, LinkStatus, SnapshotProvider};
use refab_protocol::commands::{
    Axis, ConfigSync, Connection, JobPrepare, LOCAL_ONLY_FIELDS, PrinterAdd, PrinterUpdate,
    Settings, UpdateAvailable,
};
use refab_protocol::events::{CapabilitiesReport, Heater, PrinterSnapshot, StateSnapshot};
use refab_protocol::token::TokenVerifier;
use refab_protocol::{
    Ack, AckStatus, BridgeBody, Command, CommandBody, CommandResult, DeviceId, MessageId, Outcome,
    PrinterId, RejectReason, Secret, Sha256Hex,
};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::blocking::blocking;
use crate::cache::{Downloader, JobCache};
use crate::drivers::DriverFactory;
use crate::keep_awake::{KeepAwake, PowerControl};
use crate::local::{LocalSettingsError, LocalSettingsStore};
use crate::network::{self, ConnectionChanges};
use crate::printer::{
    Action, Actor, DEFAULT_FEEDRATE_MM_MIN, Env, Op, PreparedInfo, PrinterView, Restore, SleepWatch,
};
use crate::registry::{PrinterConfig, PrinterRecord, Registry};
use crate::secrets::AccessCodeStore;
use crate::sink::EventSink;
use crate::standing::{self, RecordingSink, StandingStore};
use crate::time::TimeSource;

/// Where the core keeps its files.
#[derive(Clone, Debug)]
pub struct CoreConfig {
    /// The bridge data folder: dedupe store, printers, local settings.
    pub data_dir: PathBuf,
    /// The job cache folder; `None` = `<data_dir>/job_cache`.
    pub job_cache_dir: Option<PathBuf>,
}

impl CoreConfig {
    /// Everything under `data_dir`.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        CoreConfig {
            data_dir: data_dir.into(),
            job_cache_dir: None,
        }
    }
}

/// What the core is built from. In the bridge: the DPAPI stores, the link's
/// clock and handle (through a [`crate::DeferredSink`]), the standard
/// drivers, the HTTP downloader and the platform's power control.
pub struct CoreDeps {
    /// The device identity (pairing): the gate needs the device ID and the
    /// pinned token keys.
    pub identity: Arc<dyn DeviceKeyStore>,
    /// Printer access codes.
    pub access_codes: Arc<dyn AccessCodeStore>,
    /// The bridge clock and its offset to hub time.
    pub time: Arc<dyn TimeSource>,
    /// Where events and results go.
    pub sink: Arc<dyn EventSink>,
    /// Which driver drives which printer.
    pub drivers: Arc<dyn DriverFactory>,
    /// Fetches job files.
    pub downloader: Arc<dyn Downloader>,
    /// Keeps the PC awake.
    pub power: Arc<dyn PowerControl>,
}

/// A PC power change the tray app reports (Windows `WM_POWERBROADCAST`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerEvent {
    /// The PC is going to sleep.
    Suspend,
    /// The PC woke up.
    Resume,
}

/// Why a tray request failed.
#[derive(Debug)]
pub enum TrayError {
    /// No such printer.
    UnknownPrinter,
    /// The local setting was not changed.
    LocalSettings(LocalSettingsError),
    /// The secret store failed.
    Secret(String),
    /// A job is printing on the printer (Reconnect waits until it is not).
    PrinterActive,
}

impl std::fmt::Display for TrayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TrayError::UnknownPrinter => f.write_str("unknown printer"),
            TrayError::PrinterActive => {
                f.write_str("it is printing: stop the print or let it finish first")
            }
            TrayError::LocalSettings(e) => write!(f, "{e}"),
            TrayError::Secret(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for TrayError {}

struct PrinterHandle {
    tx: mpsc::UnboundedSender<Op>,
    view: Arc<Mutex<PrinterView>>,
    task: JoinHandle<()>,
}

struct Inner {
    identity_store: Arc<dyn DeviceKeyStore>,
    identity: Mutex<Option<(DeviceId, TokenVerifier)>>,
    codes: Arc<dyn AccessCodeStore>,
    time: Arc<dyn TimeSource>,
    drivers: Arc<dyn DriverFactory>,
    gate: Mutex<Gate<FileStore>>,
    bridge: RwLock<Option<ResolvedBridge>>,
    local: Arc<LocalSettingsStore>,
    /// The bridge's own auto-approve records (ADR-0047).
    standing: Arc<StandingStore>,
    cache: Arc<JobCache>,
    env: Arc<Env>,
    printers: Mutex<BTreeMap<PrinterId, PrinterHandle>>,
    /// Stop-direction commands accepted per printer (G-07): a heat, move,
    /// start, resume or raw G-code command received before one is refused.
    stops: Mutex<BTreeMap<PrinterId, u64>>,
    /// The person's temperature caps per printer, for drivers that check
    /// them too (the Moonraker driver, ADR-0050); set from every sync.
    caps: Mutex<BTreeMap<PrinterId, UserCaps>>,
    /// Printers added by `printer.add` on this connection that no
    /// `config.sync` has named yet. A sync built before the server stored
    /// the printer can arrive after the add; it does not forget these. The
    /// set is cleared when the connection drops, so the sync on the next
    /// connection forgets any the server did not keep.
    pending_adds: Mutex<BTreeSet<PrinterId>>,
    update: Mutex<Option<UpdateAvailable>>,
    cloud_connected: AtomicBool,
    changes: ConnectionChanges,
    /// Runs before each pre-scan, so a test can hold a scan (G-07).
    #[cfg(test)]
    scan_hook: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

/// How many times a start's file is scanned when the settings or the
/// prepared file keep changing while it is scanned (G-07).
const SCAN_ATTEMPTS: u32 = 3;

/// What a start's file is scanned for: the policy rule 10 will use, the
/// prepared file's SHA-256 and its cached path.
#[derive(Clone, Debug, PartialEq)]
struct ScanTarget {
    policy: ScanPolicy,
    sha: Sha256Hex,
    path: PathBuf,
}

fn scan_target(
    command: &Command,
    config: Option<&SyncedConfig>,
    view: Option<&PrinterView>,
) -> Option<ScanTarget> {
    let policy = start_scan_policy(command, config)?;
    let prepared = view?.prepared.as_ref()?;
    Some(ScanTarget {
        policy,
        sha: prepared.gcode_sha256.clone(),
        path: prepared.path.clone(),
    })
}

/// The person's caps for `printer` in `config`; unknown when it has none.
fn temp_caps(config: Option<&SyncedConfig>, printer: &PrinterId) -> TempCaps {
    match config.map(|c| c.printer(printer)) {
        Some(refab_gate::PrinterSettings::Synced(p)) => TempCaps {
            nozzle_c: p.nozzle_cap_c().map(f32::from),
            bed_c: p.bed_cap_c().map(f32::from),
        },
        _ => TempCaps::default(),
    }
}

/// The bridge core. Cheap to clone; every clone is the same core.
#[derive(Clone)]
pub struct BridgeCore {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for BridgeCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BridgeCore").finish_non_exhaustive()
    }
}

fn reject(command_id: MessageId, reason: RejectReason, detail: impl Into<String>) -> Ack {
    Ack {
        command_id,
        status: AckStatus::Rejected { reason },
        detail: Some(detail.into()),
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether a settings object still carries a bridge-local field anywhere.
/// The protocol strips them when it parses; this is the core's own check.
fn carries_local_fields(settings: &Settings) -> bool {
    fn walk(v: &serde_json::Value) -> bool {
        match v {
            serde_json::Value::Object(map) => {
                LOCAL_ONLY_FIELDS.iter().any(|f| map.contains_key(*f)) || map.values().any(walk)
            }
            serde_json::Value::Array(items) => items.iter().any(walk),
            _ => false,
        }
    }
    walk(&serde_json::Value::Object(settings.as_map().clone()))
}

impl BridgeCore {
    /// Start the core: open the dedupe store, the printer registry and the
    /// local settings under `config.data_dir`, and start a task for every
    /// known printer. A print the bridge was running when it last stopped is
    /// reported as a fault pause. Must run inside a tokio runtime.
    pub fn start(config: CoreConfig, deps: CoreDeps) -> io::Result<BridgeCore> {
        fs::create_dir_all(&config.data_dir)?;
        let now = deps.time.now();
        // Loaded before the bridge connects (ADR-0016); missing or damaged
        // counts as lost and fails closed.
        let (store, store_start) = FileStore::open(config.data_dir.join("dedupe.v1"), now);
        // Beside the dedupe store; unreadable counts as an interruption now.
        let standing = Arc::new(StandingStore::open(
            config.data_dir.join("standing.v1.json"),
            standing::hub_now(&*deps.time),
        ));
        let local = Arc::new(LocalSettingsStore::open(
            config.data_dir.join("local_settings.json"),
        ));
        let sink: Arc<dyn EventSink> = Arc::new(RecordingSink {
            inner: deps.sink.clone(),
            standing: standing.clone(),
            local: local.clone(),
            time: deps.time.clone(),
        });
        let registry = Arc::new(Registry::open(config.data_dir.join("printers.json"))?);
        let cache_dir = config
            .job_cache_dir
            .clone()
            .unwrap_or_else(|| config.data_dir.join("job_cache"));
        let keep_awake = Arc::new(KeepAwake::new(deps.power.clone()));
        let env = Arc::new(Env {
            sink,
            registry: registry.clone(),
            keep_awake,
            config: Arc::new(RwLock::new(None)),
            sleep: Arc::new(SleepWatch::default()),
        });
        let inner = Arc::new(Inner {
            identity_store: deps.identity,
            identity: Mutex::new(None),
            codes: deps.access_codes,
            time: deps.time,
            drivers: deps.drivers,
            gate: Mutex::new(Gate::new(store, store_start, now)),
            bridge: RwLock::new(None),
            local,
            standing,
            cache: Arc::new(JobCache::new(cache_dir, deps.downloader)),
            env,
            printers: Mutex::new(BTreeMap::new()),
            stops: Mutex::new(BTreeMap::new()),
            caps: Mutex::new(BTreeMap::new()),
            pending_adds: Mutex::new(BTreeSet::new()),
            update: Mutex::new(None),
            cloud_connected: AtomicBool::new(false),
            changes: ConnectionChanges::open(config.data_dir.join("connection_changes.json")),
            #[cfg(test)]
            scan_hook: Mutex::new(None),
        });
        let core = BridgeCore { inner };
        core.reload_identity();
        for (id, record) in registry.all() {
            let restore = Restore {
                job: record.job.clone(),
                prepared: record.prepared.clone(),
            };
            if let Err(e) = core.spawn_printer(&id, &record.config, restore) {
                tracing::warn!(printer = %id, error = %e, "cannot start the printer");
            }
        }
        tracing::info!(printers = registry.all().len(), "bridge core started");
        Ok(core)
    }

    /// Run `hook` before each pre-scan (a test holds a scan with it).
    #[cfg(test)]
    pub(crate) fn set_scan_hook(&self, hook: Option<Arc<dyn Fn() + Send + Sync>>) {
        *lock(&self.inner.scan_hook) = hook;
    }

    /// Load the device identity again (after pairing or unpairing).
    pub fn reload_identity(&self) {
        let loaded = match self.inner.identity_store.load() {
            Ok(Some(identity)) => match identity.token_verifier() {
                Ok(keys) => Some((identity.device_id, keys)),
                Err(e) => {
                    tracing::warn!(error = %e, "the pinned token keys are invalid");
                    None
                }
            },
            Ok(None) => None,
            Err(e) => {
                tracing::warn!(error = %e, "cannot load the device identity");
                None
            }
        };
        *lock(&self.inner.identity) = loaded;
    }

    fn identity(&self) -> Option<(DeviceId, TokenVerifier)> {
        if lock(&self.inner.identity).is_none() {
            self.reload_identity();
        }
        lock(&self.inner.identity).clone()
    }

    fn send(&self, printer: Option<PrinterId>, body: BridgeBody) {
        self.inner.env.sink.send(printer, body);
    }

    /// The printer's `printer.local_settings`: the tick and the last
    /// interruption.
    fn local_report(&self, printer: &PrinterId) -> refab_protocol::events::LocalSettings {
        standing::report(&self.inner.local, &self.inner.standing, printer)
    }

    /// Record an interruption on `printer` now (hub time) and report it
    /// when the reported time changed (ADR-0047).
    fn interrupted(&self, printer: &PrinterId) {
        if self
            .inner
            .standing
            .record_interruption(printer, standing::hub_now(&*self.inner.time))
        {
            self.send(
                Some(printer.clone()),
                BridgeBody::PrinterLocalSettings(self.local_report(printer)),
            );
        }
    }

    fn result(&self, printer: Option<PrinterId>, command_id: MessageId, outcome: Outcome) {
        self.send(
            printer,
            BridgeBody::Result(CommandResult {
                command_id,
                outcome,
            }),
        );
    }

    fn view(&self, printer: &PrinterId) -> Option<PrinterView> {
        lock(&self.inner.printers)
            .get(printer)
            .map(|h| lock(&h.view).clone())
    }

    fn sender(&self, printer: &PrinterId) -> Option<mpsc::UnboundedSender<Op>> {
        lock(&self.inner.printers)
            .get(printer)
            .map(|h| h.tx.clone())
    }

    fn spawn_printer(
        &self,
        id: &PrinterId,
        config: &PrinterConfig,
        restore: Restore,
    ) -> Result<(), String> {
        let code = self.inner.codes.get(id).map_err(|e| e.to_string())?;
        let caps = self.user_caps(id);
        let driver = self
            .inner
            .drivers
            .create_with_caps(id, config, code, &caps)?;
        let (tx, rx) = mpsc::unbounded_channel();
        let view = Arc::new(Mutex::new(PrinterView::default()));
        let actor = Actor::new(
            id.clone(),
            config.is_usb(),
            driver,
            rx,
            self.inner.env.clone(),
            view.clone(),
            restore,
        );
        let task = tokio::spawn(actor.run());
        let old = lock(&self.inner.printers).insert(id.clone(), PrinterHandle { tx, view, task });
        if let Some(old) = old {
            old.task.abort();
        }
        Ok(())
    }

    /// The shared handle on `printer`'s caps, current with the last sync.
    fn user_caps(&self, printer: &PrinterId) -> UserCaps {
        let caps = lock(&self.inner.caps)
            .entry(printer.clone())
            .or_default()
            .clone();
        caps.set(temp_caps(self.config_now().as_ref(), printer));
        caps
    }

    /// Stop a printer's task and wait until its driver has disconnected.
    async fn stop_printer(&self, id: &PrinterId) {
        let handle = lock(&self.inner.printers).remove(id);
        if let Some(handle) = handle {
            let (done, wait) = oneshot::channel();
            if handle.tx.send(Op::Shutdown(done)).is_ok() {
                let _ = wait.await;
            }
            let _ = handle.task.await;
        }
    }

    /// Stop every printer task (the bridge is closing).
    pub async fn shutdown(&self) {
        let ids: Vec<PrinterId> = lock(&self.inner.printers).keys().cloned().collect();
        for id in ids {
            self.stop_printer(&id).await;
        }
    }

    // ------------------------------------------------------------ commands

    /// Gate, then execute. The ack is the gate's verdict, or a rejection of
    /// the core's own (`not_allowed`) after an accepted verdict.
    ///
    /// A start's file is scanned before the gate's lock is taken (G-07: a
    /// stop never waits for a scan); the rules, the dedupe record, the stop
    /// check and the hand-over to the printer run under the lock, with
    /// everything read afresh there. If the settings or the prepared file
    /// changed during the scan, it is scanned again; the last attempt goes
    /// to the gate as it is, which refuses a scan that no longer matches.
    ///
    /// `stop_epoch`: for a heat, move, start, resume or raw G-code command,
    /// the printer's count of accepted stops when the command was received
    /// ([`BridgeCore::receipt`]).
    async fn handle_command(&self, command: Command, stop_epoch: Option<u64>) -> Ack {
        let command_id = command.id().clone();
        let kind = command.body().type_name();
        let Some((device_id, keys)) = self.identity() else {
            tracing::warn!(command = %command_id, kind, "not paired: command refused");
            return reject(
                command_id,
                RejectReason::NotAllowed,
                "the bridge is not paired",
            );
        };
        let mut slot = Some(command);
        for attempt in 1..=SCAN_ATTEMPTS {
            let command = slot.as_ref().expect("not yet executed");
            let (target, pre_scan) = self.pre_scan(command);
            let last = attempt == SCAN_ATTEMPTS;
            let step = blocking(|| {
                let mut gate = lock(&self.inner.gate);
                let command = slot.as_ref().expect("not yet executed");
                let printer_id = command.printer_id().cloned();
                let view = printer_id.as_ref().and_then(|p| self.view(p));
                let config = self.config_now();
                if !last && scan_target(command, config.as_ref(), view.as_ref()) != target {
                    return None;
                }
                let local = printer_id
                    .as_ref()
                    .map(|p| self.inner.local.get(p))
                    .unwrap_or_default();
                let job = view.as_ref().and_then(|v| match command.body() {
                    CommandBody::JobStart(_) => v.prepared.as_ref().map(|p| GatePreparedJob {
                        job_id: p.job_id.clone(),
                        gcode_sha256: p.gcode_sha256.clone(),
                    }),
                    CommandBody::JobResume(_) => v.job.as_ref().map(|j| GatePreparedJob {
                        job_id: j.job_id.clone(),
                        gcode_sha256: j.gcode_sha256.clone(),
                    }),
                    _ => None,
                });
                let records = printer_id
                    .as_ref()
                    .map(|p| {
                        self.inner
                            .standing
                            .records(p, standing::hub_now(&*self.inner.time))
                    })
                    .unwrap_or_default();
                let standing_start = match command.body() {
                    CommandBody::JobStart(s) => matches!(
                        s.token.unverified_claims().approval,
                        refab_protocol::token::Approval::Standing { .. }
                    ),
                    _ => false,
                };
                // Read under the lock, so a command that waited past its
                // expiry is `expired` (rule 1).
                let now = self.inner.time.now();
                let ctx = Context {
                    device_id: &device_id,
                    keys: &keys,
                    clock_offset_s: self.inner.time.clock_offset_s(),
                    config: config.as_ref(),
                    printer_state: view.as_ref().map(|v| &v.state),
                    local,
                    standing: records,
                    job: job.as_ref(),
                    job_file: None,
                    pre_scan: pre_scan.as_ref(),
                };
                let verdict = gate.check(command, ctx, now);
                if !verdict.is_accepted() {
                    tracing::info!(command = %command_id, kind, %verdict, "command not accepted");
                    return Some(verdict.to_ack(command_id.clone()));
                }
                let class = ActionClass::of(command.body());
                if let (Some(seen), Some(p)) = (stop_epoch, &printer_id)
                    && self.stop_epoch(p) != seen
                {
                    let detail = "a stop for this printer came after it";
                    tracing::info!(command = %command_id, kind, detail, "command refused by the core");
                    return Some(reject(command_id.clone(), RejectReason::NotAllowed, detail));
                }
                let command = slot.take().expect("not yet executed");
                Some(match self.execute(command, view) {
                    Ok(()) => {
                        tracing::info!(command = %command_id, kind, "command accepted");
                        if class == ActionClass::Stop
                            && let Some(p) = &printer_id
                        {
                            *lock(&self.inner.stops).entry(p.clone()).or_default() += 1;
                        }
                        // A standing start the bridge accepted counts for the
                        // daily limit (the gate verified the token before this).
                        if standing_start && let Some(p) = &printer_id {
                            self.inner
                                .standing
                                .record_standing_start(p, standing::hub_now(&*self.inner.time));
                        }
                        verdict.to_ack(command_id.clone())
                    }
                    Err(detail) => {
                        tracing::info!(command = %command_id, kind, detail, "command refused by the core");
                        reject(command_id.clone(), RejectReason::NotAllowed, detail)
                    }
                })
            });
            if let Some(ack) = step {
                return ack;
            }
            tracing::debug!(command = %command_id, attempt, "settings or file changed during the scan; scanning again");
        }
        unreachable!("the last attempt always decides")
    }

    /// The last `config.sync`, parsed.
    fn config_now(&self) -> Option<SyncedConfig> {
        self.inner
            .env
            .config
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Accepted stop-direction commands for `printer` so far.
    fn stop_epoch(&self, printer: &PrinterId) -> u64 {
        lock(&self.inner.stops).get(printer).copied().unwrap_or(0)
    }

    /// What the core notes when a command is received, before it waits for
    /// anything: for a heat, move, start, resume or raw G-code command, the
    /// printer's stop count, so a stop that overtakes it wins (G-07).
    fn receipt(&self, command: &Command) -> Option<u64> {
        let class = ActionClass::of(command.body());
        if !class.is_physical() {
            return None;
        }
        command.printer_id().map(|p| self.stop_epoch(p))
    }

    /// Scan a start's file for the settings and file as they are now, with
    /// no lock held. `None` for anything else, or when the file cannot be
    /// opened (the gate then refuses the start).
    fn pre_scan(&self, command: &Command) -> (Option<ScanTarget>, Option<PreScan>) {
        if !matches!(command.body(), CommandBody::JobStart(_)) {
            return (None, None);
        }
        let config = self.config_now();
        let view = command.printer_id().and_then(|p| self.view(p));
        let Some(target) = scan_target(command, config.as_ref(), view.as_ref()) else {
            return (None, None);
        };
        #[cfg(test)]
        let hook = lock(&self.inner.scan_hook).clone();
        // The cached file is content-addressed and never changes.
        let pre = blocking(|| {
            #[cfg(test)]
            if let Some(hook) = hook {
                hook();
            }
            let mut file = fs::File::open(&target.path).ok()?;
            Some(PreScan {
                result: refab_gate::scan_file(&mut file, &target.sha, &target.policy),
                gcode_sha256: target.sha.clone(),
                policy: target.policy.clone(),
            })
        });
        (Some(target), pre)
    }

    /// Run a command the gate accepted. `Err` is a `not_allowed` rejection.
    fn execute(&self, command: Command, view: Option<PrinterView>) -> Result<(), String> {
        let command_id = command.id().clone();
        let printer_id = command.printer_id().cloned();
        let body = command.into_body();
        // Device-scoped commands first.
        match body {
            CommandBody::ConfigSync(sync) => {
                self.apply_sync(command_id, sync);
                return Ok(());
            }
            CommandBody::DiscoveryScan(_) => {
                self.scan(command_id);
                return Ok(());
            }
            CommandBody::DiscoveryProbe(probe) => {
                self.probe(command_id, probe);
                return Ok(());
            }
            CommandBody::BridgeUpdateAvailable(update) => {
                tracing::info!(version = %update.version, "update available; applied only when no printer is printing");
                *lock(&self.inner.update) = Some(update);
                self.result(None, command_id, Outcome::Ok);
                return Ok(());
            }
            _ => {}
        }
        let printer = printer_id.ok_or("the command names no printer")?;
        if let CommandBody::PrinterAdd(add) = body {
            return self.add_printer(command_id, printer, add, view.as_ref());
        }
        let view = view.ok_or("unknown printer")?;
        let tx = self.sender(&printer).ok_or("unknown printer")?;
        // A network printer refused at its address (another printer there,
        // an address no longer allowed, a refused key) is never driven:
        // only stopping, and changing or removing it, go through.
        if let refab_protocol::events::PrinterState::Error { code, .. } = &view.state
            && network::is_connection_refusal(code)
            && refab_gate::ActionClass::of(&body) != refab_gate::ActionClass::Stop
            && !matches!(
                body,
                CommandBody::PrinterUpdate(_) | CommandBody::PrinterRemove(_)
            )
        {
            return Err(format!("the printer is not driven: {code}"));
        }
        let running = view.job.as_ref().map(|j| &j.job_id);
        // Interruptions the bridge records itself (ADR-0047): an emergency
        // stop (from the server or the tray), a cancel of a print that had
        // started, a change of the printer's connection.
        match &body {
            CommandBody::PrinterEmergencyStop(_) => self.interrupted(&printer),
            CommandBody::JobCancel(r) if running == Some(&r.job_id) => self.interrupted(&printer),
            CommandBody::PrinterUpdate(u) if u.connection.is_some() && view.job.is_none() => {
                self.interrupted(&printer)
            }
            _ => {}
        }
        let action = match body {
            CommandBody::PrinterUpdate(update) => {
                return self.update_printer(command_id, printer, update, &view);
            }
            CommandBody::PrinterRemove(_) => {
                return self.remove_printer(command_id, printer, &view);
            }
            CommandBody::JobPrepare(prepare) => {
                self.prepare(command_id, printer, prepare, tx);
                return Ok(());
            }
            // The prepared job the gate checked (view taken before the gate).
            CommandBody::JobStart(start) => Action::Start(
                view.prepared
                    .clone()
                    .filter(|p| p.job_id == start.job_id)
                    .ok_or("the job is not prepared on this printer")?,
            ),
            CommandBody::JobPause(r) | CommandBody::JobCancel(r) if running != Some(&r.job_id) => {
                return Err("the job is not the one running on this printer".into());
            }
            CommandBody::JobResume(r) if running != Some(&r.job_id) => {
                return Err("the job is not the one running on this printer".into());
            }
            CommandBody::JobPause(_) => Action::Pause,
            CommandBody::JobCancel(_) => Action::Cancel,
            CommandBody::JobResume(_) => Action::Resume,
            CommandBody::PrinterEmergencyStop(_) => Action::EmergencyStop,
            CommandBody::PrinterSetTemperature(t) => {
                let heater = match t.heater {
                    Heater::Nozzle => DriverHeater::Nozzle(t.index),
                    Heater::Bed => DriverHeater::Bed,
                    Heater::Chamber => DriverHeater::Chamber,
                };
                Action::SetTemperature(heater, t.target_c as f32)
            }
            CommandBody::PrinterHome(home) => Action::Home(Axes {
                x: home.axes.contains(&Axis::X),
                y: home.axes.contains(&Axis::Y),
                z: home.axes.contains(&Axis::Z),
            }),
            CommandBody::PrinterMove(mv) => Action::Move(RelativeMove {
                x_mm: mv.x_mm.unwrap_or(0.0) as f32,
                y_mm: mv.y_mm.unwrap_or(0.0) as f32,
                z_mm: mv.z_mm.unwrap_or(0.0) as f32,
                feedrate_mm_min: mv
                    .feedrate_mm_min
                    .map_or(DEFAULT_FEEDRATE_MM_MIN, |f| f as f32),
            }),
            CommandBody::PrinterGcode(raw) => Action::Gcode(raw.line.as_str().to_owned()),
            CommandBody::PrinterQuery(q) => Action::Query(q.query),
            CommandBody::CameraRequestSnapshot(_) | CommandBody::CameraStreamStart(_) => {
                self.result(
                    Some(printer),
                    command_id,
                    Outcome::Error {
                        code: "unsupported".into(),
                        message: "this bridge has no camera support yet".into(),
                    },
                );
                return Ok(());
            }
            CommandBody::PrinterAdd(_)
            | CommandBody::ConfigSync(_)
            | CommandBody::DiscoveryScan(_)
            | CommandBody::DiscoveryProbe(_)
            | CommandBody::BridgeUpdateAvailable(_) => unreachable!("handled above"),
        };
        tx.send(Op::Exec { command_id, action })
            .map_err(|_| "the printer task has stopped".to_owned())
    }

    fn apply_sync(&self, command_id: MessageId, sync: ConfigSync) {
        // `config.sync` never carries a bridge-local field (the protocol
        // strips them), and nothing here reads one: the local opt-in lives
        // only in the local settings store.
        if carries_local_fields(&sync.bridge)
            || sync
                .printers
                .iter()
                .any(|p| carries_local_fields(&p.settings))
        {
            tracing::warn!("config.sync carried a bridge-local field; ignored");
        }
        let synced = SyncedConfig::from_sync(&sync);
        {
            let mut config = self
                .inner
                .env
                .config
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(current) = config.as_ref()
                && current.config_version() > synced.config_version()
            {
                drop(config);
                self.result(
                    None,
                    command_id,
                    Outcome::Error {
                        code: "stale".into(),
                        message: "an older config_version than the one applied".into(),
                    },
                );
                return;
            }
            *config = Some(synced);
        }
        // Drivers that check the person's caps themselves see the new ones.
        let config = self.config_now();
        for (printer, caps) in lock(&self.inner.caps).iter() {
            caps.set(temp_caps(config.as_ref(), printer));
        }
        // The sync is the whole set of printers: forget the others.
        if let Some(config) = &config {
            self.forget_absent(config);
        }
        match from_settings::<ResolvedBridge>(&sync.bridge) {
            Ok(bridge) => {
                self.inner.env.keep_awake.set_mode(bridge.keep_awake);
                self.inner
                    .cache
                    .set_max_size_gb(bridge.job_cache.max_size_gb);
                *self.inner.bridge.write().unwrap_or_else(|e| e.into_inner()) = Some(bridge);
            }
            Err(_) => {
                tracing::warn!(
                    "the bridge settings in config.sync are invalid; keeping the previous ones"
                );
            }
        }
        tracing::info!(version = sync.config_version, "config.sync applied");
        self.result(None, command_id, Outcome::Ok);
    }

    fn add_printer(
        &self,
        command_id: MessageId,
        printer: PrinterId,
        add: PrinterAdd,
        view: Option<&PrinterView>,
    ) -> Result<(), String> {
        if !self.inner.drivers.supports(&add.driver) {
            return Err(format!("this bridge has no driver {}", add.driver.as_str()));
        }
        if view.is_some_and(|v| v.job.is_some()) {
            return Err("the printer has a job; it cannot be replaced now".into());
        }
        lock(&self.inner.pending_adds).insert(printer.clone());
        if matches!(add.connection, Connection::Network { .. }) {
            // Checked against the printer before anything is kept.
            self.add_network(command_id, printer, add);
            return Ok(());
        }
        let config = PrinterConfig {
            name: add.name,
            driver: add.driver,
            connection: add.connection,
            discovery_key: add.discovery_key,
        };
        // The access code is relayed once: store it encrypted, never log it.
        let stored = match &add.access_code {
            Some(code) => self
                .inner
                .codes
                .set(&printer, code)
                .map_err(|e| e.to_string()),
            None => Ok(()),
        };
        self.replace_printer(command_id, printer, config, stored);
        Ok(())
    }

    fn update_printer(
        &self,
        command_id: MessageId,
        printer: PrinterId,
        update: PrinterUpdate,
        view: &PrinterView,
    ) -> Result<(), String> {
        if view.job.is_some() {
            return Err("the printer has a job; it cannot be changed now".into());
        }
        let mut config = self
            .inner
            .env
            .registry
            .get(&printer)
            .ok_or("unknown printer")?
            .config;
        let network = matches!(config.connection, Connection::Network { .. })
            || matches!(update.connection, Some(Connection::Network { .. }));
        if update.access_code.is_some() || (network && update.connection.is_some()) {
            self.update_network(command_id, printer, update, config);
            return Ok(());
        }
        if let Some(name) = update.name {
            config.name = name;
        }
        if let Some(connection) = update.connection {
            config.connection = connection;
        }
        self.replace_printer(command_id, printer, config, Ok(()));
        Ok(())
    }

    /// Save `config` and restart the printer's task with a new driver; the
    /// `result` follows once it runs.
    fn replace_printer(
        &self,
        command_id: MessageId,
        printer: PrinterId,
        config: PrinterConfig,
        stored: Result<(), String>,
    ) {
        let core = self.clone();
        tokio::spawn(async move {
            let outcome = async {
                stored?;
                core.reinstall(&printer, &config).await
            }
            .await;
            let outcome = match outcome {
                Ok(()) => Outcome::Ok,
                Err(message) => Outcome::Error {
                    code: "printer_config".into(),
                    message,
                },
            };
            core.result(Some(printer), command_id, outcome);
        });
    }

    /// Save `config` and restart the printer's task with a new driver.
    async fn reinstall(&self, printer: &PrinterId, config: &PrinterConfig) -> Result<(), String> {
        self.stop_printer(printer).await;
        self.inner
            .env
            .registry
            .update(printer, |_| {
                Some(PrinterRecord {
                    config: config.clone(),
                    job: None,
                    prepared: None,
                })
            })
            .map_err(|e| e.to_string())?;
        self.spawn_printer(
            printer,
            config,
            Restore {
                job: None,
                prepared: None,
            },
        )?;
        self.send(
            Some(printer.clone()),
            BridgeBody::PrinterLocalSettings(self.local_report(printer)),
        );
        Ok(())
    }

    fn remove_printer(
        &self,
        command_id: MessageId,
        printer: PrinterId,
        view: &PrinterView,
    ) -> Result<(), String> {
        if view.job.is_some() {
            return Err("the printer has a job; cancel it first".into());
        }
        lock(&self.inner.pending_adds).remove(&printer);
        let core = self.clone();
        let files: Vec<PathBuf> = view.prepared.iter().map(|p| p.path.clone()).collect();
        tokio::spawn(async move {
            core.stop_printer(&printer).await;
            let errors = core.drop_printer(&printer, &files);
            let outcome = if errors.is_empty() {
                Outcome::Ok
            } else {
                Outcome::Error {
                    code: "printer_config".into(),
                    message: errors.join("; "),
                }
            };
            core.result(Some(printer), command_id, outcome);
        });
        Ok(())
    }

    /// Everything the bridge keeps about a printer whose task has stopped:
    /// registry entry, stored access code (DPAPI), local settings,
    /// interruption record, connection changes, caps and its cached `files`.
    /// Returns what could not be removed.
    fn drop_printer(&self, printer: &PrinterId, files: &[PathBuf]) -> Vec<String> {
        let mut errors = Vec::new();
        if let Err(e) = self.inner.env.registry.update(printer, |_| None) {
            errors.push(e.to_string());
        }
        if let Err(e) = self.inner.codes.remove(printer) {
            errors.push(e.to_string());
        }
        if let Err(e) = self.inner.local.remove(printer) {
            errors.push(e.to_string());
        }
        self.inner.standing.remove(printer);
        self.inner.changes.forget(printer);
        lock(&self.inner.caps).remove(printer);
        for path in files {
            self.inner.cache.remove(path);
        }
        errors
    }

    /// Forget every printer the bridge has that `config` does not name
    /// (bridge-hub protocol, "Delivery rules", G-07): its task is stopped
    /// (a job on it cancelled and its heaters turned off first), then
    /// everything kept about it is dropped as for `printer.remove`.
    fn forget_absent(&self, config: &SyncedConfig) {
        let named: BTreeSet<&PrinterId> = config.printer_ids().collect();
        let mut absent: BTreeSet<PrinterId> = self.inner.env.registry.all().into_keys().collect();
        absent.extend(lock(&self.inner.printers).keys().cloned());
        absent.retain(|id| !named.contains(id));
        {
            // A printer this sync names is no longer pending; one still
            // pending was added after the server built this sync.
            let mut pending = lock(&self.inner.pending_adds);
            pending.retain(|id| !named.contains(id));
            absent.retain(|id| {
                let keep = pending.contains(id);
                if keep {
                    tracing::info!(printer = %id, "printer not in config.sync but just added: kept until a sync names it");
                }
                !keep
            });
        }
        for printer in absent {
            tracing::info!(printer = %printer, "printer not in config.sync: forgetting it");
            let files: Vec<PathBuf> = self
                .view(&printer)
                .map(|v| {
                    let mut files: Vec<PathBuf> =
                        v.prepared.iter().map(|p| p.path.clone()).collect();
                    files.extend(
                        v.job
                            .iter()
                            .map(|j| self.inner.cache.path_for(&j.job_id, &j.gcode_sha256)),
                    );
                    files
                })
                .unwrap_or_default();
            // No longer driven from here on: commands for it find no task.
            let handle = lock(&self.inner.printers).remove(&printer);
            let core = self.clone();
            tokio::spawn(async move {
                if let Some(handle) = handle {
                    let (done, wait) = oneshot::channel();
                    if handle.tx.send(Op::Forget(done)).is_ok() {
                        let _ = wait.await;
                    }
                    let _ = handle.task.await;
                }
                let errors = core.drop_printer(&printer, &files);
                if !errors.is_empty() {
                    tracing::warn!(printer = %printer, errors = %errors.join("; "), "forgetting the printer was incomplete");
                }
            });
        }
    }

    /// Download into the cache (hash-checked), then let the printer task
    /// have the driver check the file; the `result` comes from there.
    fn prepare(
        &self,
        command_id: MessageId,
        printer: PrinterId,
        prepare: JobPrepare,
        tx: mpsc::UnboundedSender<Op>,
    ) {
        let core = self.clone();
        tokio::spawn(async move {
            let in_use = core.files_in_use();
            let fetched = core
                .inner
                .cache
                .fetch(
                    &prepare.job_id,
                    &prepare.gcode_url,
                    &prepare.gcode_sha256,
                    prepare.size_bytes,
                    &in_use,
                )
                .await;
            let op = match fetched {
                Ok(path) => Op::Prepared {
                    command_id: command_id.clone(),
                    job: PreparedInfo {
                        job_id: prepare.job_id,
                        gcode_sha256: prepare.gcode_sha256,
                        path,
                    },
                },
                Err(e) => Op::PrepareFailed {
                    command_id: command_id.clone(),
                    code: e.code(),
                    message: e.to_string(),
                },
            };
            if tx.send(op).is_err() {
                core.result(
                    Some(printer),
                    command_id,
                    Outcome::Error {
                        code: "printer_removed".into(),
                        message: "the printer was removed".into(),
                    },
                );
            }
        });
    }

    /// Cached files a printer still needs.
    fn files_in_use(&self) -> Vec<PathBuf> {
        let printers = lock(&self.inner.printers);
        let mut paths = Vec::new();
        for handle in printers.values() {
            let view = lock(&handle.view);
            if let Some(p) = &view.prepared {
                paths.push(p.path.clone());
            }
            if let Some(j) = &view.job {
                paths.push(self.inner.cache.path_for(&j.job_id, &j.gcode_sha256));
            }
        }
        paths
    }

    // ------------------------------------------------------------ state

    /// The full state of every printer (`state.snapshot`), with each
    /// printer's local settings, read-only.
    pub fn snapshot_now(&self) -> StateSnapshot {
        let printers = lock(&self.inner.printers);
        StateSnapshot {
            printers: printers
                .iter()
                .map(|(id, handle)| {
                    let view = lock(&handle.view);
                    PrinterSnapshot {
                        printer_id: id.clone(),
                        state: view.state.clone(),
                        local_settings: self.local_report(id),
                        job_id: view.job.as_ref().map(|j| j.job_id.clone()),
                        telemetry: view.telemetry.clone(),
                    }
                })
                .collect(),
        }
    }

    /// Send `printer.capabilities` again for every printer that has
    /// reported some (after each `state.snapshot`).
    pub fn send_capabilities(&self) {
        let reports: Vec<(PrinterId, CapabilitiesReport)> = lock(&self.inner.printers)
            .iter()
            .filter_map(|(id, handle)| {
                let view = lock(&handle.view);
                view.capabilities_report.clone().map(|r| (id.clone(), r))
            })
            .collect();
        for (id, report) in reports {
            self.send(Some(id), BridgeBody::PrinterCapabilities(Box::new(report)));
        }
    }

    /// The printers the bridge knows.
    pub fn printer_ids(&self) -> Vec<PrinterId> {
        lock(&self.inner.printers).keys().cloned().collect()
    }

    // ------------------------------------------------------------ cloud

    /// The cloud link connected (`true`) or dropped (`false`). On a drop, a
    /// printing printer keeps printing (`on_server_disconnect: continue`, the
    /// default) or is paused (`pause`), as the last `config.sync` says.
    pub fn set_cloud_connected(&self, connected: bool) {
        let was = self.inner.cloud_connected.swap(connected, Ordering::SeqCst);
        if !connected {
            // The next connection's sync forgets any add the server did not keep.
            lock(&self.inner.pending_adds).clear();
        }
        if was && !connected {
            let mode = self
                .inner
                .bridge
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .map_or(OnServerDisconnect::Continue, |b| b.on_server_disconnect);
            tracing::info!(?mode, "cloud connection lost");
            if mode == OnServerDisconnect::Pause {
                for handle in lock(&self.inner.printers).values() {
                    let _ = handle.tx.send(Op::CloudPause);
                }
            }
        }
    }

    /// Follow the link's status: [`BridgeCore::set_cloud_connected`] on
    /// every change between connected and not.
    pub fn watch_link(&self, mut status: watch::Receiver<LinkStatus>) -> JoinHandle<()> {
        let core = self.clone();
        tokio::spawn(async move {
            loop {
                let connected = *status.borrow_and_update() == LinkStatus::Connected;
                core.set_cloud_connected(connected);
                if status.changed().await.is_err() {
                    return;
                }
            }
        })
    }

    // ------------------------------------------------------------ tray

    /// A person's Reconnect from the tray (`desktop-app.md`): the printer's
    /// task drops its connection and connects again at once, whatever its
    /// state (`printer-driver-interface.md`, "Reconnecting (the bridge
    /// core)"). Refused while a job is printing on it.
    pub async fn reconnect_printer(&self, printer: &PrinterId) -> Result<(), TrayError> {
        let tx = self.sender(printer).ok_or(TrayError::UnknownPrinter)?;
        let (reply, answer) = oneshot::channel();
        tx.send(Op::Reconnect(reply))
            .map_err(|_| TrayError::UnknownPrinter)?;
        match answer.await {
            Ok(true) => Ok(()),
            Ok(false) => Err(TrayError::PrinterActive),
            Err(_) => Err(TrayError::UnknownPrinter),
        }
    }

    /// Tick or untick "Allow auto-approve" for `printer`. Only the tray UI
    /// on this PC calls this (M1-06): it is the only writer of the local
    /// opt-in (ADR-0023). Reported to the cloud read-only.
    pub fn set_allow_auto_approve(&self, printer: &PrinterId, on: bool) -> Result<(), TrayError> {
        if !lock(&self.inner.printers).contains_key(printer) {
            return Err(TrayError::UnknownPrinter);
        }
        self.inner
            .local
            .set_allow_auto_approve(&SettingsActor::LocalTray, printer, on)
            .map_err(TrayError::LocalSettings)?;
        tracing::info!(printer = %printer, on, "allow auto-approve set in the tray");
        self.send(
            Some(printer.clone()),
            BridgeBody::PrinterLocalSettings(self.local_report(printer)),
        );
        Ok(())
    }

    /// The local opt-in of `printer`, for the tray.
    pub fn allow_auto_approve(&self, printer: &PrinterId) -> bool {
        self.inner.local.get(printer).allow_auto_approve
    }

    /// Store an access code (a network printer's API key) typed into the
    /// tray. Straight to the secret store, never through the server. A
    /// printer without a job gets a new driver with it now; otherwise it
    /// takes effect when the driver is next created.
    pub fn set_access_code(&self, printer: &PrinterId, code: &Secret) -> Result<(), TrayError> {
        self.inner
            .codes
            .set(printer, code)
            .map_err(|e| TrayError::Secret(e.to_string()))?;
        let idle = self.view(printer).is_some_and(|v| v.job.is_none());
        if let Some(record) = self.inner.env.registry.get(printer).filter(|_| idle) {
            let core = self.clone();
            let printer = printer.clone();
            tokio::spawn(async move {
                if let Err(e) = core.reinstall(&printer, &record.config).await {
                    tracing::warn!(printer = %printer, error = %e, "cannot rebuild the driver with the new key");
                }
            });
        }
        Ok(())
    }

    /// The addresses of Refab's own server listeners (the local-network
    /// listener the tray set), which are never a printer (ADR-0045). The
    /// tray calls this whenever it changes the listener.
    pub fn set_server_listeners(&self, addrs: Vec<SocketAddr>) {
        network::set_server_listeners(addrs);
    }

    /// When the printer's connection last changed (`printer.update`), for
    /// the bridge's interruption record (M2-06).
    pub fn last_connection_change(&self, printer: &PrinterId) -> Option<refab_protocol::Timestamp> {
        self.inner.changes.last(printer)
    }

    /// A PC power change. A USB printer lost while the PC sleeps (or just
    /// after it wakes) is reported `interrupted`.
    pub fn power_event(&self, event: PowerEvent) {
        match event {
            PowerEvent::Suspend => self.inner.env.sleep.suspend(),
            PowerEvent::Resume => self.inner.env.sleep.resume(),
        }
    }

    /// Whether the PC is being kept awake.
    pub fn keeping_awake(&self) -> bool {
        self.inner.env.keep_awake.is_awake()
    }

    /// The update the cloud announced, if any.
    pub fn pending_update(&self) -> Option<UpdateAvailable> {
        lock(&self.inner.update).clone()
    }

    /// The update the updater may apply now: `None` while any printer has a
    /// job (printing, paused or held), is preparing or finishing. An update
    /// is never applied mid-print.
    pub fn update_ready(&self) -> Option<UpdateAvailable> {
        let busy = lock(&self.inner.printers).values().any(|h| {
            let view = lock(&h.view);
            view.job.is_some()
                || matches!(
                    view.state,
                    refab_protocol::events::PrinterState::Printing
                        | refab_protocol::events::PrinterState::Paused { .. }
                        | refab_protocol::events::PrinterState::Preparing
                        | refab_protocol::events::PrinterState::Finishing
                )
        });
        if busy { None } else { self.pending_update() }
    }
}

impl CommandHandler for BridgeCore {
    fn handle(&self, command: Command) -> impl std::future::Future<Output = Ack> + Send + 'static {
        // Noted now, at receipt, before the command waits for anything.
        let stop_epoch = self.receipt(&command);
        let core = self.clone();
        async move { core.handle_command(command, stop_epoch).await }
    }
}

impl SnapshotProvider for BridgeCore {
    fn snapshot(&self) -> impl std::future::Future<Output = StateSnapshot> + Send {
        let snapshot = self.snapshot_now();
        // Queued now, so they follow the snapshot: what each printer last
        // reported about itself (ADR-0033; bridge-hub protocol, "Delivery
        // rules").
        self.send_capabilities();
        async move { snapshot }
    }
}
