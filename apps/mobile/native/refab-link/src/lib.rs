//! The phone's side of the remote link (ADR-0055, `docs/specs/remote-link.md`,
//! "The phone"): learn the phone's public addresses by STUN, find the PC's
//! record in the DHT, publish a knock, then knock and try QUIC to every PC
//! address (IPv6 first) every 250 ms for up to 15 s; the first handshake
//! wins. While it runs, a TCP listener on `127.0.0.1:<port>` turns each
//! connection the app's pinned HTTPS client opens into one QUIC stream to
//! the PC, so the HTTPS (its pin, the device credential) is exactly what it
//! is on the local network.
//!
//! Secrets (the link secret `S`, the phone's link key) live in zeroizing
//! types, are never logged and never appear in an error. Nothing here logs.
//!
//! Kotlin reaches it through [`android`] (JNI, ADR-0056).

mod android;
mod keys;
mod rendezvous;
mod socket;
mod stun;
mod tls;

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use quinn::{Connection, Endpoint, EndpointConfig, TokioRuntime, TransportConfig, VarInt};
use refab_remote_link::{
    Derived, Direction, KnockRecord, LinkSecret, PcRecord, encode_knock, hour, is_global,
    knock_record_seed, open_pc_with, pc_record_seed, seal_knock, slot,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Runtime;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio::time::Instant;
use zeroize::Zeroizing;

pub use keys::{LinkKey, spki};
pub use rendezvous::{BoxFuture, DhtRendezvous, MemoryRendezvous, Rendezvous};
pub use socket::{Filter, FilteredSocket, PhoneFilter, bind_any, canonical};
pub use tls::{SERVER_NAME, client_config, server_config};

use keys::random_bytes;

/// What the app gives [`Link::start`], from its secure storage.
pub struct LinkConfig {
    /// The PC's Ed25519 link public key (`pc_link_key` from pairing).
    pub pc_link_key: [u8; 32],
    /// The phone's own link key.
    pub phone_key: LinkKey,
    /// The link secret `S` (`link_secret` from pairing).
    pub secret: LinkSecret,
    /// STUN servers, `host:port`.
    pub stun_servers: Vec<String>,
}

impl std::fmt::Debug for LinkConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LinkConfig(..)")
    }
}

/// The STUN servers the app uses (the PC's defaults, remote-link.md).
pub const DEFAULT_STUN_SERVERS: [&str; 2] = ["stun.cloudflare.com:3478", "stun.l.google.com:19302"];

/// How the link finds the PC, and its timing.
pub struct Options {
    /// Where records meet.
    pub rendezvous: Arc<dyn Rendezvous>,
    /// Which addresses a PC record may carry: [`is_global`] on a phone; the
    /// tests on loopback accept any.
    pub accept_address: fn(IpAddr) -> bool,
    /// How long STUN answers are waited for.
    pub stun_wait: Duration,
    /// How long one DHT lookup may take.
    pub lookup_wait: Duration,
    /// How long knocks and handshakes are tried (15 s).
    pub attempt_for: Duration,
    /// How often knocks are sent (250 ms).
    pub knock_every: Duration,
}

impl Options {
    /// The spec's timing, global addresses only.
    pub fn new(rendezvous: Arc<dyn Rendezvous>) -> Self {
        Options {
            rendezvous,
            accept_address: is_global,
            stun_wait: Duration::from_millis(1500),
            lookup_wait: Duration::from_secs(8),
            attempt_for: Duration::from_secs(15),
            knock_every: Duration::from_millis(250),
        }
    }
}

/// How the connection reaches the PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathKind {
    /// To a global IPv6 address of the PC.
    Ipv6,
    /// To a public IPv4 address (a mapped port or a punched hole).
    Ipv4,
}

/// What the link is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkState {
    /// Started, no connection yet or the last one closed.
    Idle,
    /// Looking up the PC and knocking.
    Connecting,
    /// A QUIC connection to the PC is up.
    Connected(PathKind),
    /// No path worked within 15 s.
    Unreachable,
}

