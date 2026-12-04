//! The remote link (ADR-0055, `docs/specs/remote-link.md`): paired phones
//! reach the PC from any network over a direct QUIC tunnel, with no relay.
//!
//! - Off by default. Only a person in the tray turns it on or off
//!   ([`http`], `POST /v1/remote-link`); the kill switch also turns it off.
//!   No tool, agent or phone can.
//! - Only phones paired with a link key whose **Remote access** a person
//!   turned on (and not lapsed: seen in the last 30 days) can use it.
//! - One UDP socket ([`socket`]): nothing reaches QUIC unless the source
//!   sent a valid knock first ([`gate`]).
//! - QUIC with raw Ed25519 keys, TLS 1.3 only ([`keys`]); each
//!   bidirectional stream is one byte stream into the local-network
//!   listener's stack in process: the same TLS acceptor and handshake cap
//!   ([`PhoneTls`]), the same router with [`Side::Lan`], with a [`Remote`]
//!   extension. Over the link, pairing is `404` and a credential of another
//!   phone is `401`.
//! - Finding each other: STUN ([`stun`]), the PC's global IPv6 address, a
//!   router mapping (portmapper: UPnP-IGD, PCP, NAT-PMP), records in the
//!   DHT ([`rendezvous`]), and `RFP1` knocks toward a phone that knocked.
//!
//! Never logged: addresses, keys, `S`, credentials.

pub mod gate;
pub mod http;
pub mod keys;
pub mod rendezvous;
pub mod socket;
pub mod stun;

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex as StdMutex, MutexGuard, OnceLock, Weak};
use std::time::Duration;

use axum::Router;
use axum::extract::{ConnectInfo, Request};
use axum::http::header::AUTHORIZATION;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use hyper_util::rt::TokioIo;
use refab_remote_link::{
    Direction, KnockRecord, LinkSecret, PcRecord, ReplayWindow, encode_knock, hour,
    knock_record_seed, open_knock_with, pc_record_seed, seal_pc, slot,
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::{AbortHandle, JoinHandle};
use tower::ServiceExt;

use crate::activity::{self, ActorRef, Entry, Outcome};
use crate::auth::Kind;
use crate::error::ServiceError;
use crate::http::error::ApiError;
use crate::listen::tls::PhoneTls;
use crate::pairing::{Phones, RemotePhone};
use crate::principal::AuthError;
use crate::state::AppState;
use gate::{Gate, GateClock, GatePhone};
use keys::{LinkKey, PhoneKeys};
use rendezvous::Rendezvous;
use socket::{LinkSocket, StunTap};
use stun::Nat;

/// The most QUIC connections one phone may have at once.
pub const MAX_CONNS_PER_PHONE: usize = 2;
/// The most addresses in a PC record.
pub const MAX_ADDRS: usize = refab_remote_link::MAX_ADDRS;
/// How often the PC's addresses are found again.
pub const DISCOVER_EVERY: Duration = Duration::from_secs(60);
/// How often knocks are looked for.
pub const POLL_EVERY: Duration = Duration::from_secs(5);
/// DHT lookups in flight at most.
pub const MAX_LOOKUPS: usize = 4;
/// How often the PC record is published again anyway (s).
pub const REPUBLISH_S: u64 = 30 * 60;
/// The PC knocks toward a phone every 250 ms ...
pub const BURST_EVERY: Duration = Duration::from_millis(250);
/// ... for 15 s.
pub const BURST_FOR: Duration = Duration::from_secs(15);

/// Marks a request that came over the remote link, from `phone_id`'s QUIC
/// connection (its client key).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    /// The phone whose link key the QUIC client presented.
    pub phone_id: String,
}

/// The link's settings (`remote_link.*`; tray only, human only).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// `remote_link.enabled`, default off.
    pub enabled: bool,
    /// `remote_link.port`, default 47102.
    pub port: u16,
    /// `remote_link.stun_servers`.
    pub stun_servers: Vec<String>,
    /// `remote_link.port_mapping`, default on.
    pub port_mapping: bool,
}

/// Read the settings.
pub async fn load_settings(db: &crate::db::Db) -> Result<Settings, ServiceError> {
    let mut tx = db.read().await?;
    let (enabled, port, stun, mapping): (i64, i64, String, i64) = sqlx::query_as(
        "SELECT enabled, port, stun_servers, port_mapping FROM remote_link WHERE id = 1",
    )
    .fetch_one(&mut *tx)
    .await?;
    Ok(Settings {
        enabled: enabled != 0,
        port: u16::try_from(port).unwrap_or(refab_remote_link::DEFAULT_PORT),
        stun_servers: serde_json::from_str(&stun).unwrap_or_default(),
        port_mapping: mapping != 0,
    })
}

