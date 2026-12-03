//! Network printers (ADR-0045): the add check with its key, identity at
//! the stored address, discovery that never sweeps, the one-shot mDNS
//! socket, and the address rules at connection. The printer is the fake
//! Moonraker over in-memory transports; the mDNS and address tests use real
//! sockets on 127.0.0.1 only.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use refab_driver::transport::memory::MemoryRequestTransport;
use refab_driver::transport::{Request, RequestTransport, Response};
use refab_driver::{PrinterDriver, TokioClock, TransportError, async_trait};
use refab_driver_moonraker::sim::{FakeMoonraker, FakeMoonrakerConfig};
use refab_driver_moonraker::{MoonrakerConfig, MoonrakerDriver, identify};
use refab_protocol::commands::{
    Connection, DiscoveryProbe, PrinterAdd, PrinterUpdate, SetTemperature,
};
use refab_protocol::events::{
    DiscoverySource, Heater, PrinterDiscovered, PrinterState, TransportKind,
};
use refab_protocol::{
    BridgeBody, CommandBody, DriverName, Outcome, PrinterId, RejectReason, Secret,
};

use super::Harness;
use crate::drivers::{DriverFactory, Identified, ServiceFound, StandardDrivers};
use crate::network::{self, NetFailure, code, mdns};
use crate::registry::{PrinterConfig, PrinterRecord, Registry};

const KEY: &str = "m00nr4ker-api-key-5ecret";
/// The identity of every fake Moonraker (its system_info fixture).
const SIM_IDENTITY: &str = "cpu:10000000a1b2c3d4";

/// Adds the key header to each request, as the real HTTP transport does.
struct WithKey {
    inner: MemoryRequestTransport,
    key: Option<String>,
}

#[async_trait]
impl RequestTransport for WithKey {
    async fn send(&self, request: Request) -> Result<Response, TransportError> {
        let request = match &self.key {
            Some(k) => request.header("X-Api-Key", k.clone()),
            None => request,
        };
        self.inner.send(request).await
    }
}

/// `moonraker` printers on one fake Moonraker; records every address the
/// bridge identified and every driver it built.
pub(crate) struct SimNet {
    pub(crate) sim: FakeMoonraker,
    pub(crate) found: Vec<ServiceFound>,
    pub(crate) identified: Mutex<Vec<String>>,
    pub(crate) created: Mutex<Vec<PrinterConfig>>,
}

impl SimNet {
    pub(crate) fn new(api_key: Option<&str>) -> Self {
        SimNet {
            sim: FakeMoonraker::new(FakeMoonrakerConfig {
                api_key: api_key.map(str::to_owned),
                ..FakeMoonrakerConfig::default()
            }),
            found: Vec::new(),
            identified: Mutex::new(Vec::new()),
            created: Mutex::new(Vec::new()),
        }
    }

    fn identified(&self) -> Vec<String> {
        self.identified.lock().unwrap().clone()
    }
}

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
        let Connection::Network { host, .. } = &config.connection else {
            return Err("moonraker needs a network connection".into());
        };
        network::check_address(host, 7125).map_err(|e| e.to_string())?;
        self.created.lock().unwrap().push(config.clone());
        let (http, ws, _cable) = self.sim.wire();
        let key = access_code.map(|c| c.expose().to_owned());
        let driver = MoonrakerDriver::new(
            Box::new(WithKey {
                inner: http,
                key: key.clone(),
            }),
            Box::new(ws),
            TokioClock::shared(),
            MoonrakerConfig::default(),
        )
        .with_api_key_sent(key.is_some());
        Ok(crate::drivers::moonraker_driver(config, driver))
    }

    fn discover(&self) -> Vec<PrinterDiscovered> {
        Vec::new()
    }

    fn network_drivers(&self) -> Vec<DriverName> {
        vec![DriverName::parse("moonraker").unwrap()]
    }

    fn default_port(&self, _driver: &DriverName, _tls: bool) -> Option<u16> {
        Some(7125)
    }

    fn identify(
        &self,
        _driver: &DriverName,
        host: &str,
        port: u16,
        _tls: bool,
    ) -> BoxFuture<'static, Result<Identified, NetFailure>> {
        self.identified
            .lock()
            .unwrap()
            .push(network::address(host, port));
        let (http, _ws, _cable) = self.sim.wire();
        async move {
            let found = identify(&http, &TokioClock::shared(), Duration::from_secs(2))
                .await
                .map_err(|e| NetFailure::new(network::failure_code(&e), e.to_string()))?;
            Ok(Identified {
                needs_key: found.needs_key,
                identity: found.identity,
                name: found.hostname,
                model: None,
            })
        }
        .boxed()
    }

    fn browse(&self, _networks: &[String]) -> BoxFuture<'static, Vec<ServiceFound>> {
        let found = self.found.clone();
        async move { found }.boxed()
    }
}

