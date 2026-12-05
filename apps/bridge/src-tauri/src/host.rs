//! The host: the bridge core, the server supervisor and the link, wired
//! together for the tray (ADR-0019, ADR-0028).
//!
//! - The core runs in this process with the DPAPI stores, the standard
//!   drivers and the link's clock.
//! - The supervisor starts `refab-api`; every time the server is ready the
//!   host makes sure the bridge is paired with it (a code over the channel,
//!   the key set from `ready`) and that the link to its loopback listener
//!   runs.
//! - Planned restarts never happen mid-print: the supervisor asks
//!   [`printing`] on the core's snapshot.

use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use refab_bridge_core::link::cloud::ApiBase;
use refab_bridge_core::link::{
    Clock, Cloud, DeviceKeyStore, Link, LinkConfig, LinkExit, LinkHandle, LinkStatus,
    MemoryKeyStore, SystemWallClock,
};
use refab_bridge_core::protocol::events::{Hello, PrinterState, StateSnapshot};
use refab_bridge_core::secrets::{MemoryAccessCodeStore, platform_protector};
use refab_bridge_core::{
    AccessCodeStore, BridgeCore, CoreConfig, CoreDeps, DeferredSink, HttpDownloader,
    ProtectedAccessCodeStore, ProtectedKeyStore, StandardDrivers,
};
use serde::Serialize;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::channel::Notification;
use crate::firewall::{Firewall, SystemFirewall};
use crate::http::TrayClient;
use crate::lan;
use crate::pairing::{self, BridgePairError, same_keys};
use crate::settings::SettingsStore;
use crate::supervisor::{BusyProbe, ServerConfig, ServerSession, ServerStatus, Supervisor, Timing};

/// Shows a Windows notification (the shell's); tests and Linux use none.
pub trait Notifier: Send + Sync + 'static {
    /// Show `title` and `body`. Never a secret.
    fn notify(&self, title: &str, body: &str);

    /// Show a notification the server sent (M1-10), once per event. Its
    /// text was cleaned when the line was read ([`Notification`]). By
    /// default it is shown like any other.
    fn server_notification(&self, n: &Notification) {
        self.notify(&n.title, n.detail.as_deref().unwrap_or(""));
    }
}

/// The last event IDs shown, so an event the server sends twice (after a
/// restart, say) is shown once.
#[derive(Debug)]
pub struct SeenEvents {
    order: std::collections::VecDeque<String>,
    capacity: usize,
}

impl SeenEvents {
    /// Remember the last `capacity` events.
    pub fn new(capacity: usize) -> Self {
        SeenEvents {
            order: std::collections::VecDeque::with_capacity(capacity),
            capacity: capacity.max(1),
        }
    }

    /// `true` the first time `event_id` is seen.
    pub fn first_time(&mut self, event_id: &str) -> bool {
        if self.order.iter().any(|e| e == event_id) {
            return false;
        }
        if self.order.len() == self.capacity {
            self.order.pop_front();
        }
        self.order.push_back(event_id.to_owned());
        true
    }
}

/// No notifications.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoNotifier;

impl Notifier for NoNotifier {
    fn notify(&self, _title: &str, _body: &str) {}
}

/// Whether a restart now would land mid-print: any printer with a job, or
/// printing, paused, preparing or finishing.
pub fn printing(snapshot: &StateSnapshot) -> bool {
    snapshot.printers.iter().any(|p| {
        p.job_id.is_some()
            || matches!(
                p.state,
                PrinterState::Printing
                    | PrinterState::Paused { .. }
                    | PrinterState::Preparing
                    | PrinterState::Finishing
            )
    })
}