async fn store_enabled(db: &crate::db::Db, on: bool, now: i64) -> Result<(), ServiceError> {
    let mut tx = db.write().await?;
    sqlx::query("UPDATE remote_link SET enabled = ?, changed_at = ? WHERE id = 1")
        .bind(i64::from(on))
        .bind(now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// How the link runs. Tests change it; production uses the default.
#[derive(Clone)]
pub struct RemoteOptions {
    /// The address the socket binds: `[::]` (dual stack) at the port.
    pub bind_ip: IpAddr,
    /// A port instead of `remote_link.port` (tests: 0).
    pub port: Option<u16>,
    /// Which addresses a knock record may carry: only global unicast
    /// ([`refab_remote_link::is_global`]); tests on loopback allow any.
    pub accept_addr: fn(IpAddr) -> bool,
    /// The DHT; `None` builds the pkarr DHT client when the link starts.
    pub rendezvous: Option<Arc<dyn Rendezvous>>,
    /// Find the PC's addresses (STUN, IPv6, router mapping).
    pub discover: bool,
    /// Addresses to publish as well (tests: a simulated NAT's outside).
    pub extra_addrs: Vec<SocketAddr>,
    /// The time for knocks and records.
    pub clock: GateClock,
    /// How often knocks are looked for.
    pub poll_every: Duration,
}

impl Default for RemoteOptions {
    fn default() -> Self {
        RemoteOptions {
            bind_ip: socket::ANY_V6,
            port: None,
            accept_addr: refab_remote_link::is_global,
            rendezvous: None,
            discover: true,
            extra_addrs: Vec::new(),
            clock: gate::system_clock(),
            poll_every: POLL_EVERY,
        }
    }
}

/// How the PC can be reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AddrKind {
    /// Its public IPv4 address (STUN).
    Ipv4,
    /// Its global IPv6 address.
    Ipv6,
    /// A port mapped on the router.
    Mapped,
}

/// Which phones had remote access when [`RemoteLink::snapshot`] read them.
pub(crate) struct Snapshot {
    phones: Vec<Arc<RemotePhone>>,
    /// The cuts counted when it was read.
    cuts: u64,
}

#[derive(Clone, Default)]
struct Found {
    addrs: Vec<(AddrKind, SocketAddr)>,
    nat: Option<Nat>,
}

struct Running {
    endpoint: quinn::Endpoint,
    port: u16,
    tasks: Vec<JoinHandle<()>>,
    portmap: Option<portmapper::Client>,
}

impl Drop for Running {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
        if let Some(p) = &self.portmap {
            p.deactivate();
        }
    }
}

/// The remote link. One per server; held by [`crate::pairing::Pairing`].
pub struct RemoteLink {
    app: AppState,
    phones: Arc<Phones>,
    pc_key: LinkKey,
    gate: Arc<Gate>,
    keys: PhoneKeys,
    opts: RemoteOptions,
    serve: OnceLock<(PhoneTls, Router)>,
    run: tokio::sync::Mutex<Option<Running>>,
    current: StdMutex<Vec<Arc<RemotePhone>>>,
    conns: StdMutex<HashMap<String, Vec<quinn::Connection>>>,
    bursts: StdMutex<HashMap<String, AbortHandle>>,
    /// Counts the cuts, under its lock: a refresh that read the phones
    /// before a cut is not applied (it would bring the phone back).
    cuts: StdMutex<u64>,
    found: StdMutex<Found>,
}

fn lock<T>(m: &StdMutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn canonical(addr: SocketAddr) -> SocketAddr {
    match addr {
        SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
            Some(v4) => SocketAddr::new(IpAddr::V4(v4), v6.port()),
            None => addr,
        },
        v4 => v4,
    }
}

fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).expect("the operating system's random source works");
    b
}

/// The network a phone connected from, as a keyed hash of its address's
/// prefix (/24 for IPv4, /48 for IPv6), keyed with that phone's link
/// secret so hashes of different phones cannot be compared. 16 hex
/// characters; the address itself is never kept.
pub fn network_id(secret: &LinkSecret, addr: SocketAddr) -> String {
    use hmac::{Hmac, KeyInit, Mac};
    let prefix: Vec<u8> = match canonical(addr).ip() {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            vec![4, o[0], o[1], o[2]]
        }
        IpAddr::V6(v6) => {
            let mut p = vec![6];
            p.extend_from_slice(&v6.octets()[..6]);
            p
        }
    };
    let mut mac = <Hmac<sha2::Sha256> as KeyInit>::new_from_slice(secret.as_bytes())
        .expect("HMAC takes any key length");
    mac.update(b"refab-link network v1");
    mac.update(&prefix);
    crate::auth::hex(&mac.finalize().into_bytes()[..8])
}