fn moonraker_add(host: &str, key: Option<&str>, discovery_key: String) -> PrinterAdd {
    PrinterAdd {
        name: "Voron".into(),
        driver: DriverName::parse("moonraker").unwrap(),
        connection: Connection::Network {
            host: host.into(),
            port: None,
            tls: false,
        },
        access_code: key.map(Secret::new),
        discovery_key: Some(discovery_key),
    }
}

fn sim_key() -> String {
    network::discovery_key("moonraker", Some(SIM_IDENTITY), "192.168.1.50", 7125)
}

/// Send `body` for the harness printer; the result.
async fn run(h: &mut Harness, body: CommandBody) -> Outcome {
    let command = h.cmd(body);
    let id = command.id().clone();
    Harness::accepted(&h.send(command).await);
    h.result(&id).await
}

fn error_code(outcome: &Outcome) -> &str {
    match outcome {
        Outcome::Error { code, .. } => code,
        Outcome::Ok => "ok",
    }
}

#[tokio::test(start_paused = true)]
async fn network_add_checks_key_and_identity_then_keeps_the_printer() {
    let drivers = Arc::new(SimNet::new(Some(KEY)));
    let mut h = Harness::new(drivers.clone());
    h.sync().await;
    let outcome = run(
        &mut h,
        CommandBody::PrinterAdd(moonraker_add("192.168.1.50", Some(KEY), sim_key())),
    )
    .await;
    assert_eq!(outcome, Outcome::Ok);
    h.wait_state(PrinterState::Idle).await;
    assert_eq!(
        h.codes.get(&h.printer).unwrap().unwrap().expose(),
        KEY,
        "stored with the secret store"
    );
}

#[tokio::test(start_paused = true)]
async fn key_deleted_on_failed_add_and_on_remove() {
    let drivers = Arc::new(SimNet::new(Some(KEY)));
    let mut h = Harness::new(drivers.clone());
    h.sync().await;

    // A wrong key: refused, nothing kept, the key deleted.
    let outcome = run(
        &mut h,
        CommandBody::PrinterAdd(moonraker_add("192.168.1.50", Some("wrong-key"), sim_key())),
    )
    .await;
    assert_eq!(error_code(&outcome), code::KEY_REFUSED, "{outcome:?}");
    assert!(h.codes.get(&h.printer).unwrap().is_none());
    assert!(h.core.printer_ids().is_empty());
    let registry = Registry::open(h.dir.path().join("printers.json")).unwrap();
    assert!(registry.get(&h.printer).is_none());

    // No key where one is needed.
    let outcome = run(
        &mut h,
        CommandBody::PrinterAdd(moonraker_add("192.168.1.50", None, sim_key())),
    )
    .await;
    assert_eq!(error_code(&outcome), code::KEY_REQUIRED, "{outcome:?}");

    // The right key: kept; then removing the printer deletes it.
    let outcome = run(
        &mut h,
        CommandBody::PrinterAdd(moonraker_add("192.168.1.50", Some(KEY), sim_key())),
    )
    .await;
    assert_eq!(outcome, Outcome::Ok);
    assert!(h.codes.get(&h.printer).unwrap().is_some());
    h.wait_state(PrinterState::Idle).await;
    let outcome = run(
        &mut h,
        CommandBody::PrinterRemove(refab_protocol::commands::Empty {}),
    )
    .await;
    assert_eq!(outcome, Outcome::Ok);
    assert!(h.codes.get(&h.printer).unwrap().is_none());
}

#[tokio::test(start_paused = true)]
async fn network_add_refuses_an_address_outside_the_private_network() {
    let drivers = Arc::new(SimNet::new(None));
    let mut h = Harness::new(drivers.clone());
    h.sync().await;
    for host in ["8.8.8.8", "127.0.0.1", "169.254.169.254", "::ffff:8.8.8.8"] {
        let outcome = run(
            &mut h,
            CommandBody::PrinterAdd(moonraker_add(host, Some(KEY), sim_key())),
        )
        .await;
        assert_eq!(error_code(&outcome), code::ADDRESS_NOT_ALLOWED, "{host}");
    }
    // Nothing was built for any of them, and no key kept.
    assert!(drivers.created.lock().unwrap().is_empty());
    assert!(h.codes.get(&h.printer).unwrap().is_none());
}

