//! The Windows app's updater (W-05; `releases.md`, "Updates"): signed
//! updates, never mid-print. The signatures are the release tools' own
//! fixtures, made by `tauri signer` (`tools/release/tests/fixtures`).

mod support;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use refab_bridge::supervisor::ServerState;
use refab_bridge::updater::machine::busy_reason;
use refab_bridge::updater::settings::{UpdaterSettings, UpdaterSettingsStore};
use refab_bridge::updater::{
    BoxFut, HostMachine, Machine, Release, Source, UpdateKey, UpdateState, UpdateTiming, Updater,
    UpdaterConfig,
};
use refab_bridge::{Host, HostConfig, host::NoNotifier};
use refab_bridge_core::protocol::PrinterId;
use refab_bridge_core::protocol::events::{
    Heater, LocalSettings, PrinterSnapshot, PrinterState, StateSnapshot, Telemetry, TempReading,
};
use support::*;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../tools/release/tests/fixtures")
}

fn fixture(name: &str) -> Vec<u8> {
    let path = fixtures().join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn text(name: &str) -> String {
    String::from_utf8(fixture(name)).unwrap()
}

/// The test update key (the one the fixture was signed with).
fn test_key() -> UpdateKey {
    UpdateKey::from_tauri(&text("updater-test.pub"))
        .unwrap()
        .unwrap()
}

/// Another key, which signed nothing here.
fn other_key() -> UpdateKey {
    UpdateKey::from_tauri(&text("other-test.pub"))
        .unwrap()
        .unwrap()
}

fn installer() -> Vec<u8> {
    fixture("Refab_0.1.0_x64-setup.exe")
}

/// 0.1.0, as the release workflow announces it, with the fixture's
/// signature.
fn release(version: &str) -> Release {
    Release {
        version: version.into(),
        notes: "Faster slicing.".into(),
        pub_date: Some("2026-12-01T12:00:00Z".into()),
        url: format!(
            "https://github.com/MHughesDev/refab/releases/download/v{version}/Refab_{version}_x64-setup.exe"
        ),
        signature: text("Refab_0.1.0_x64-setup.exe.sig"),
    }
}

/// What happened, in order: `shut_down`, `install 0.1.0`, …
type Events = Arc<Mutex<Vec<String>>>;

struct FakeSource {
    release: Mutex<Option<Release>>,
    bytes: Mutex<Vec<u8>>,
    checks: AtomicUsize,
    downloads: AtomicUsize,
    events: Events,
    /// Runs on download (before the bytes are handed back).
    on_download: Mutex<Option<Box<dyn Fn() + Send>>>,
    /// Runs on install, before it is recorded.
    on_install: Mutex<Option<Box<dyn Fn() + Send>>>,
}

impl FakeSource {
    fn new(release: Option<Release>, events: &Events) -> Arc<FakeSource> {
        Arc::new(FakeSource {
            release: Mutex::new(release),
            bytes: Mutex::new(installer()),
            checks: AtomicUsize::new(0),
            downloads: AtomicUsize::new(0),
            events: events.clone(),
            on_download: Mutex::new(None),
            on_install: Mutex::new(None),
        })
    }

    fn installs(&self) -> usize {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.starts_with("install"))
            .count()
    }
}

impl Source for FakeSource {
    fn latest(&self) -> BoxFut<'_, Result<Option<Release>, String>> {
        self.checks.fetch_add(1, Ordering::SeqCst);
        let r = self.release.lock().unwrap().clone();
        Box::pin(async move { Ok(r) })
    }

    fn download<'a>(&'a self, _release: &'a Release) -> BoxFut<'a, Result<Vec<u8>, String>> {
        self.downloads.fetch_add(1, Ordering::SeqCst);
        if let Some(f) = self.on_download.lock().unwrap().as_ref() {
            f();
        }
        let bytes = self.bytes.lock().unwrap().clone();
        Box::pin(async move { Ok(bytes) })
    }

    fn install(&self, release: &Release, installer: Vec<u8>) -> Result<(), String> {
        if let Some(f) = self.on_install.lock().unwrap().as_ref() {
            f();
        }
        assert_eq!(installer, *self.bytes.lock().unwrap());
        self.events
            .lock()
            .unwrap()
            .push(format!("install {}", release.version));
        Ok(())
    }
}