/// The rules of requests over the link, before anything else: pairing is
/// `404`; a credential that is not this phone's is `401`, like an unknown
/// credential (the verifier then checks the credential itself).
async fn remote_rules(req: Request, next: Next) -> Response {
    let Some(remote) = req.extensions().get::<Remote>().cloned() else {
        return next.run(req).await;
    };
    if req.uri().path().starts_with("/v1/pairing") {
        return axum::http::StatusCode::NOT_FOUND.into_response();
    }
    if let Some(value) = req.headers().get(AUTHORIZATION) {
        let same_phone = value
            .to_str()
            .ok()
            .and_then(|v| v.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .and_then(|(_, token)| crate::auth::parse(token.trim()))
            .is_some_and(|p| p.kind == Kind::Phone && p.id == remote.phone_id);
        if !same_phone {
            return ApiError::from(AuthError::Invalid("unknown credential")).into_response();
        }
    }
    next.run(req).await
}

/// The address requests over the link carry as their peer: none (the
/// phone's address is never handed to the app or logged).
const NO_PEER: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);

impl RemoteLink {
    /// The link for `app`'s phones, its key loaded or made (off until
    /// [`RemoteLink::resume`] or a person turns it on).
    pub async fn new(
        app: &AppState,
        phones: Arc<Phones>,
        opts: RemoteOptions,
    ) -> Result<Arc<Self>, String> {
        let pc_key = LinkKey::load_or_create(&*app.secrets).await?;
        let link = Arc::new(RemoteLink {
            app: app.clone(),
            phones: phones.clone(),
            pc_key,
            gate: Arc::new(Gate::new(opts.clock.clone())),
            keys: PhoneKeys::default(),
            opts,
            serve: OnceLock::new(),
            run: tokio::sync::Mutex::new(None),
            current: StdMutex::new(Vec::new()),
            conns: StdMutex::new(HashMap::new()),
            bursts: StdMutex::new(HashMap::new()),
            found: StdMutex::new(Found::default()),
            cuts: StdMutex::new(0),
        });
        let weak: Weak<RemoteLink> = Arc::downgrade(&link);
        phones.on_cut(Arc::new(move |phone_id: &str| {
            if let Some(link) = weak.upgrade() {
                link.cut(phone_id);
            }
        }));
        Ok(link)
    }

    /// The PC's link key (the claim's `pc_link_key`).
    pub fn pc_public_key(&self) -> [u8; 32] {
        self.pc_key.public()
    }

    /// The gate (tests).
    pub fn gate(&self) -> &Arc<Gate> {
        &self.gate
    }

    /// Hand the link the phone surface: the TLS shared with the
    /// local-network listener and its router (`Side::Lan`).
    pub fn attach(&self, tls: PhoneTls, router: Router) {
        let router = router.layer(middleware::from_fn(remote_rules));
        let _ = self.serve.set((tls, router));
    }

    /// Start the link if a person left it on.
    pub async fn resume(self: &Arc<Self>) {
        match load_settings(&self.app.db).await {
            Ok(s) if s.enabled => {
                if let Err(e) = self.start(&s).await {
                    tracing::warn!(error = %e, "the remote link could not start");
                }
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "cannot read the remote link's settings"),
        }
    }

    /// The UDP port, while on.
    pub async fn port(&self) -> Option<u16> {
        self.run.lock().await.as_ref().map(|r| r.port)
    }

    /// `GET /v1/remote-link`'s status object (tray only).
    pub async fn status(&self) -> Result<Value, ServiceError> {
        let settings = load_settings(&self.app.db).await?;
        let port = self.port().await;
        let found = lock(&self.found).clone();
        let connected: Vec<String> = {
            let mut c = lock(&self.conns);
            c.retain(|_, list| {
                list.retain(|c| c.close_reason().is_none());
                !list.is_empty()
            });
            c.keys().cloned().collect()
        };
        let nat = found.nat.unwrap_or(Nat::Unknown);
        Ok(json!({
            "enabled": settings.enabled,
            "running": port.is_some(),
            "port": port.unwrap_or(settings.port),
            "port_mapping": settings.port_mapping,
            "addresses": found.addrs.iter().map(|(kind, addr)| json!({
                "kind": kind,
                "addr": addr.to_string(),
            })).collect::<Vec<_>>(),
            "nat": nat,
            "phones_connected": connected.len(),
            "connected_phones": connected,
        }))
    }