impl LinkState {
    /// As the JSON the Expo module returns: `{"state": "idle" | "connecting"
    /// | "connected" | "unreachable", "path"?: "ipv6" | "ipv4"}`.
    pub fn to_json(self) -> String {
        match self {
            LinkState::Idle => r#"{"state":"idle"}"#.into(),
            LinkState::Connecting => r#"{"state":"connecting"}"#.into(),
            LinkState::Connected(PathKind::Ipv6) => r#"{"state":"connected","path":"ipv6"}"#.into(),
            LinkState::Connected(PathKind::Ipv4) => r#"{"state":"connected","path":"ipv4"}"#.into(),
            LinkState::Unreachable => r#"{"state":"unreachable"}"#.into(),
        }
    }
}

/// QUIC idle timeout (remote-link.md, "QUIC").
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// Keep-alives while the app is in the foreground.
const KEEP_ALIVE: Duration = Duration::from_secs(20);
/// How long a local connection has to send the link token.
pub const TOKEN_WAIT: Duration = Duration::from_secs(2);
/// Local connections carried at once; more are closed on accept.
pub const MAX_LOCAL_CONNECTIONS: usize = 16;

/// The per-start secret every local connection sends first, so that other
/// apps on the phone cannot use the loopback port. In memory only.
pub struct LinkToken(Zeroizing<[u8; 32]>);

impl LinkToken {
    fn generate() -> LinkToken {
        LinkToken(Zeroizing::new(random_bytes()))
    }

    /// The 32 bytes, for the app's HTTPS client.
    pub fn bytes(&self) -> &[u8; 32] {
        &self.0
    }

    fn matches(&self, got: &[u8; 32]) -> bool {
        bool::from(subtle::ConstantTimeEq::ct_eq(&self.0[..], &got[..]))
    }
}

impl std::fmt::Debug for LinkToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LinkToken(..)")
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

struct Shared {
    secret: LinkSecret,
    derived: Derived,
    stun_servers: Vec<String>,
    options: Options,
    endpoint: Endpoint,
    client: quinn::ClientConfig,
    filter: Arc<PhoneFilter>,
    socket: Mutex<Arc<FilteredSocket<PhoneFilter>>>,
    state: watch::Sender<LinkState>,
    conn: tokio::sync::Mutex<Option<Connection>>,
    stun_once: tokio::sync::Mutex<()>,
}

impl Shared {
    fn socket(&self) -> Arc<FilteredSocket<PhoneFilter>> {
        lock(&self.socket).clone()
    }

    /// STUN: the phone's public addresses as the servers see them.
    async fn discover(&self) -> Vec<SocketAddr> {
        let _one = self.stun_once.lock().await;
        let socket = self.socket();
        self.filter.take_stun();
        for server in &self.stun_servers {
            let Ok(Ok(resolved)) = tokio::time::timeout(
                self.options.stun_wait,
                tokio::net::lookup_host(server.as_str()),
            )
            .await
            else {
                continue;
            };
            let resolved: Vec<SocketAddr> = resolved.collect();
            let v4 = resolved.iter().find(|a| a.is_ipv4());
            let v6 = resolved.iter().find(|a| a.is_ipv6());
            for &addr in v4.into_iter().chain(v6) {
                if socket.destination(addr).is_none() {
                    continue;
                }
                let txid: [u8; 12] = random_bytes();
                self.filter.expect_stun(txid, addr);
                socket.send_raw(addr, &stun::request(txid));
            }
        }
        let deadline = Instant::now() + self.options.stun_wait;
        loop {
            let answered = self.filter.stun_answered.notified();
            tokio::pin!(answered);
            answered.as_mut().enable();
            if self.filter.stun_pending() == 0 {
                break;
            }
            if tokio::time::timeout_at(deadline, answered).await.is_err() {
                break;
            }
        }
        let accept = self.options.accept_address;
        let mut own: Vec<SocketAddr> = self
            .filter
            .take_stun()
            .into_iter()
            .filter(|a| accept(a.ip()) && a.port() != 0)
            .collect();
        own.sort();
        own.dedup();
        own.truncate(refab_remote_link::MAX_ADDRS);
        own
    }