/// Where everything lives.
#[derive(Clone, Debug)]
pub struct HostConfig {
    /// The data folder (`%LOCALAPPDATA%\Refab Data`, beside the install
    /// folder; ADR-0044): the server's `REFAB_DATA_DIR`.
    pub data_dir: PathBuf,
    /// The bridge core's folder (`<data>\bridge`).
    pub bridge_dir: PathBuf,
    /// The logs (`<data>\logs`).
    pub logs_dir: PathBuf,
    /// The `refab-api` sidecar.
    pub server_program: PathBuf,
    /// The server's loopback listener.
    pub listen_addr: SocketAddr,
    /// Supervisor timings.
    pub timing: Timing,
    /// Where the Claude apps keep their settings (W-08): from the
    /// environment; tests point it at a folder of their own.
    pub claude_home: crate::claude::ClaudeHome,
}

impl HostConfig {
    /// The layout of an install: everything under `data_dir`.
    pub fn for_install(data_dir: impl Into<PathBuf>, server_program: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        HostConfig {
            bridge_dir: data_dir.join("bridge"),
            logs_dir: data_dir.join("logs"),
            data_dir,
            server_program: server_program.into(),
            listen_addr: SocketAddr::from(([127, 0, 0, 1], 47100)),
            timing: Timing::default(),
            claude_home: crate::claude::ClaudeHome::from_env(),
        }
    }
}

/// The bridge's side, for the tray UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BridgeStatus {
    /// Paired with the local server.
    pub paired: bool,
    /// The link: `idle`, `connecting`, `connected`, `waiting`, `revoked`, …
    pub link: String,
    /// What the person should know (never a secret).
    pub message: Option<String>,
}

struct RunningLink {
    api: SocketAddr,
    handle: LinkHandle,
    task: JoinHandle<LinkExit>,
    watcher: JoinHandle<()>,
}

pub(crate) struct Inner {
    pub(crate) config: HostConfig,
    pub(crate) core: BridgeCore,
    pub(crate) clock: Clock,
    identity: Arc<dyn DeviceKeyStore>,
    sink: Arc<DeferredSink>,
    pub(crate) supervisor: Supervisor,
    pub(crate) settings: SettingsStore,
    bridge: watch::Sender<BridgeStatus>,
    link: Mutex<Option<RunningLink>>,
    pair_lock: tokio::sync::Mutex<()>,
    /// The person must pair again (the server revoked the bridge).
    revoked: Mutex<bool>,
    pub(crate) notifier: Arc<dyn Notifier>,
    /// The firewall rules' state and `Fix` (ADR-0048).
    firewall: Arc<Firewall>,
    /// Claude on this PC's status (W-08).
    pub(crate) claude: crate::claude::ClaudeState,
}

/// The tray's host. Cheap to clone.
#[derive(Clone)]
pub struct Host {
    pub(crate) inner: Arc<Inner>,
}

impl std::fmt::Debug for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Host").finish_non_exhaustive()
    }
}

fn link_name(status: &LinkStatus) -> &'static str {
    match status {
        LinkStatus::Idle => "idle",
        LinkStatus::NotPaired => "not_paired",
        LinkStatus::Connecting => "connecting",
        LinkStatus::Connected => "connected",
        LinkStatus::Waiting { .. } => "waiting",
        LinkStatus::Revoked => "revoked",
        LinkStatus::Stopped => "stopped",
    }
}