    /// Turn the link on or off (the tray's switch, or the kill switch).
    /// Off closes every connection, stops publishing and polling, and
    /// removes the router mapping at once.
    pub async fn set_enabled(self: &Arc<Self>, on: bool) -> Result<(), ServiceError> {
        store_enabled(&self.app.db, on, self.app.clock.now().unix_seconds()).await?;
        if on {
            let settings = load_settings(&self.app.db).await?;
            self.start(&settings)
                .await
                .map_err(ServiceError::internal)?;
        } else {
            self.stop().await;
        }
        Ok(())
    }

    /// Turn the link off now, but close its open connections only `grace`
    /// later, so an answer already on its way (the kill switch's, to the
    /// phone that engaged it over the link) is not cut off with them. Now:
    /// the setting is off, no new knock, key or handshake is accepted, and
    /// publishing, polling and knocking back stop. After `grace`: as
    /// [`RemoteLink::set_enabled`] off (or on again, if a person turned it
    /// back on meanwhile).
    pub async fn turn_off_after(
        self: &Arc<Self>,
        grace: Duration,
    ) -> Result<(), ServiceError> {
        store_enabled(&self.app.db, false, self.app.clock.now().unix_seconds()).await?;
        if let Some(r) = self.run.lock().await.as_ref() {
            for t in &r.tasks {
                t.abort();
            }
        }
        for (_, b) in lock(&self.bursts).drain() {
            b.abort();
        }
        {
            let _cuts = lock(&self.cuts);
            self.keys.set(HashMap::new());
            self.gate.forget_phones();
        }
        let link = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(grace).await;
            link.stop().await;
            if let Ok(s) = load_settings(&link.app.db).await
                && s.enabled
                && let Err(e) = link.start(&s).await
            {
                tracing::warn!(error = %e, "the remote link could not start");
            }
        });
        Ok(())
    }

    async fn start(self: &Arc<Self>, settings: &Settings) -> Result<(), String> {
        let mut run = self.run.lock().await;
        if run.is_some() {
            return Ok(());
        }
        if self.serve.get().is_none() {
            return Err("the phone surface is not ready".into());
        }
        let rendezvous: Arc<dyn Rendezvous> = match &self.opts.rendezvous {
            Some(r) => r.clone(),
            None => Arc::new(rendezvous::Dht::new()?),
        };
        let port = self.opts.port.unwrap_or(settings.port);
        let stun_tap = Arc::new(StunTap::default());
        let socket = Arc::new(
            LinkSocket::bind(
                SocketAddr::new(self.opts.bind_ip, port),
                self.gate.clone(),
                stun_tap.clone(),
            )
            .map_err(|e| format!("cannot open the remote link's port: {e}"))?,
        );
        let port = socket.local().map_err(|e| e.to_string())?.port();
        let config = keys::server_config(&self.pc_key, self.keys.clone())?;
        let endpoint = quinn::Endpoint::new_with_abstract_socket(
            quinn::EndpointConfig::default(),
            Some(config),
            socket.clone(),
            Arc::new(quinn::TokioRuntime),
        )
        .map_err(|e| format!("cannot start QUIC: {e}"))?;
        self.refresh().await;

        let portmap = (self.opts.discover && settings.port_mapping).then(|| {
            let client = portmapper::Client::new(portmapper::Config::default());
            if let Some(p) = NonZeroU16::new(port) {
                client.update_local_port(p);
            }
            client
        });

        let tasks = vec![
            tokio::spawn(self.clone().accept_loop(endpoint.clone())),
            tokio::spawn(self.clone().discover_loop(
                socket.clone(),
                stun_tap,
                settings.stun_servers.clone(),
                portmap.clone(),
                port,
            )),
            tokio::spawn(self.clone().publish_loop(rendezvous.clone())),
            tokio::spawn(self.clone().poll_loop(rendezvous, socket.clone())),
        ];
        *run = Some(Running {
            endpoint,
            port,
            tasks,
            portmap,
        });
        tracing::info!("the remote link is on");
        Ok(())
    }

    /// Close the link for quitting: connections, tasks and the router
    /// mapping (the setting stays as it is).
    pub async fn shutdown(&self) {
        self.stop().await;
    }

    async fn stop(&self) {
        let running = self.run.lock().await.take();
        for (_, list) in lock(&self.conns).drain() {
            for c in list {
                c.close(0u32.into(), b"the remote link was turned off");
            }
        }
        for (_, b) in lock(&self.bursts).drain() {
            b.abort();
        }
        if let Some(r) = running {
            r.endpoint
                .close(0u32.into(), b"the remote link was turned off");
            drop(r);
            tracing::info!("the remote link is off");
        }
        self.gate.clear();
        *lock(&self.found) = Found::default();
        self.refresh_gate_only();
    }

    fn refresh_gate_only(&self) {
        let current = lock(&self.current).clone();
        self.gate.set_phones(
            current
                .iter()
                .map(|p| GatePhone {
                    phone_id: p.phone_id.clone(),
                    derived: p.secret.derive(),
                })
                .collect(),
        );
    }

    /// Read again which phones have remote access now (after a change, and
    /// on every poll so a lapse takes effect): the gate, the accepted keys
    /// and the open connections follow. A read that a cut overtook is read
    /// again.
    pub async fn refresh(&self) {
        for _ in 0..3 {
            let Some(snapshot) = self.snapshot().await else {
                return;
            };
            if self.apply(&snapshot) {
                return;
            }
        }
    }

    /// Read which phones have remote access now.
    pub(crate) async fn snapshot(&self) -> Option<Snapshot> {
        let cuts = *lock(&self.cuts);
        match self.phones.remote_phones().await {
            Ok(phones) => Some(Snapshot {
                phones: phones.into_iter().map(Arc::new).collect(),
                cuts,
            }),
            Err(e) => {
                tracing::warn!(error = %e, "cannot read the phones with remote access");
                None
            }
        }
    }

    /// Make the gate, the accepted keys and the open connections follow
    /// `snapshot`. False, and nothing changed, if a phone was cut since it
    /// was read (R-04: applying it would bring that phone back until the
    /// next poll).
    pub(crate) fn apply(&self, snapshot: &Snapshot) -> bool {
        let phones = &snapshot.phones;
        let ids: HashSet<String> = phones.iter().map(|p| p.phone_id.clone()).collect();
        {
            // Held while the keys, phones and gate change, so a cut cannot
            // come between the check and the change.
            let cuts = lock(&self.cuts);
            if *cuts != snapshot.cuts {
                return false;
            }
            self.keys.set(
                phones
                    .iter()
                    .map(|p| (p.link_key, p.phone_id.clone()))
                    .collect(),
            );
            *lock(&self.current) = phones.clone();
            self.refresh_gate_only();
        }
        let gone: Vec<String> = lock(&self.conns)
            .keys()
            .filter(|id| !ids.contains(*id))
            .cloned()
            .collect();
        for id in gone {
            self.disconnect(&id);
        }
        true
    }

    /// A phone's remote access ended (removed, or turned off): forget it
    /// and close its connections, now.
    fn cut(&self, phone_id: &str) {
        let mut cuts = lock(&self.cuts);
        *cuts += 1;
        self.keys.remove_phone(phone_id);
        self.gate.cut_phone(phone_id);
        lock(&self.current).retain(|p| p.phone_id != phone_id);
        if let Some(b) = lock(&self.bursts).remove(phone_id) {
            b.abort();
        }
        self.disconnect(phone_id);
    }

    /// Close `phone_id`'s remote connections; returns how many.
    pub fn disconnect(&self, phone_id: &str) -> usize {
        let list = lock(&self.conns).remove(phone_id).unwrap_or_default();
        let mut closed = 0;
        for c in list {
            if c.close_reason().is_none() {
                closed += 1;
            }
            c.close(0u32.into(), b"disconnected");
        }
        closed
    }

    /// Is `phone_id` connected over the link now?
    pub fn connected(&self, phone_id: &str) -> bool {
        lock(&self.conns)
            .get(phone_id)
            .is_some_and(|l| l.iter().any(|c| c.close_reason().is_none()))
    }

    fn phone(&self, phone_id: &str) -> Option<Arc<RemotePhone>> {
        lock(&self.current)
            .iter()
            .find(|p| p.phone_id == phone_id)
            .cloned()
    }

    // --- QUIC --------------------------------------------------------------

    async fn accept_loop(self: Arc<Self>, endpoint: quinn::Endpoint) {
        while let Some(incoming) = endpoint.accept().await {
            let from = incoming.remote_address();
            if !self.gate.admit_handshake(from) {
                incoming.ignore();
                continue;
            }
            let link = self.clone();
            tokio::spawn(async move {
                let connecting = match incoming.accept() {
                    Ok(c) => c,
                    Err(_) => {
                        link.gate.handshake_failed(from);
                        return;
                    }
                };
                match tokio::time::timeout(Duration::from_secs(10), connecting).await {
                    Ok(Ok(conn)) => link.on_connection(conn).await,
                    _ => link.gate.handshake_failed(from),
                }
            });
        }
    }

    fn peer_key(conn: &quinn::Connection) -> Option<[u8; 32]> {
        let certs = conn
            .peer_identity()?
            .downcast::<Vec<rustls::pki_types::CertificateDer<'static>>>()
            .ok()?;
        keys::key_from_spki(certs.first()?)
    }

    async fn on_connection(self: Arc<Self>, conn: quinn::Connection) {
        let Some(key) = Self::peer_key(&conn) else {
            conn.close(1u32.into(), b"");
            return;
        };
        let Some(phone_id) = self.keys.phone(&key) else {
            conn.close(1u32.into(), b"");
            return;
        };
        {
            let mut conns = lock(&self.conns);
            let list = conns.entry(phone_id.clone()).or_default();
            list.retain(|c| c.close_reason().is_none());
            if list.len() >= MAX_CONNS_PER_PHONE {
                conn.close(2u32.into(), b"too many connections");
                return;
            }
            list.push(conn.clone());
        }
        // Cut between the key check and now: close it.
        let Some(phone) = self
            .phone(&phone_id)
            .filter(|_| self.keys.phone(&key).is_some())
        else {
            self.disconnect(&phone_id);
            return;
        };
        let remote = canonical(conn.remote_address());
        let path = if remote.is_ipv6() {
            "ipv6"
        } else if lock(&self.found)
            .addrs
            .iter()
            .any(|(k, _)| *k == AddrKind::Mapped)
        {
            "mapped"
        } else {
            "punched"
        };
        let network = network_id(&phone.secret, remote);
        let (first, new_network) = self
            .phones
            .note_network(&phone_id, &network)
            .await
            .unwrap_or((false, false));
        self.log(
            Entry::new(system(), "phone.remote_connected", Outcome::Ok)
                .subject(phone_id.clone())
                .detail(json!({"path": path, "first": first, "new_network": new_network})),
        )
        .await;
        if first || new_network {
            self.app
                .notifier
                .publish_tray(crate::notifications::TrayNotification {
                    event_id: crate::ids::new_id("evt"),
                    title: format!("{} connected from outside your network", phone.name),
                    detail: Some(
                        "Turn its Remote access off in Refab if this was not you.".to_owned(),
                    ),
                    kind: crate::notifications::TrayKind::RemoteConnected,
                });
        }
        let Some((tls, router)) = self.serve.get().cloned() else {
            conn.close(1u32.into(), b"");
            return;
        };
        while let Ok((send, recv)) = conn.accept_bi().await {
            let (tls, router, phone_id) = (tls.clone(), router.clone(), phone_id.clone());
            tokio::spawn(serve_stream(tls, router, send, recv, phone_id));
        }
        {
            let mut conns = lock(&self.conns);
            if let Some(list) = conns.get_mut(&phone_id) {
                list.retain(|c| c.stable_id() != conn.stable_id());
                if list.is_empty() {
                    conns.remove(&phone_id);
                }
            }
        }
        self.log(
            Entry::new(system(), "phone.remote_disconnected", Outcome::Ok)
                .subject(phone_id)
                .detail(json!({"path": path})),
        )
        .await;
    }

    async fn log(&self, entry: Entry) {
        if let Err(e) = activity::record_alone(&self.app.db, entry).await {
            tracing::error!(error = %e, "could not log a remote link event");
        }
    }

    // --- Addresses ---------------------------------------------------------

    async fn discover_loop(
        self: Arc<Self>,
        socket: Arc<LinkSocket>,
        tap: Arc<StunTap>,
        servers: Vec<String>,
        portmap: Option<portmapper::Client>,
        port: u16,
    ) {
        loop {
            let mut addrs: Vec<(AddrKind, SocketAddr)> = Vec::new();
            let mut answers = Vec::new();
            if self.opts.discover {
                if let Some(v6) = global_ipv6().await {
                    addrs.push((AddrKind::Ipv6, SocketAddr::new(IpAddr::V6(v6), port)));
                }
                if let Some(mapped) = portmap
                    .as_ref()
                    .and_then(|p| *p.watch_external_address().borrow())
                {
                    addrs.push((AddrKind::Mapped, SocketAddr::V4(mapped)));
                }
                answers = stun_round(&socket, &tap, &servers).await;
                for a in &answers {
                    addrs.push((AddrKind::Ipv4, *a));
                }
            }
            for a in &self.opts.extra_addrs {
                addrs.push((AddrKind::Ipv4, *a));
            }
            let addrs = publishable(addrs, self.opts.accept_addr);
            let direct = addrs
                .iter()
                .any(|(k, _)| matches!(k, AddrKind::Ipv6 | AddrKind::Mapped));
            let nat = stun::nat_kind(&answers, direct);
            *lock(&self.found) = Found {
                addrs,
                nat: Some(nat),
            };
            tokio::time::sleep(if self.opts.discover {
                DISCOVER_EVERY
            } else {
                self.opts.poll_every
            })
            .await;
        }
    }

    fn now_s(&self) -> u64 {
        (self.opts.clock)() / 1000
    }

    async fn publish_loop(self: Arc<Self>, dht: Arc<dyn Rendezvous>) {
        // phone -> (hour, addresses, when) of the records published.
        let mut done: HashMap<(String, u64), (Vec<SocketAddr>, u64)> = HashMap::new();
        loop {
            let now = self.now_s();
            let addrs: Vec<SocketAddr> = lock(&self.found).addrs.iter().map(|(_, a)| *a).collect();
            let phones = lock(&self.current).clone();
            let ids: HashSet<String> = phones.iter().map(|p| p.phone_id.clone()).collect();
            done.retain(|(id, h), _| ids.contains(id) && *h + 1 >= hour(now));
            if !addrs.is_empty() {
                for p in &phones {
                    let h = hour(now);
                    let mut hours = vec![h];
                    if now % 3600 >= 3600 - 300 {
                        hours.push(h + 1);
                    }
                    for h in hours {
                        let due = done
                            .get(&(p.phone_id.clone(), h))
                            .is_none_or(|(a, at)| *a != addrs || now - at >= REPUBLISH_S);
                        if !due {
                            continue;
                        }
                        let record = PcRecord {
                            addrs: addrs.clone(),
                            at: now,
                        };
                        let txt = seal_pc(&p.secret.derive(), &record, random());
                        match dht.publish(pc_record_seed(&p.secret, h), txt).await {
                            Ok(()) => {
                                done.insert((p.phone_id.clone(), h), (addrs.clone(), now));
                            }
                            Err(_) => tracing::debug!("a PC record was not published"),
                        }
                    }
                }
            }
            tokio::time::sleep(self.opts.poll_every).await;
        }
    }

    async fn poll_loop(self: Arc<Self>, dht: Arc<dyn Rendezvous>, socket: Arc<LinkSocket>) {
        let mut seen = knock_records_seen();
        loop {
            self.refresh().await;
            let now = self.now_s();
            let m = slot(now);
            let phones = lock(&self.current).clone();
            let wanted: Vec<(Arc<RemotePhone>, u64)> = phones
                .iter()
                .flat_map(|p| [(p.clone(), m), (p.clone(), m.saturating_sub(1))])
                .collect();
            let found = lookup_all(dht.clone(), wanted).await;
            for (p, txt) in found {
                let Some(txt) = txt else { continue };
                let Ok(knock) =
                    open_knock_with(&p.secret.derive(), &txt, now, self.opts.accept_addr)
                else {
                    continue;
                };
                if !seen.check(knock.nonce, now) {
                    continue;
                }
                self.burst(p, knock, socket.clone());
            }
            tokio::time::sleep(self.opts.poll_every).await;
        }
    }

    /// Knock toward a phone that knocked: to at most 8 of its addresses,
    /// every 250 ms (4 a second each), for 15 s. At most one burst per
    /// phone at a time: a newer knock (the phone moved, or tries again)
    /// ends the one before.
    fn burst(&self, phone: Arc<RemotePhone>, knock: KnockRecord, socket: Arc<LinkSocket>) {
        let mut bursts = lock(&self.bursts);
        if let Some(before) = bursts.remove(&phone.phone_id) {
            before.abort();
        }
        let clock = self.opts.clock.clone();
        let targets: Vec<SocketAddr> = knock.addrs.into_iter().take(MAX_ADDRS).collect();
        let derived = phone.secret.derive();
        let task = tokio::spawn(async move {
            let rounds = BURST_FOR.as_millis() / BURST_EVERY.as_millis();
            for _ in 0..rounds {
                let now = clock() / 1000;
                for to in &targets {
                    let k = encode_knock(&derived, Direction::PcToPhone, slot(now), now, random());
                    let _ = socket.send_raw(*to, &k).await;
                }
                tokio::time::sleep(BURST_EVERY).await;
            }
        });
        bursts.insert(phone.phone_id.clone(), task.abort_handle());
    }
}