#[tokio::test(start_paused = true)]
async fn different_moonraker_at_address_not_driven() {
    let drivers = Arc::new(SimNet::new(None));
    let mut h = Harness::new(drivers.clone());
    h.sync().await;
    let other = network::discovery_key("moonraker", Some("cpu:another"), "192.168.1.50", 7125);

    // Adding: the printer at the address is not the one probed.
    let outcome = run(
        &mut h,
        CommandBody::PrinterAdd(moonraker_add("192.168.1.50", None, other.clone())),
    )
    .await;
    assert_eq!(error_code(&outcome), code::DIFFERENT_PRINTER, "{outcome:?}");
    assert!(h.core.printer_ids().is_empty());

    // Stored: the printer at its address now reports another identity.
    h.core.shutdown().await;
    let registry = Registry::open(h.dir.path().join("printers.json")).unwrap();
    registry
        .update(&h.printer, |_| {
            Some(PrinterRecord {
                config: PrinterConfig {
                    name: "Voron".into(),
                    driver: DriverName::parse("moonraker").unwrap(),
                    connection: Connection::Network {
                        host: "192.168.1.50".into(),
                        port: None,
                        tls: false,
                    },
                    discovery_key: Some(other),
                },
                job: None,
                prepared: None,
            })
        })
        .unwrap();
    drop(registry);
    h.restart().await;
    h.sync().await;
    h.wait_until("state error different_printer", |h| {
        matches!(h.state(), PrinterState::Error { ref code, .. } if code == code::DIFFERENT_PRINTER)
    })
    .await;
    let before = drivers.sim.requests().len();
    // Heating: refused (the gate, as the printer is not idle).
    let heat = h.cmd(CommandBody::PrinterSetTemperature(SetTemperature {
        heater: Heater::Nozzle,
        index: 0,
        target_c: 200.0,
    }));
    let ack = h.send(heat).await;
    assert!(matches!(
        ack.status,
        refab_protocol::AckStatus::Rejected { .. }
    ));
    // A command the gate passes is refused by the core: not driven.
    let prepare = h.cmd(CommandBody::JobPrepare(
        refab_protocol::commands::JobPrepare {
            job_id: refab_protocol::JobId::parse(&format!("job_{}", super::ulid(9))).unwrap(),
            gcode_url: Secret::new("http://127.0.0.1:1/x.gcode"),
            gcode_sha256: super::sha(b"x"),
            size_bytes: 1,
        },
    ));
    Harness::rejected(&h.send(prepare).await, RejectReason::NotAllowed);
    h.run_for(Duration::from_secs(1)).await;
    let after: Vec<String> = drivers.sim.requests().into_iter().skip(before).collect();
    assert!(
        after.iter().all(|r| r.starts_with("GET ")),
        "only reads reach the other printer: {after:?}"
    );
    assert!(drivers.sim.scripts().is_empty(), "nothing was sent to run");
}