    /// The PC's record for hour `h`, else `h - 1`.
    async fn lookup_pc(&self, now: u64) -> Option<PcRecord> {
        let h = hour(now);
        for hh in [Some(h), h.checked_sub(1)].into_iter().flatten() {
            let seed = Zeroizing::new(pc_record_seed(&self.secret, hh));
            let found = tokio::time::timeout(
                self.options.lookup_wait,
                self.options.rendezvous.lookup(&seed),
            )
            .await;
            if let Ok(Some(value)) = found
                && let Ok(record) =
                    open_pc_with(&self.derived, &value, now, self.options.accept_address)
            {
                return Some(record);
            }
        }
        None
    }

    /// One datagram knock to each address, each with a fresh nonce.
    fn knock(&self, addrs: &[SocketAddr]) {
        let socket = self.socket();
        let now = unix_now();
        for &a in addrs {
            let datagram = encode_knock(
                &self.derived,
                Direction::PhoneToPc,
                slot(now),
                now,
                random_bytes(),
            );
            socket.send_raw(a, &datagram);
        }
    }

    /// One attempt to reach the PC (remote-link.md, "Connecting").
    async fn connect(self: &Arc<Self>) -> Option<(Connection, PathKind)> {
        let now = unix_now();
        let own = self.discover().await;
        let pc = self.lookup_pc(now).await?;

        let seed = Zeroizing::new(knock_record_seed(&self.secret, slot(now)));
        let knock = KnockRecord {
            addrs: own,
            nonce: random_bytes(),
            at: now,
        };
        let value = seal_knock(&self.derived, &knock, random_bytes());
        let me = self.clone();
        tokio::spawn(async move { me.options.rendezvous.publish(&seed, value).await });

        let mut addrs = pc.addrs;
        addrs.sort_by_key(|a| (!a.is_ipv6(), *a));
        addrs.dedup();
        let socket = self.socket();
        addrs.retain(|a| socket.destination(*a).is_some());
        if addrs.is_empty() {
            return None;
        }
        self.filter.set_tried(&addrs);

        let deadline = Instant::now() + self.options.attempt_for;
        self.knock(&addrs);
        let mut attempts = JoinSet::new();
        for &a in &addrs {
            if let Ok(connecting) = self
                .endpoint
                .connect_with(self.client.clone(), a, SERVER_NAME)
            {
                attempts.spawn(async move { connecting.await.ok().map(|c| (c, a)) });
            }
        }
        if attempts.is_empty() {
            return None;
        }
        let mut ticks = tokio::time::interval_at(
            Instant::now() + self.options.knock_every,
            self.options.knock_every,
        );
        loop {
            tokio::select! {
                () = tokio::time::sleep_until(deadline) => return None,
                _ = ticks.tick() => self.knock(&addrs),
                joined = attempts.join_next() => {
                    if let Some(Ok(Some((conn, a)))) = joined {
                        // The first handshake wins; dropping the set drops the others.
                        return Some((conn, if a.is_ipv6() { PathKind::Ipv6 } else { PathKind::Ipv4 }));
                    }
                    if attempts.is_empty() {
                        return None;
                    }
                }
            }
        }
    }

    /// The connection, made now if there is none. Concurrent callers wait
    /// for the same attempt.
    async fn connection(self: &Arc<Self>) -> Option<Connection> {
        let mut current = self.conn.lock().await;
        if let Some(c) = current.as_ref() {
            if c.close_reason().is_none() {
                return Some(c.clone());
            }
            *current = None;
        }
        self.state.send_replace(LinkState::Connecting);
        match self.connect().await {
            Some((conn, path)) => {
                self.state.send_replace(LinkState::Connected(path));
                *current = Some(conn.clone());
                let me = self.clone();
                let watched = conn.clone();
                tokio::spawn(async move {
                    watched.closed().await;
                    let mut current = me.conn.lock().await;
                    if current
                        .as_ref()
                        .is_some_and(|c| c.stable_id() == watched.stable_id())
                    {
                        *current = None;
                        me.state.send_replace(LinkState::Idle);
                    }
                });
                Some(conn)
            }
            None => {
                self.state.send_replace(LinkState::Unreachable);
                None
            }
        }
    }