/// The nonces of the knock records acted on, each kept as long as its
/// record can be valid: `at` within 120 s of now either way, 240 s (R-04).
pub(crate) fn knock_records_seen() -> ReplayWindow {
    ReplayWindow::with_window(4096, 2 * refab_remote_link::KNOCK_RECORD_MAX_AGE_S)
}

/// The addresses the PC publishes, of those it found: only those a phone
/// accepts (`accept`: global unicast, [`refab_remote_link::is_global`]) with
/// a port, each once, at most [`MAX_ADDRS`]. A phone refuses a whole record
/// with one other address in it, and a router behind carrier NAT reports a
/// 100.64/10 "external" address, a STUN server may answer anything (R-04).
pub(crate) fn publishable(
    addrs: Vec<(AddrKind, SocketAddr)>,
    accept: fn(IpAddr) -> bool,
) -> Vec<(AddrKind, SocketAddr)> {
    let mut seen = HashSet::new();
    addrs
        .into_iter()
        .map(|(kind, a)| (kind, canonical(a)))
        .filter(|(_, a)| a.port() != 0 && accept(a.ip()) && seen.insert(*a))
        .take(MAX_ADDRS)
        .collect()
}

fn system() -> ActorRef {
    ActorRef {
        kind: "system",
        id: None,
    }
}