#[tokio::test(start_paused = true)]
async fn no_subnet_sweep() {
    let mut net = SimNet::new(None);
    net.found = vec![
        ServiceFound {
            driver: DriverName::parse("moonraker").unwrap(),
            instance: "voron".into(),
            host: "192.168.1.50".into(),
            port: 7125,
        },
        ServiceFound {
            driver: DriverName::parse("moonraker").unwrap(),
            instance: "ender".into(),
            host: "192.168.1.51".into(),
            port: 7125,
        },
    ];
    let drivers = Arc::new(net);
    let mut h = Harness::new(drivers.clone());
    h.sync().await;
    h.run_ok(CommandBody::DiscoveryScan(
        refab_protocol::commands::Empty {},
    ))
    .await;
    let mut seen = drivers.identified();
    seen.sort();
    assert_eq!(seen, vec!["192.168.1.50:7125", "192.168.1.51:7125"]);
    let found = h.sent(|b| match b {
        BridgeBody::PrinterDiscovered(d) => Some(d),
        _ => None,
    });
    assert_eq!(found.len(), 2);
    for d in &found {
        assert_eq!(d.transport, TransportKind::Network);
        assert_eq!(d.source, Some(DiscoverySource::Mdns));
        assert_eq!(d.checked, Some(true));
        assert_eq!(d.needs_key, Some(false));
        assert_eq!(d.discovery_key, sim_key(), "keyed by the identity");
    }

    // A probe contacts the typed address and nothing else.
    drivers.identified.lock().unwrap().clear();
    let command = h.cmd(CommandBody::DiscoveryProbe(DiscoveryProbe {
        host: "10.0.0.9".into(),
        port: None,
        tls: false,
        driver: None,
    }));
    let id = command.id().clone();
    Harness::accepted(&h.send(command).await);
    assert_eq!(h.result(&id).await, Outcome::Ok);
    assert_eq!(drivers.identified(), vec!["10.0.0.9:7125"]);
    let typed = h.sent(|b| match b {
        BridgeBody::PrinterDiscovered(d) if d.command_id.as_ref() == Some(&id) => Some(d),
        _ => None,
    });
    assert_eq!(typed.len(), 1);
    assert_eq!(typed[0].source, Some(DiscoverySource::Typed));

    // Discovery off: no network contact at all.
    drivers.identified.lock().unwrap().clear();
    h.bridge_settings.discovery.enabled = false;
    h.sync().await;
    h.run_ok(CommandBody::DiscoveryScan(
        refab_protocol::commands::Empty {},
    ))
    .await;
    assert!(drivers.identified().is_empty());
}

#[tokio::test(start_paused = true)]
async fn probe_refuses_a_public_address_without_contacting_it() {
    let drivers = Arc::new(SimNet::new(None));
    let mut h = Harness::new(drivers.clone());
    h.sync().await;
    for host in [
        "8.8.8.8",
        "169.254.169.254",
        "100.64.0.1",
        "0.0.0.0",
        "fe80::1",
    ] {
        let command = h.cmd(CommandBody::DiscoveryProbe(DiscoveryProbe {
            host: host.into(),
            port: None,
            tls: false,
            driver: None,
        }));
        let id = command.id().clone();
        Harness::accepted(&h.send(command).await);
        assert_eq!(
            error_code(&h.result(&id).await),
            code::ADDRESS_NOT_ALLOWED,
            "{host}"
        );
    }
    assert!(drivers.identified().is_empty());
}

#[tokio::test(start_paused = true)]
async fn key_update_is_kept_and_checked() {
    let drivers = Arc::new(SimNet::new(Some(KEY)));
    let mut h = Harness::new(drivers.clone());
    h.sync().await;
    assert_eq!(
        run(
            &mut h,
            CommandBody::PrinterAdd(moonraker_add("192.168.1.50", Some(KEY), sim_key()))
        )
        .await,
        Outcome::Ok
    );
    h.wait_state(PrinterState::Idle).await;
    let update = PrinterUpdate {
        name: None,
        connection: None,
        access_code: Some(Secret::new("a-new-wrong-key")),
    };
    let outcome = run(&mut h, CommandBody::PrinterUpdate(update)).await;
    assert_eq!(error_code(&outcome), code::KEY_REFUSED);
    // Kept: the person typed it.
    assert_eq!(
        h.codes.get(&h.printer).unwrap().unwrap().expose(),
        "a-new-wrong-key"
    );
    // A connection to another printer is refused; the old one stays.
    let mut other = SimNet::new(None);
    other.found.clear();
    let update = PrinterUpdate {
        name: None,
        connection: Some(Connection::Network {
            host: "8.8.4.4".into(),
            port: None,
            tls: false,
        }),
        access_code: Some(Secret::new(KEY)),
    };
    let outcome = run(&mut h, CommandBody::PrinterUpdate(update)).await;
    assert_eq!(error_code(&outcome), code::ADDRESS_NOT_ALLOWED);
    let registry = Registry::open(h.dir.path().join("printers.json")).unwrap();
    assert!(matches!(
        registry.get(&h.printer).unwrap().config.connection,
        Connection::Network { ref host, .. } if host == "192.168.1.50"
    ));
    assert!(h.core.last_connection_change(&h.printer).is_none());
}

// ------------------------------------------------------------ real sockets

#[tokio::test]
async fn name_resolving_outside_private_ranges_refused() {
    // `localhost` resolves to loopback: the production drivers refuse the
    // whole name at connection, for each network driver.
    let f = StandardDrivers;
    for driver in ["moonraker", "octoprint"] {
        let err = f
            .identify(
                &DriverName::parse(driver).unwrap(),
                "localhost",
                7125,
                false,
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, code::ADDRESS_NOT_ALLOWED, "{driver}: {err}");
    }
}