impl Host {
    /// Start the core and the server. Must run inside a tokio runtime.
    pub async fn start(config: HostConfig, notifier: Arc<dyn Notifier>) -> io::Result<Host> {
        std::fs::create_dir_all(&config.bridge_dir)?;
        std::fs::create_dir_all(&config.logs_dir)?;
        let (identity, codes): (Arc<dyn DeviceKeyStore>, Arc<dyn AccessCodeStore>) =
            match platform_protector() {
                Some(p) => (
                    Arc::new(ProtectedKeyStore::new(
                        config.bridge_dir.join("device_key.dpapi"),
                        p.clone(),
                    )),
                    Arc::new(ProtectedAccessCodeStore::new(
                        config.bridge_dir.join("access_codes"),
                        p,
                    )),
                ),
                None => {
                    // Not Windows: a development run. Nothing is written
                    // unencrypted; secrets last until the tray exits.
                    tracing::warn!("no DPAPI on this platform: secrets are kept in memory only");
                    (
                        Arc::new(MemoryKeyStore::new()),
                        Arc::new(MemoryAccessCodeStore::new()),
                    )
                }
            };
        let clock = Clock::new(Arc::new(SystemWallClock));
        let sink = Arc::new(DeferredSink::new());
        let downloader =
            HttpDownloader::new().map_err(|e| io::Error::other(format!("downloader: {e}")))?;
        let core = BridgeCore::start(
            CoreConfig::new(&config.bridge_dir),
            CoreDeps {
                identity: identity.clone(),
                access_codes: codes,
                time: Arc::new(clock.clone()),
                sink: sink.clone(),
                drivers: Arc::new(StandardDrivers),
                downloader: Arc::new(downloader),
                power: refab_bridge_core::keep_awake::platform_power(),
            },
        )?;
        // USB ports reported as they are plugged in, while the link is up
        // (W-09): listing opens no port.
        core.watch_usb();

        let settings = SettingsStore::open(config.bridge_dir.join("tray.json"));
        // The installer's Claude on this PC choice (W-08), in the install
        // folder beside the server program; applied once the server is up.
        if let Some(install_dir) = config.server_program.parent() {
            crate::claude::take_installer_choice(install_dir, &settings);
        }
        // Phone access: the saved address, or at a first start the default
        // route's private address, turned on by itself (W-09, ADR-0058).
        let saved = settings.get();
        let available = lan::private_addresses();
        let default_route = if saved.phone_access_initialized {
            None
        } else {
            lan::default_route_ip()
        };
        let (lan_addr, turned_on) = lan::at_start(
            saved.phone_access_initialized,
            saved.lan_addr,
            default_route,
            &available,
        );
        if turned_on {
            tracing::info!(addr = ?lan_addr, "phone access turned on at the first start");
            if let Err(e) = settings.update(|s| {
                s.lan_addr = lan_addr;
                s.phone_access_initialized = true;
            }) {
                tracing::warn!(error = %e, "cannot save phone access");
            }
        }
        // Refab's own listeners are never a printer (ADR-0045).
        core.set_server_listeners(own_listeners(config.listen_addr, lan_addr));
        let mut server = ServerConfig::new(&config.server_program, &config.data_dir);
        server.listen_addr = config.listen_addr;
        server.lan_addr = lan_addr;
        let busy_core = core.clone();
        let busy: Arc<dyn BusyProbe> = Arc::new(move || printing(&busy_core.snapshot_now()));
        let supervisor = Supervisor::start(server, config.timing.clone(), busy);

        // The firewall rules, read through the server program (G-03).
        let firewall = Firewall::new(Arc::new(SystemFirewall::new(&config.server_program)));
        firewall.watch();

        let paired = identity.load().ok().flatten().is_some();
        let (bridge, _) = watch::channel(BridgeStatus {
            paired,
            link: "idle".into(),
            message: None,
        });
        let host = Host {
            inner: Arc::new(Inner {
                config,
                core,
                clock,
                identity,
                sink,
                supervisor,
                settings,
                bridge,
                link: Mutex::new(None),
                pair_lock: tokio::sync::Mutex::new(()),
                revoked: Mutex::new(false),
                notifier,
                firewall,
                claude: crate::claude::ClaudeState::default(),
            }),
        };
        host.spawn_server_watch();
        Ok(host)
    }

    /// The bridge core.
    pub fn core(&self) -> &BridgeCore {
        &self.inner.core
    }

    /// The server supervisor.
    pub fn supervisor(&self) -> &Supervisor {
        &self.inner.supervisor
    }

    /// The server's status.
    pub fn server_status(&self) -> ServerStatus {
        self.inner.supervisor.status().borrow().clone()
    }

    /// The firewall rules' state and `Fix`.
    pub fn firewall(&self) -> &Arc<Firewall> {
        &self.inner.firewall
    }

    /// The bridge's status.
    pub fn bridge_status(&self) -> BridgeStatus {
        self.inner.bridge.borrow().clone()
    }