    /// One local TCP connection as one QUIC stream, both ways, until both close.
    /// Nothing is forwarded, and no stream opened, until the connection has
    /// sent the link token as its first 32 bytes within [`TOKEN_WAIT`].
    async fn carry(self: Arc<Self>, mut tcp: TcpStream, token: Arc<LinkToken>) {
        let mut got = Zeroizing::new([0u8; 32]);
        let read = tokio::time::timeout(TOKEN_WAIT, tcp.read_exact(&mut got[..])).await;
        if !matches!(read, Ok(Ok(_))) || !token.matches(&got) {
            return;
        }
        drop(got);
        let Some(conn) = self.connection().await else {
            return;
        };
        let Ok((mut send, mut recv)) = conn.open_bi().await else {
            return;
        };
        let _ = tcp.set_nodelay(true);
        let (mut from_app, mut to_app) = tcp.into_split();
        let up = async {
            let _ = tokio::io::copy(&mut from_app, &mut send).await;
            let _ = send.finish();
        };
        let down = async {
            let _ = tokio::io::copy(&mut recv, &mut to_app).await;
            let _ = to_app.shutdown().await;
        };
        tokio::join!(up, down);
    }
}

/// A started link. Dropping it stops it.
pub struct Link {
    runtime: Option<Runtime>,
    shared: Arc<Shared>,
    port: u16,
    token: Arc<LinkToken>,
}

impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Link")
            .field("port", &self.port)
            .finish_non_exhaustive()
    }
}

impl Link {
    /// Start: bind the UDP socket and the loopback listener, begin
    /// connecting at once. Returns when the listener is up.
    pub fn start(config: LinkConfig, options: Options) -> io::Result<Link> {
        Self::start_with(config, |_| Some(options))
    }

    /// [`Link::start`] with options made inside the link's runtime (the
    /// DHT client is built there).
    pub fn start_with(
        config: LinkConfig,
        options: impl FnOnce(&Runtime) -> Option<Options>,
    ) -> io::Result<Link> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("refab-link")
            .enable_all()
            .build()?;
        let options =
            options(&runtime).ok_or_else(|| io::Error::other("the DHT client did not start"))?;
        let tls = client_config(&config.phone_key, &config.pc_link_key)
            .map_err(|_| io::Error::other("link keys"))?;
        let quic = quinn::crypto::rustls::QuicClientConfig::try_from(tls)
            .map_err(|_| io::Error::other("link keys"))?;
        let mut transport = TransportConfig::default();
        transport
            .max_idle_timeout(Some(
                IDLE_TIMEOUT
                    .try_into()
                    .map_err(|_| io::Error::other("timeout"))?,
            ))
            .keep_alive_interval(Some(KEEP_ALIVE))
            .initial_rtt(Duration::from_millis(200))
            .max_concurrent_uni_streams(VarInt::from_u32(0));
        let mut client = quinn::ClientConfig::new(Arc::new(quic));
        client.transport_config(Arc::new(transport));

        let (shared, listener) = runtime.block_on(async {
            let filter = Arc::new(PhoneFilter::default());
            let socket = FilteredSocket::new(bind_any()?, filter.clone(), &TokioRuntime)?;
            let endpoint = Endpoint::new_with_abstract_socket(
                EndpointConfig::default(),
                None,
                socket.clone(),
                Arc::new(TokioRuntime),
            )?;
            let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await?;
            let derived = config.secret.derive();
            let shared = Arc::new(Shared {
                secret: config.secret,
                derived,
                stun_servers: config.stun_servers,
                options,
                endpoint,
                client,
                filter,
                socket: Mutex::new(socket),
                state: watch::Sender::new(LinkState::Idle),
                conn: tokio::sync::Mutex::new(None),
                stun_once: tokio::sync::Mutex::new(()),
            });
            Ok::<_, io::Error>((shared, listener))
        })?;
        let port = listener.local_addr()?.port();

