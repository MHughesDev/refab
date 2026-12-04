//! Where the server listens (CLAUDE.md rule 4, ADR-0028; safety policy,
//! "Two listeners").
//!
//! - **Loopback**: plain HTTP on 127.0.0.1 at `REFAB_LISTEN_ADDR`'s port,
//!   for the bridge, the tray and agents on the PC. It accepts the tray's
//!   credential and agent grant tokens, only from a loopback peer.
//! - **Local network**: HTTPS on `REFAB_LAN_ADDR` (a private-network
//!   address; unset means none) with the server's own certificate
//!   ([`tls`]), for phones. It accepts only phone credentials and the
//!   pairing request, and serves only `/healthz` and the `/v1/…` API: never
//!   the hub (`/devices/…`, `/hub`), the MCP endpoint, the bridge's file
//!   downloads or agents' one-time upload URLs.
//!
//! Neither ever binds `0.0.0.0`, `::`, a link-local, shared (100.64/10) or
//! public address. [`run`] is the server process: both listeners, the
//! per-listener verifiers, pairing and the supervision channel.
//!
//! The remote link (`crate::remote`, ADR-0055) is a second way into the
//! local-network listener's stack: its QUIC streams go through the same
//! [`tls::PhoneTls`] (one acceptor, one handshake cap) and the same router
//! with [`Side::Lan`]. It works whether or not the local-network listener
//! is on.

pub mod conns;
pub mod tls;

use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::serve::ListenerExt;
use axum::{Extension, Router};
use tokio::io::{AsyncBufRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::app_config::{AppConfig, bind_allowed};
use crate::auth::{Credentials, ListenerVerifier};
use crate::pairing::{Pairing, Phones};
use crate::remote::{RemoteLink, RemoteOptions};
use crate::state::AppState;
use crate::supervise::{self, BridgePairingCodes, Channel, Ready, TokenKeySource};
use conns::Connections;
use tls::{LanListener, PhoneTls, ServerCert};

/// The port the tray uses for the local-network listener.
pub const DEFAULT_LAN_PORT: u16 = 47101;

/// How long in-flight requests may take to finish at shutdown.
const DRAIN: Duration = Duration::from_secs(5);

/// Which listener a request came in on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// 127.0.0.1: the bridge, the tray, agents on the PC.
    Loopback,
    /// The private local network, over HTTPS: phones.
    Lan,
}

fn is_loopback(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => {
            v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
    }
}

/// May the local-network listener bind `ip`? Only a private-network address
/// (IPv4 10/8, 172.16/12, 192.168/16; IPv6 fc00::/7): never unspecified,
/// loopback, link-local, shared or public.
pub fn lan_allowed(ip: IpAddr) -> bool {
    bind_allowed(ip) && !is_loopback(ip)
}

/// Check the local-network listener's address.
pub fn check_lan_addr(addr: SocketAddr) -> Result<SocketAddr, String> {
    if lan_allowed(addr.ip()) {
        Ok(addr)
    } else {
        Err(format!(
            "refusing to listen for phones on {addr}: only a private-network address is \
             allowed, never all interfaces, loopback, link-local or a public address"
        ))
    }
}

/// The loopback listener's address: `REFAB_LISTEN_ADDR` if it is loopback,
/// else 127.0.0.1 at its port.
pub fn loopback_addr(listen_addr: SocketAddr) -> SocketAddr {
    if is_loopback(listen_addr.ip()) {
        listen_addr
    } else {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), listen_addr.port())
    }
}