/// Look up each phone's knock record for each slot, at most
/// [`MAX_LOOKUPS`] at once.
async fn lookup_all(
    dht: Arc<dyn Rendezvous>,
    wanted: Vec<(Arc<RemotePhone>, u64)>,
) -> Vec<(Arc<RemotePhone>, Option<String>)> {
    futures_util::stream::iter(wanted)
        .map(move |(p, slot)| {
            let dht = dht.clone();
            async move {
                let txt = dht.resolve(knock_record_seed(&p.secret, slot)).await;
                (p, txt)
            }
        })
        .buffer_unordered(MAX_LOOKUPS)
        .collect()
        .await
}

/// One QUIC stream: the phone surface's TLS (its handshake cap), then
/// HTTP/1.1 (with upgrades, for the app socket) into the router, each
/// request marked as coming over the link from `phone_id`.
async fn serve_stream(
    tls: PhoneTls,
    router: Router,
    send: quinn::SendStream,
    recv: quinn::RecvStream,
    phone_id: String,
) {
    let io = tokio::io::join(recv, send);
    let Some(handshake) = tls.accept(io) else {
        return;
    };
    let Ok(stream) = handshake.await else {
        return;
    };
    let service =
        hyper::service::service_fn(move |mut req: hyper::Request<hyper::body::Incoming>| {
            let router = router.clone();
            let phone_id = phone_id.clone();
            async move {
                req.extensions_mut().insert(ConnectInfo(NO_PEER));
                req.extensions_mut().insert(Remote { phone_id });
                let res: Result<Response, Infallible> =
                    router.oneshot(req.map(axum::body::Body::new)).await;
                res
            }
        });
    let _ = hyper::server::conn::http1::Builder::new()
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades()
        .await;
}