        let token = Arc::new(LinkToken::generate());
        let accepting = shared.clone();
        let gate = token.clone();
        let slots = Arc::new(tokio::sync::Semaphore::new(MAX_LOCAL_CONNECTIONS));
        runtime.spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                // Over the cap: closed at once (dropped).
                let Ok(slot) = slots.clone().try_acquire_owned() else {
                    continue;
                };
                let carried = accepting.clone().carry(tcp, gate.clone());
                tokio::spawn(async move {
                    carried.await;
                    drop(slot);
                });
            }
        });
        let first = shared.clone();
        runtime.spawn(async move {
            let _ = first.connection().await;
        });
        Ok(Link {
            runtime: Some(runtime),
            shared,
            port,
            token,
        })
    }

    /// The loopback port the app's HTTPS client connects to.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The token every connection to [`Link::port`] sends first.
    pub fn token(&self) -> &LinkToken {
        &self.token
    }

    /// What the link is doing.
    pub fn status(&self) -> LinkState {
        *self.shared.state.borrow()
    }

    /// A handle that waits for state changes without holding the link.
    pub fn watcher(&self) -> Watcher {
        Watcher {
            rx: self.shared.state.subscribe(),
            handle: self.runtime.as_ref().map(|r| r.handle().clone()),
        }
    }

    /// Wait until the state satisfies `done` or `timeout` passes.
    pub fn wait_for(&self, timeout: Duration, done: impl Fn(LinkState) -> bool) -> LinkState {
        self.watcher().wait(timeout, done)
    }

    /// The phone's network changed: a new socket, which knocks first (the
    /// PC lets QUIC in only from a source address that knocked), then QUIC
    /// migrates the connection to it; and STUN again.
    pub fn network_changed(&self) {
        let Some(rt) = self.runtime.as_ref() else {
            return;
        };
        let shared = self.shared.clone();
        rt.spawn(async move {
            if let Ok(std_socket) = bind_any()
                && let Ok(socket) =
                    FilteredSocket::new(std_socket, shared.filter.clone(), &TokioRuntime)
            {
                let pc = shared.filter.tried();
                let old = std::mem::replace(&mut *lock(&shared.socket), socket.clone());
                shared.knock(&pc);
                if shared.endpoint.rebind_abstract(socket).is_err() {
                    *lock(&shared.socket) = old;
                }
                // A few more, in case the first ones were lost.
                for _ in 0..3 {
                    tokio::time::sleep(shared.options.knock_every).await;
                    shared.knock(&pc);
                }
            }
            shared.discover().await;
        });
    }

    /// Stop: close the connection and the listener, end every task.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        if let Some(rt) = self.runtime.take() {
            self.shared.endpoint.close(VarInt::from_u32(0), b"");
            self.shared.state.send_replace(LinkState::Idle);
            rt.shutdown_background();
        }
    }
}

/// Waits for the link's state (the JNI layer's `awaitSettled`, tests).
pub struct Watcher {
    rx: watch::Receiver<LinkState>,
    handle: Option<tokio::runtime::Handle>,
}

impl Watcher {
    /// Block until the state satisfies `done` or `timeout` passes; the state then.
    pub fn wait(mut self, timeout: Duration, done: impl Fn(LinkState) -> bool) -> LinkState {
        if let Some(handle) = self.handle.take() {
            let rx = &mut self.rx;
            handle.block_on(async {
                let _ = tokio::time::timeout(timeout, rx.wait_for(|s| done(*s))).await;
            });
        }
        *self.rx.borrow()
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests;