struct FakeMachine {
    busy: Mutex<Result<Option<String>, String>>,
    events: Events,
}

impl FakeMachine {
    fn new(busy: Option<&str>, events: &Events) -> Arc<FakeMachine> {
        Arc::new(FakeMachine {
            busy: Mutex::new(Ok(busy.map(str::to_owned))),
            events: events.clone(),
        })
    }

    fn set_busy(&self, busy: Option<&str>) {
        *self.busy.lock().unwrap() = Ok(busy.map(str::to_owned));
    }

    fn shutdowns(&self) -> usize {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| *e == "shut_down")
            .count()
    }
}

impl Machine for FakeMachine {
    fn busy(&self) -> BoxFut<'_, Result<Option<String>, String>> {
        let b = self.busy.lock().unwrap().clone();
        Box::pin(async move { b })
    }

    fn shut_down(&self) -> BoxFut<'_, ()> {
        self.events.lock().unwrap().push("shut_down".into());
        Box::pin(async {})
    }
}

fn fast_timing() -> UpdateTiming {
    UpdateTiming {
        first_check: Duration::from_millis(30),
        every: Duration::from_millis(30),
        idle_poll: Duration::from_millis(20),
    }
}

fn updater(
    key: Option<UpdateKey>,
    source: Arc<dyn Source>,
    machine: Arc<dyn Machine>,
    daily: bool,
) -> Updater {
    Updater::new(
        UpdaterConfig {
            // Older than the fixture's 0.1.0.
            current_version: "0.0.9".into(),
            key,
            timing: fast_timing(),
        },
        source,
        machine,
        UpdaterSettingsStore::in_memory(UpdaterSettings { check_daily: daily }),
    )
}