/// The global IPv6 address the PC would send from (no packet is sent:
/// connecting a UDP socket only picks the source address).
async fn global_ipv6() -> Option<Ipv6Addr> {
    let s = tokio::net::UdpSocket::bind("[::]:0").await.ok()?;
    s.connect("[2001:4860:4860::8888]:53").await.ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V6(v6) if refab_remote_link::is_global(IpAddr::V6(v6)) => Some(v6),
        _ => None,
    }
}

/// Ask each STUN server once (IPv4); the mapped addresses that answered
/// within 3 s.
async fn stun_round(socket: &LinkSocket, tap: &StunTap, servers: &[String]) -> Vec<SocketAddr> {
    let mut targets = Vec::new();
    for s in servers {
        if let Ok(mut addrs) = tokio::net::lookup_host(s.as_str()).await
            && let Some(a) = addrs.find(SocketAddr::is_ipv4)
        {
            targets.push(a);
        }
    }
    if targets.is_empty() {
        return Vec::new();
    }
    let (tx, mut rx) = mpsc::channel(16);
    tap.expect(targets.clone(), tx);
    let mut pending: HashMap<SocketAddr, [u8; 12]> = HashMap::new();
    for t in &targets {
        let txid: [u8; 12] = random();
        if socket.send_raw(*t, &stun::request(txid)).await.is_ok() {
            pending.insert(*t, txid);
        }
    }
    let mut answers = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while !pending.is_empty() {
        let Ok(Some((from, msg))) = tokio::time::timeout_at(deadline, rx.recv()).await else {
            break;
        };
        if let Some(txid) = pending.get(&from)
            && let Some(mapped) = stun::mapped_address(&msg, txid)
        {
            pending.remove(&from);
            answers.push(canonical(mapped));
        }
    }
    answers
}

/// What `serve_bound` needs to make the link: kept with the listeners.
pub type Link = Arc<RemoteLink>;

#[cfg(test)]
mod tests;