    /// The data folder (`REFAB_DATA_DIR`): the projects are under
    /// `<data>/files/projects` (`projects.md`).
    pub fn data_dir(&self) -> &std::path::Path {
        &self.inner.config.data_dir
    }

    /// A client for the running server, if it is up.
    pub fn client(&self) -> Option<TrayClient> {
        self.inner
            .supervisor
            .session()
            .map(|s| TrayClient::new(&s.ready))
    }

    fn set_bridge(&self, change: impl FnOnce(&mut BridgeStatus)) {
        self.inner.bridge.send_modify(change);
    }

    /// Follow the server: on every new run, pair if needed and run the link.
    fn spawn_server_watch(&self) {
        let host = self.clone();
        let mut sessions = self.inner.supervisor.sessions();
        let mut status = self.inner.supervisor.status();
        tokio::spawn(async move {
            loop {
                let session = sessions.borrow_and_update().clone();
                if let Some(session) = session {
                    host.on_server_ready(&session).await;
                }
                if sessions.changed().await.is_err() {
                    return;
                }
            }
        });
        let host = self.clone();
        let mut events = self.inner.supervisor.notifications();
        tokio::spawn(async move {
            let mut seen = SeenEvents::new(256);
            loop {
                match events.recv().await {
                    Ok(n) => {
                        if seen.first_time(&n.event_id) {
                            host.inner.notifier.server_notification(&n);
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(lost)) => {
                        tracing::warn!(lost, "notifications from the server were dropped");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                }
            }
        });
        let host = self.clone();
        tokio::spawn(async move {
            let mut last = String::new();
            loop {
                let now = status.borrow_and_update().clone();
                let label = serde_json::to_value(&now.state)
                    .ok()
                    .and_then(|v| v.get("state").and_then(|s| s.as_str()).map(str::to_owned))
                    .unwrap_or_default();
                if label != last {
                    match &now.state {
                        crate::supervisor::ServerState::Restarting { reason, .. } => {
                            host.inner
                                .notifier
                                .notify("Refab server restarting", reason);
                        }
                        crate::supervisor::ServerState::Failed { reason } => {
                            host.inner.notifier.notify("Refab server stopped", reason);
                        }
                        _ => {}
                    }
                    last = label;
                }
                if status.changed().await.is_err() {
                    return;
                }
            }
        });
    }

    async fn on_server_ready(&self, session: &ServerSession) {
        let _guard = self.inner.pair_lock.lock().await;
        let identity = self.inner.identity.load().ok().flatten();
        let must_pair = match &identity {
            None => !*self.inner.revoked.lock().unwrap_or_else(|e| e.into_inner()),
            // The server's signing keys changed (its data was reset): the
            // pinned keys would refuse every token. Pair again with the set
            // the tray read from the server it started.
            Some(id) => !same_keys(&id.token_keys, &session.ready.token_keys),
        };
        if must_pair && let Err(e) = self.pair_with(session).await {
            tracing::warn!(error = %e, "the bridge could not pair with the local server");
            self.set_bridge(|b| b.message = Some(format!("Bridge pairing: {e}")));
        }
        self.ensure_link(session.ready.loopback);
        // Claude on this PC (W-08): the installer's choice, then the files.
        let host = self.clone();
        tokio::spawn(async move { crate::claude::sync(&host).await });
    }

    async fn pair_with(&self, session: &ServerSession) -> Result<(), BridgePairError> {
        pairing::pair_bridge(
            &self.inner.supervisor,
            session,
            self.inner.identity.as_ref(),
            pairing::pc_name(),
        )
        .await?;
        self.inner.core.reload_identity();
        *self.inner.revoked.lock().unwrap_or_else(|e| e.into_inner()) = false;
        self.set_bridge(|b| {
            b.paired = true;
            b.message = None;
        });
        // A new identity: the running link must use it.
        self.stop_link();
        Ok(())
    }

    /// Pair the bridge again now (a person pressed "Pair the bridge").
    pub async fn pair_bridge_now(&self) -> Result<BridgeStatus, String> {
        let session = self
            .inner
            .supervisor
            .running(Duration::from_secs(5))
            .await
            .ok_or("the server is not running")?;
        {
            let _guard = self.inner.pair_lock.lock().await;
            self.pair_with(&session).await.map_err(|e| e.to_string())?;
        }
        self.ensure_link(session.ready.loopback);
        Ok(self.bridge_status())
    }

    fn stop_link(&self) {
        if let Some(old) = self
            .inner
            .link
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            old.handle.stop();
            old.watcher.abort();
        }
    }

    /// Run the link to the server at `api`, unless it already runs there.
    fn ensure_link(&self, api: SocketAddr) {
        let mut slot = self.inner.link.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(link) = slot.as_ref()
            && link.api == api
            && !link.task.is_finished()
        {
            return;
        }
        if let Some(old) = slot.take() {
            old.handle.stop();
            old.watcher.abort();
        }
        if self.inner.identity.load().ok().flatten().is_none() {
            self.set_bridge(|b| {
                b.paired = false;
                b.link = "not_paired".into();
            });
            return;
        }
        let base = match ApiBase::parse(&format!("http://{api}")) {
            Ok(base) => base,
            Err(e) => {
                tracing::error!(error = %e, "the server's loopback address is not usable");
                return;
            }
        };
        let cloud = match Cloud::new(base) {
            Ok(c) => c,
            Err(e) => {
                tracing::error!(error = %e, "cannot build the link's client");
                return;
            }
        };
        let mut config = LinkConfig::new(Hello {
            bridge_version: env!("CARGO_PKG_VERSION").into(),
            os: std::env::consts::OS.into(),
            capabilities: vec!["usb".into(), "network".into()],
        });
        config.clock = self.inner.clock.clone();
        let core = Arc::new(self.inner.core.clone());
        let (link, handle) = Link::new(
            cloud,
            self.inner.identity.clone(),
            core.clone(),
            core,
            config,
        );
        self.inner.sink.attach(Arc::new(handle.clone()));
        self.inner.core.watch_link(handle.status());
        let task = tokio::spawn(link.run());
        let host = self.clone();
        let mut status = handle.status();
        let watcher = tokio::spawn(async move {
            loop {
                let now = status.borrow_and_update().clone();
                host.set_bridge(|b| b.link = link_name(&now).into());
                if now == LinkStatus::Revoked {
                    *host.inner.revoked.lock().unwrap_or_else(|e| e.into_inner()) = true;
                    host.set_bridge(|b| {
                        b.paired = false;
                        b.message = Some(
                            "The server removed this bridge's pairing. Pair it again here.".into(),
                        );
                    });
                    host.inner.notifier.notify(
                        "Refab bridge unpaired",
                        "Pair the bridge again in the Refab tray app.",
                    );
                }
                if status.changed().await.is_err() {
                    return;
                }
            }
        });
        *slot = Some(RunningLink {
            api,
            handle,
            task,
            watcher,
        });
    }

    /// Quit: stop the link, send the server `shutdown`, stop the printers'
    /// tasks.
    pub async fn shutdown(&self) {
        self.inner.firewall.stop();
        self.stop_link();
        self.inner.supervisor.shutdown().await;
        self.inner.core.shutdown().await;
    }
}

/// The server's listeners, loopback and (when phone access is on) the
/// local-network one: addresses the bridge never treats as a printer.
pub(crate) fn own_listeners(
    loopback: std::net::SocketAddr,
    lan: Option<std::net::SocketAddr>,
) -> Vec<std::net::SocketAddr> {
    std::iter::once(loopback).chain(lan).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_is_shown_once() {
        let mut seen = SeenEvents::new(2);
        assert!(seen.first_time("evt_1"));
        assert!(!seen.first_time("evt_1"));
        assert!(seen.first_time("evt_2"));
        assert!(seen.first_time("evt_3"));
        // Only the last two are remembered.
        assert!(seen.first_time("evt_1"));
        assert!(!seen.first_time("evt_3"));
    }
}