async fn eventually(what: &str, check: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !check() {
        assert!(tokio::time::Instant::now() < deadline, "never: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn could_not_check(state: &UpdateState) -> String {
    match state {
        UpdateState::CouldNotCheck { message } => message.clone(),
        other => panic!("expected `could not check`, got {other:?}"),
    }
}

// --- Signed ------------------------------------------------------------------

#[tokio::test]
async fn bad_signature_manifest_ignored() {
    // The fixture verifies with its own key: offered.
    let events = Events::default();
    let source = FakeSource::new(Some(release("0.1.0")), &events);
    let machine = FakeMachine::new(None, &events);
    let u = updater(Some(test_key()), source.clone(), machine.clone(), true);
    assert!(matches!(
        u.check_now().await.state,
        UpdateState::Available { .. }
    ));

    // 1. Signed with another key: ignored, never offered, nothing fetched.
    let events = Events::default();
    let source = FakeSource::new(Some(release("0.1.0")), &events);
    let u = updater(
        Some(other_key()),
        source.clone(),
        FakeMachine::new(None, &events),
        true,
    );
    let status = u.check_now().await;
    assert!(could_not_check(&status.state).contains("not signed with Refab's update key"));
    assert!(status.last_checked_ms.is_some());
    assert_eq!(u.install().await.unwrap_err().code, "no_update");
    assert_eq!(u.install_when_idle().await.unwrap_err().code, "no_update");
    assert_eq!(source.downloads.load(Ordering::SeqCst), 0);
    assert!(events.lock().unwrap().is_empty());

    // 2. Not a signature at all, and an empty one.
    for bad in ["bm90IGEgc2lnbmF0dXJl", "", "%%%"] {
        let mut r = release("0.1.0");
        r.signature = bad.into();
        let source = FakeSource::new(Some(r), &events);
        let u = updater(
            Some(test_key()),
            source,
            FakeMachine::new(None, &events),
            true,
        );
        could_not_check(&u.check_now().await.state);
    }

    // 3. A newer version number on an older signed installer (the manifest
    //    is not signed; the signature's trusted comment names 0.1.0).
    let source = FakeSource::new(Some(release("0.2.0")), &events);
    let u = updater(
        Some(test_key()),
        source.clone(),
        FakeMachine::new(None, &events),
        true,
    );
    let message = could_not_check(&u.check_now().await.state);
    assert!(
        message.contains("signed for version 0.1.0, not 0.2.0"),
        "{message}"
    );

    // 4. A good manifest, but the bytes downloaded are not the ones signed:
    //    never run, nothing stopped, no longer offered.
    let events = Events::default();
    let source = FakeSource::new(Some(release("0.1.0")), &events);
    let machine = FakeMachine::new(None, &events);
    let u = updater(Some(test_key()), source.clone(), machine.clone(), true);
    assert!(matches!(
        u.check_now().await.state,
        UpdateState::Available { .. }
    ));
    let mut tampered = installer();
    tampered[0] ^= 1;
    *source.bytes.lock().unwrap() = tampered;
    let refused = u.install().await.unwrap_err();
    assert_eq!(refused.code, "bad_signature");
    assert_eq!(source.downloads.load(Ordering::SeqCst), 1);
    assert_eq!(source.installs(), 0);
    assert_eq!(machine.shutdowns(), 0);
    could_not_check(&u.status().state);
    assert_eq!(u.install().await.unwrap_err().code, "no_update");

    // 5. No key in this build (the placeholder): nothing is ever checked.
    let source = FakeSource::new(Some(release("0.1.0")), &events);
    let u = updater(None, source.clone(), FakeMachine::new(None, &events), true);
    assert_eq!(u.check_now().await.state, UpdateState::NotSetUp);
    assert!(u.spawn_schedule().is_none());
    assert_eq!(source.checks.load(Ordering::SeqCst), 0);

    // 6. No downgrade: an older or equal signed version is not offered.
    let source = FakeSource::new(Some(release("0.1.0")), &events);
    let u = Updater::new(
        UpdaterConfig {
            current_version: "0.1.0".into(),
            key: Some(test_key()),
            timing: fast_timing(),
        },
        source,
        FakeMachine::new(None, &events),
        UpdaterSettingsStore::in_memory(UpdaterSettings::default()),
    );
    assert_eq!(u.check_now().await.state, UpdateState::UpToDate);
}

// --- Never mid-print -----------------------------------------------------------

fn printer(id: &str, state: PrinterState, target: Option<f64>) -> PrinterSnapshot {
    PrinterSnapshot {
        printer_id: PrinterId::parse(id).unwrap(),
        state,
        local_settings: LocalSettings::default(),
        job_id: None,
        telemetry: Some(Telemetry {
            temps: vec![TempReading {
                heater: Heater::Bed,
                index: 0,
                actual_c: 24.0,
                target_c: target,
            }],
            progress_pct: None,
            layer: None,
            eta_s: None,
            job_id: None,
        }),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn update_refused_while_printer_active() {
    // What counts as active, from the bridge's own state and the server's
    // jobs, in one line naming the printer.
    let ender = "prn_01JD7X8K3M5N6P7Q8R9S0T1V2W";
    let names = |id: &str| (id == ender).then(|| "Ender 3".to_owned());
    let one = |state, target| StateSnapshot {
        printers: vec![printer(ender, state, target)],
    };
    for (state, target) in [
        (PrinterState::Printing, None),
        (PrinterState::Preparing, None),
        (
            PrinterState::Paused {
                reason: refab_bridge_core::protocol::events::PauseReason::Command,
            },
            None,
        ),
        // Idle, but the bed is heating.
        (PrinterState::Idle, Some(60.0)),
    ] {
        assert_eq!(
            busy_reason(&one(state.clone(), target), &names, Some(&[])).as_deref(),
            Some("Ender 3 is in use."),
            "{state:?}"
        );
    }
    assert_eq!(
        busy_reason(&one(PrinterState::Idle, Some(0.0)), &names, Some(&[])),
        None
    );
    let starting =
        [serde_json::json!({"state": "starting", "printer_id": ender, "printer_name": "Ender 3"})];
    assert_eq!(
        busy_reason(&one(PrinterState::Idle, None), &names, Some(&starting)).as_deref(),
        Some("Ender 3 is getting a print ready.")
    );

    // `Install` while a printer is active: refused with the line, nothing
    // downloaded, nothing stopped, still offered.
    let events = Events::default();
    let source = FakeSource::new(Some(release("0.1.0")), &events);
    let machine = FakeMachine::new(Some("Ender 3 is in use."), &events);
    let u = updater(Some(test_key()), source.clone(), machine.clone(), true);
    u.check_now().await;
    let refused = u.install().await.unwrap_err();
    assert_eq!(refused.code, "printer_active");
    assert!(
        refused.message.starts_with("Ender 3 is in use."),
        "{}",
        refused.message
    );
    assert!(refused.message.contains("Install when idle"));
    assert_eq!(source.downloads.load(Ordering::SeqCst), 0);
    assert!(events.lock().unwrap().is_empty());
    assert!(matches!(u.status().state, UpdateState::Available { .. }));

    // A print that starts during the download: refused before anything
    // stops.
    let m = machine.clone();
    machine.set_busy(None);
    *source.on_download.lock().unwrap() =
        Some(Box::new(move || m.set_busy(Some("Ender 3 is in use."))));
    assert_eq!(u.install().await.unwrap_err().code, "printer_active");
    assert_eq!(source.downloads.load(Ordering::SeqCst), 1);
    assert_eq!(machine.shutdowns(), 0);
    assert_eq!(source.installs(), 0);
    assert!(matches!(u.status().state, UpdateState::Available { .. }));

    // When the jobs cannot be read, nothing is installed either.
    *source.on_download.lock().unwrap() = None;
    *machine.busy.lock().unwrap() = Err("Refab could not read the jobs to check.".into());
    let refused = u.install().await.unwrap_err();
    assert_eq!(refused.code, "printer_active");
    assert!(refused.message.contains("could not read the jobs"));
    assert_eq!(machine.shutdowns(), 0);

    // The host's own answer, against a running server that cannot list
    // jobs (the fake has no `/v1/jobs`): it cannot tell, so it refuses.
    let dir = tempfile::tempdir().unwrap();
    let host = start_host(dir.path()).await;
    let answer = HostMachine::new(host.clone()).busy().await;
    assert!(answer.is_err(), "{answer:?}");
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn install_when_idle_waits_then_runs_once() {
    let events = Events::default();
    let source = FakeSource::new(Some(release("0.1.0")), &events);
    let machine = FakeMachine::new(Some("Ender 3 is in use."), &events);
    let u = updater(Some(test_key()), source.clone(), machine.clone(), true);
    u.check_now().await;

    let status = u.install_when_idle().await.unwrap();
    match &status.state {
        UpdateState::WaitingForIdle { release, reason } => {
            assert_eq!(release.version, "0.1.0");
            assert_eq!(reason.as_deref(), Some("Ender 3 is in use."));
        }
        other => panic!("{other:?}"),
    }
    // Asked twice: still one wait.
    u.install_when_idle().await.unwrap();
    // A check meanwhile changes nothing.
    assert!(matches!(
        u.check_now().await.state,
        UpdateState::WaitingForIdle { .. }
    ));

    // Many looks while the printer is in use: nothing happens.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(source.downloads.load(Ordering::SeqCst), 0);
    assert!(events.lock().unwrap().is_empty());

    // The print ends: installed, once, after the server and bridge stopped.
    machine.set_busy(None);
    eventually("the update installs", || source.installs() == 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        *events.lock().unwrap(),
        vec!["shut_down".to_owned(), "install 0.1.0".to_owned()]
    );
    assert_eq!(source.downloads.load(Ordering::SeqCst), 1);
    assert!(matches!(u.status().state, UpdateState::Installing { .. }));
    // Nothing more can be installed or checked.
    assert_eq!(u.install().await.unwrap_err().code, "update_in_progress");
    let checks = source.checks.load(Ordering::SeqCst);
    u.check_now().await;
    assert_eq!(source.checks.load(Ordering::SeqCst), checks);

    // `Don't wait` goes back to offering it, and nothing runs later.
    let events = Events::default();
    let source = FakeSource::new(Some(release("0.1.0")), &events);
    let machine = FakeMachine::new(Some("Ender 3 is in use."), &events);
    let u = updater(Some(test_key()), source.clone(), machine.clone(), true);
    u.check_now().await;
    u.install_when_idle().await.unwrap();
    assert!(matches!(
        u.cancel_wait().await.state,
        UpdateState::Available { .. }
    ));
    machine.set_busy(None);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(events.lock().unwrap().is_empty());
}

// --- When it checks ---------------------------------------------------------------

#[tokio::test(flavor = "multi_thread")]
async fn no_check_when_daily_check_off() {
    let events = Events::default();
    let source = FakeSource::new(None, &events);
    let u = updater(
        Some(test_key()),
        source.clone(),
        FakeMachine::new(None, &events),
        false,
    );
    let schedule = u.spawn_schedule().expect("a key: the schedule runs");

    // Off: many periods pass, no check.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(source.checks.load(Ordering::SeqCst), 0);
    assert!(!u.status().check_daily);
    assert_eq!(u.status().state, UpdateState::NotChecked);

    // `Check now` still checks.
    assert_eq!(u.check_now().await.state, UpdateState::UpToDate);
    assert_eq!(source.checks.load(Ordering::SeqCst), 1);

    // On: it checks after the first wait, then again each period.
    assert!(u.set_check_daily(true).unwrap().check_daily);
    eventually("checks resume", || {
        source.checks.load(Ordering::SeqCst) >= 3
    })
    .await;

    // Off again: no more.
    u.set_check_daily(false).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let n = source.checks.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(source.checks.load(Ordering::SeqCst), n);
    // A check never downloads or installs.
    assert_eq!(source.downloads.load(Ordering::SeqCst), 0);
    assert!(events.lock().unwrap().is_empty());
    schedule.abort();
}

// --- How it installs ---------------------------------------------------------------

async fn start_host(dir: &Path) -> Host {
    let mut config = HostConfig::for_install(dir, fake_server());
    config.listen_addr = SocketAddr::from(([127, 0, 0, 1], 0));
    config.timing = fast();
    let host = Host::start(config, Arc::new(NoNotifier)).await.unwrap();
    generation(host.supervisor(), 1).await;
    host
}

/// The server's state, the fake server's last log line, whether a server
/// run is up and whether a client to it exists, as the installer finds them.
type AtInstall = (ServerState, Option<String>, bool, bool);

/// The host's shut-down, with the printers idle.
struct IdleHost {
    host: HostMachine,
}

impl Machine for IdleHost {
    fn busy(&self) -> BoxFut<'_, Result<Option<String>, String>> {
        Box::pin(async { Ok(None) })
    }

    fn shut_down(&self) -> BoxFut<'_, ()> {
        self.host.shut_down()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn server_stopped_cleanly_before_install() {
    let dir = tempfile::tempdir().unwrap();
    let host = start_host(dir.path()).await;
    // The run is published just before its status says so: wait for both.
    let mut status = host.supervisor().status();
    tokio::time::timeout(
        WAIT,
        status.wait_for(|s| matches!(s.state, ServerState::Running { .. })),
    )
    .await
    .expect("the server runs")
    .unwrap();

    let events = Events::default();
    let source = FakeSource::new(Some(release("0.1.0")), &events);
    // What the installer would find when it starts.
    let seen: Arc<Mutex<Option<AtInstall>>> = Arc::default();
    {
        let host = host.clone();
        let data = dir.path().to_owned();
        let seen = seen.clone();
        *source.on_install.lock().unwrap() = Some(Box::new(move || {
            *seen.lock().unwrap() = Some((
                host.server_status().state,
                log(&data).last().cloned(),
                host.supervisor().session().is_some(),
                host.client().is_some(),
            ));
        }));
    }
    let machine = Arc::new(IdleHost {
        host: HostMachine::new(host.clone()),
    });
    let u = updater(Some(test_key()), source.clone(), machine, true);
    u.check_now().await;
    u.install().await.unwrap();

    let (state, last, session, client) = seen.lock().unwrap().clone().expect("installed");
    // The server got `shutdown` over the channel and exited by itself (not
    // killed): it logged it as the last thing it did, and supervision
    // stopped. Nothing restarts it.
    assert_eq!(state, ServerState::Stopped);
    assert_eq!(last.as_deref(), Some("shutdown"));
    assert!(!session && !client);
    assert_eq!(starts(dir.path()).len(), 1);
    // The bridge was stopped too: its link is down.
    assert_ne!(host.bridge_status().link, "connected");
    assert_eq!(source.installs(), 1);
}