/// `REFAB_LAN_ADDR` through `lookup`: none if unset or blank, else a checked
/// private-network address.
pub fn lan_addr_from_lookup(
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<SocketAddr>, String> {
    let Some(value) = lookup("REFAB_LAN_ADDR").filter(|v| !v.trim().is_empty()) else {
        return Ok(None);
    };
    let addr = value
        .trim()
        .parse::<SocketAddr>()
        .map_err(|_| format!("REFAB_LAN_ADDR is not an address:port: {value}"))?;
    check_lan_addr(addr).map(Some)
}

/// `REFAB_LAN_ADDR` from the environment.
pub fn lan_addr_from_env() -> Result<Option<SocketAddr>, String> {
    lan_addr_from_lookup(&|name| std::env::var(name).ok())
}

/// Is `path` served on the local-network listener? `/healthz` and `/v1/…`,
/// except the bridge's file downloads, agents' one-time upload URLs and
/// anything MCP. The hub (`/devices/…`, `/hub`) and every other path are
/// not.
pub fn served_on_lan(path: &str) -> bool {
    path == "/healthz"
        || (path.starts_with("/v1/")
            && !path.starts_with("/v1/bridge-files")
            && !path.starts_with("/v1/uploads")
            && !path.starts_with("/v1/mcp"))
}

async fn lan_paths_only(req: Request, next: Next) -> Response {
    if served_on_lan(req.uri().path()) {
        next.run(req).await
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

/// The router one listener serves: every route of `http::router`, with
/// that listener's verifier, the pairing service and the [`Side`]; on the
/// local network, only the paths [`served_on_lan`] allows.
pub fn app(
    side: Side,
    state: &AppState,
    hub: Option<&Arc<crate::hub::Hub>>,
    creds: Arc<Credentials>,
    pairing: Arc<Pairing>,
) -> Router {
    let mut state = state.clone();
    state.verifier = Arc::new(ListenerVerifier::new(side, creds));
    let router = match hub {
        // The hub's routes sit under the same LAN path filter, and the hub
        // also refuses any peer that is not loopback itself.
        Some(hub) => crate::router_with_hub(state, hub.clone()),
        None => crate::http::router(state),
    };
    for_side(side, router, pairing)
}

/// Serve `router` on the `side` listener: add the pairing service and the
/// side, and on the local network keep only the paths [`served_on_lan`]
/// allows (whatever routes later packages add).
pub fn for_side(side: Side, router: Router, pairing: Arc<Pairing>) -> Router {
    let router = router.layer(Extension(pairing)).layer(Extension(side));
    match side {
        Side::Loopback => router,
        Side::Lan => router.layer(middleware::from_fn(lan_paths_only)),
    }
}

/// Bind the loopback listener.
pub async fn bind_loopback(listen_addr: SocketAddr) -> Result<TcpListener, String> {
    crate::listen(loopback_addr(listen_addr)).await
}

/// Bind the local-network listener on `addr`, checked.
pub async fn bind_lan(
    addr: SocketAddr,
    cert: &ServerCert,
    conns: Arc<Connections>,
) -> Result<LanListener, String> {
    let addr = check_lan_addr(addr)?;
    let tls = PhoneTls::new(cert.server_config()?, tls::MAX_HANDSHAKES);
    bind_lan_unchecked(addr, tls, conns).await
}

/// Bind TLS on `addr` without the address check (tests use loopback).
pub(crate) async fn bind_lan_unchecked(
    addr: SocketAddr,
    tls: PhoneTls,
    conns: Arc<Connections>,
) -> Result<LanListener, String> {
    let tcp = TcpListener::bind(addr)
        .await
        .map_err(|e| format!("cannot listen for phones on {addr}: {e}"))?;
    LanListener::with_tls(tcp, tls, conns).map_err(|e| e.to_string())
}

/// How the server process runs.
pub struct ServerOptions {
    /// The local-network listener's address (`REFAB_LAN_ADDR`), if any.
    pub lan_addr: Option<SocketAddr>,
    /// Open the supervision channel and issue a tray credential.
    pub supervised: bool,
    /// The approval-token key set for `ready`.
    pub token_keys: Arc<dyn TokenKeySource>,
    /// Bridge pairing codes on request.
    pub bridge_codes: Arc<dyn BridgePairingCodes>,
}

/// The server's pieces once its listeners are bound.
pub(crate) struct Bound {
    pub state: AppState,
    pub cert: ServerCert,
    pub loopback: TcpListener,
    pub lan: Option<LanListener>,
    pub pairing: Arc<Pairing>,
    /// The Device Hub, served on loopback only (none in some tests).
    pub hub: Option<Arc<crate::hub::Hub>>,
    /// The phone surface's TLS, shared by the local-network listener and
    /// the remote link.
    pub tls: PhoneTls,
    /// The remote link (off until a person turns it on).
    pub remote: Arc<RemoteLink>,
}

pub(crate) async fn bind_all(
    config: &AppConfig,
    state: AppState,
    lan_addr: Option<SocketAddr>,
    check_lan: bool,
) -> Result<Bound, String> {
    bind_all_with(config, state, lan_addr, check_lan, RemoteOptions::default()).await
}

/// [`bind_all`] with the remote link's options (tests run it on loopback
/// with an in-memory DHT).
pub(crate) async fn bind_all_with(
    config: &AppConfig,
    state: AppState,
    lan_addr: Option<SocketAddr>,
    check_lan: bool,
    remote: RemoteOptions,
) -> Result<Bound, String> {
    let cert = ServerCert::load_or_create(&*state.secrets).await?;
    let tls = PhoneTls::new(cert.server_config()?, tls::MAX_HANDSHAKES);
    let conns = Arc::new(Connections::default());
    let phones = Arc::new(Phones::new(
        state.secrets.clone(),
        state.clock.clone(),
        conns.clone(),
    ));
    let loopback = bind_loopback(config.listen_addr).await?;
    let lan = match lan_addr {
        Some(addr) if check_lan => {
            Some(bind_lan_unchecked(check_lan_addr(addr)?, tls.clone(), conns).await?)
        }
        Some(addr) => Some(bind_lan_unchecked(addr, tls.clone(), conns).await?),
        None => None,
    };
    let remote = RemoteLink::new(&state, phones.clone(), remote).await?;
    let lan_local = lan
        .as_ref()
        .map(axum::serve::Listener::local_addr)
        .transpose()
        .map_err(|e| e.to_string())?;
    let pairing = Arc::new(Pairing::new(
        state.clock.clone(),
        phones,
        lan_local,
        cert.fingerprint().to_owned(),
    ));
    pairing.set_remote(remote.clone());
    Ok(Bound {
        state,
        cert,
        loopback,
        lan,
        pairing,
        hub: None,
        tls,
        remote,
    })
}

async fn stopped(mut rx: watch::Receiver<bool>) {
    let _ = rx.wait_for(|stop| *stop).await;
}

/// Run the server process until `stop` completes, the tray closes the
/// supervision channel or asks it to stop. `input` and `output` are the
/// channel (standard input and output in production); unsupervised, they
/// are not touched.
pub async fn run<I, O>(
    config: &AppConfig,
    state: AppState,
    hub: Arc<crate::hub::Hub>,
    opts: ServerOptions,
    input: I,
    output: O,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<(), String>
where
    I: AsyncBufRead + Unpin + Send + 'static,
    O: AsyncWrite + Unpin + Send + 'static,
{
    let mut bound = bind_all(config, state, opts.lan_addr, true).await?;
    bound.hub = Some(hub);
    serve_bound(bound, opts, input, output, stop).await
}

/// [`run`], but the local-network listener is bound on `opts.lan_addr`
/// without the private-address check, so the end-to-end tests (M1-12) can
/// bind it on loopback: a CI machine has no known private address, as in
/// this module's own tests. Only with the `test-support` feature, never in
/// a normal build; everything else is exactly [`run`].
#[cfg(feature = "test-support")]
pub async fn run_with_unchecked_lan<I, O>(
    config: &AppConfig,
    state: AppState,
    hub: Arc<crate::hub::Hub>,
    opts: ServerOptions,
    input: I,
    output: O,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<(), String>
where
    I: AsyncBufRead + Unpin + Send + 'static,
    O: AsyncWrite + Unpin + Send + 'static,
{
    run_with_unchecked_lan_and_remote(
        config,
        state,
        hub,
        opts,
        RemoteOptions::default(),
        input,
        output,
        stop,
    )
    .await
}

/// [`run_with_unchecked_lan`] with the remote link's options, so the
/// end-to-end tests can run it on loopback with an in-memory DHT and the
/// phone's own library (`refab-link-mobile`) as the client. Only with the
/// `test-support` feature.
#[cfg(feature = "test-support")]
#[allow(clippy::too_many_arguments)]
pub async fn run_with_unchecked_lan_and_remote<I, O>(
    config: &AppConfig,
    state: AppState,
    hub: Arc<crate::hub::Hub>,
    opts: ServerOptions,
    remote: RemoteOptions,
    input: I,
    output: O,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<(), String>
where
    I: AsyncBufRead + Unpin + Send + 'static,
    O: AsyncWrite + Unpin + Send + 'static,
{
    let mut bound = bind_all_with(config, state, opts.lan_addr, false, remote).await?;
    bound.hub = Some(hub);
    serve_bound(bound, opts, input, output, stop).await
}

pub(crate) async fn serve_bound<I, O>(
    bound: Bound,
    opts: ServerOptions,
    input: I,
    output: O,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<(), String>
where
    I: AsyncBufRead + Unpin + Send + 'static,
    O: AsyncWrite + Unpin + Send + 'static,
{
    let Bound {
        state,
        cert,
        loopback,
        lan,
        pairing,
        hub,
        tls,
        remote,
    } = bound;
    let phones = pairing.phones().clone();
    let (creds, tray) = if opts.supervised {
        let (creds, tray) = Credentials::with_tray(phones, state.secrets.clone());
        (creds, Some(tray))
    } else {
        (Credentials::new(phones, state.secrets.clone()), None)
    };
    let creds = Arc::new(creds);
    let loopback_local = loopback.local_addr().map_err(|e| e.to_string())?;
    // Refab's own listeners are never a network printer (ADR-0045).
    crate::fleet::network::set_own_listeners(
        std::iter::once(loopback_local)
            .chain(pairing.lan_addr())
            .collect(),
    );
    let (stop_tx, stop_rx) = watch::channel(false);
    let stop_tx = Arc::new(stop_tx);

    // Tell the tray, before anything is served.
    if let Some(tray_credential) = tray {
        let channel = Arc::new(Channel::new(output));
        let ready = Ready {
            loopback: loopback_local,
            lan: pairing.lan_addr(),
            cert_fingerprint: cert.fingerprint().to_owned(),
            tray_credential,
            token_keys: opts.token_keys.token_keys().await?,
        };
        channel
            .send(&ready.message())
            .await
            .map_err(|e| format!("cannot write to the supervision channel: {e}"))?;
        let codes = opts.bridge_codes.clone();
        let tx = stop_tx.clone();
        tokio::spawn(async move {
            let end = supervise::serve(input, channel, codes).await;
            tracing::info!(?end, "the supervision channel ended; stopping");
            let _ = tx.send(true);
        });
    }

    let mut servers = Vec::new();
    let loopback_app = app(
        Side::Loopback,
        &state,
        hub.as_ref(),
        creds.clone(),
        pairing.clone(),
    );
    servers.push(tokio::spawn(
        axum::serve(
            loopback,
            loopback_app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(stopped(stop_rx.clone()))
        .into_future(),
    ));
    tracing::info!(addr = %loopback_local, "refab-api listening on loopback");
    // The remote link serves the local-network listener's router, and
    // starts now if a person left it on.
    remote.attach(
        tls,
        app(
            Side::Lan,
            &state,
            hub.as_ref(),
            creds.clone(),
            pairing.clone(),
        ),
    );
    remote.resume().await;
    if let Some(lan) = lan {
        let lan_app = app(Side::Lan, &state, hub.as_ref(), creds, pairing.clone());
        tracing::info!(addr = ?pairing.lan_addr(), "refab-api listening for phones");
        servers.push(tokio::spawn(
            axum::serve(
                lan.tap_io(|_| ()),
                lan_app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(stopped(stop_rx.clone()))
            .into_future(),
        ));
    }

    tokio::select! {
        () = stop => {}
        () = stopped(stop_rx.clone()) => {}
    }
    let _ = stop_tx.send(true);
    // Quitting closes the link and removes the router mapping (its setting
    // stays as the person left it).
    remote.shutdown().await;
    for server in servers {
        let abort = server.abort_handle();
        if tokio::time::timeout(DRAIN, server).await.is_err() {
            abort.abort();
        }
    }
    state.db.close().await;
    Ok(())
}

#[cfg(test)]
pub(crate) mod testing;

#[cfg(test)]
pub(crate) mod tests;