/// A tiny HTTP server on 127.0.0.1 that answers every request with
/// `answer` and counts connections.
async fn http_server(
    answer: &'static str,
) -> (std::net::SocketAddr, Arc<std::sync::atomic::AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = count.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = listener.accept().await {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf).await;
            let _ = s.write_all(answer.as_bytes()).await;
            let _ = s.shutdown().await;
        }
    });
    (addr, count)
}

#[tokio::test]
async fn connects_only_to_the_checked_address() {
    // A literal private address the check refuses (Refab's own listener) is
    // never connected to: the transport connects only to an address that
    // passed the same check. Here the listener is on 127.0.0.1 and the
    // name `localhost`: refused whole, and the server sees no connection.
    let (addr, count) = http_server("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}").await;
    let f = StandardDrivers;
    for host in ["localhost", "127.0.0.1"] {
        let err = f
            .identify(
                &DriverName::parse("moonraker").unwrap(),
                host,
                addr.port(),
                false,
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, code::ADDRESS_NOT_ALLOWED, "{host}");
    }
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 0);
    // The server's own listener, by its private address, is refused too.
    network::set_server_listeners(vec!["192.168.77.1:47101".parse().unwrap()]);
    let err = f
        .identify(
            &DriverName::parse("moonraker").unwrap(),
            "192.168.77.1",
            47101,
            false,
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, code::ADDRESS_NOT_ALLOWED);
    network::set_server_listeners(Vec::new());
}

#[tokio::test]
async fn redirect_never_followed() {
    // The production transports, against a server that redirects: the
    // test-only loopback config lets the driver reach it on 127.0.0.1.
    use refab_driver_moonraker::{Endpoint, NetConfig, identify_at};
    let (addr, count) = http_server(
        "HTTP/1.1 302 Found\r\nLocation: http://8.8.8.8/server/info\r\nContent-Length: 0\r\n\r\n",
    )
    .await;
    let err = identify_at(
        Endpoint::new("127.0.0.1", addr.port()).unwrap(),
        TokioClock::shared(),
        NetConfig::loopback_for_tests(),
    )
    .await
    .unwrap_err();
    assert_eq!(network::failure_code(&err), code::REDIRECT, "{err}");
    assert_eq!(
        count.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "one request, the redirect not followed"
    );
}

#[tokio::test]
async fn mdns_scan_binds_no_listening_socket() {
    // A fake responder on 127.0.0.1 stands in for the mDNS group.
    let responder = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let dest = responder.local_addr().unwrap();
    let socket = mdns::ephemeral_socket("127.0.0.1".parse().unwrap()).unwrap();
    let port = socket.local_addr().unwrap().port();
    assert_ne!(port, mdns::MDNS_PORT, "never 5353");
    assert_ne!(port, 0);
    let scan = tokio::spawn(async move {
        let services = ["_moonraker._tcp.local".to_owned()];
        mdns::one_shot(socket, dest, &services, Duration::from_millis(600)).await
    });
    let mut buf = [0u8; 1500];
    let (n, from) = responder.recv_from(&mut buf).await.unwrap();
    assert_eq!(from.port(), port, "sent from the ephemeral port");
    assert!(mdns::is_query(&buf[..n]), "only a query is sent");
    // Someone else's query to the scanner's port is never answered.
    responder
        .send_to(&mdns::query(&[("_moonraker._tcp.local".into(), 12)]), from)
        .await
        .unwrap();
    responder
        .send_to(
            &mdns::testing::full_answer("_moonraker._tcp.local", "Voron", [192, 168, 1, 50], 7125),
            from,
        )
        .await
        .unwrap();
    let found = scan.await.unwrap().unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].port, Some(7125));
    assert!(found[0].addrs.contains(&"192.168.1.50".parse().unwrap()));
    // Nothing came back but the one query (no answer to the foreign query).
    let more =
        tokio::time::timeout(Duration::from_millis(200), responder.recv_from(&mut buf)).await;
    assert!(more.is_err(), "the scanner sent nothing else");
    // The socket is closed after the scan: its port can be bound again.
    let again = std::net::UdpSocket::bind(("127.0.0.1", port));
    assert!(again.is_ok(), "the scan's socket was closed");
}
