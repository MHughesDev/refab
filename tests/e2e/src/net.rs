//! Network printers on the private local network (M2-07; ADR-0045): a
//! fake Moonraker (Klipper) and a fake OctoPrint, each at a private
//! address the bridge's address rule accepts (`192.168.77.x`).
//!
//! Nothing listens on that address. The bridge core checks it exactly as
//! in the product ([`refab_bridge_core::network::check_address`] on every
//! probe, add and connection change), and then asks its driver factory
//! for a driver; here the factory ([`crate::bridge::SimDrivers`]) wires
//! the real `moonraker` and `octoprint` drivers to the drivers' own fakes
//! over their in-memory transports (ADR-0020), the address only picking
//! which fake. So no seam is needed to let the bridge reach loopback,
//! and the address rule is never loosened, not even in a test build. The
//! drivers' HTTP and WebSocket transports on real sockets are proved by
//! the driver crates' own tests (`moonraker/tests/network.rs`,
//! `octoprint/tests/http.rs`).
//!
//! The API key goes where the product sends it: the bridge core hands
//! the stored access code to the factory, the Moonraker requests carry
//! it in `X-Api-Key` (what the production transport adds) and the
//! OctoPrint driver adds it itself. Each fake checks it: a wrong or
//! missing key is refused as the real printer would (`401`/`403`).

use std::sync::Arc;
use std::time::Duration;

use refab_bridge_core::drivers::{self, Identified};
use refab_bridge_core::network::{NetFailure, code, failure_code};
use refab_bridge_core::registry::PrinterConfig;
use refab_driver::transport::memory::{
    MemoryMessageTransport, MemoryRequestTransport, PlugHandle, message_link,
};
use refab_driver::transport::{Request, Response};
use refab_driver::{
    MessageConnection, MessageTransport, PrinterDriver, RequestTransport, TokioClock,
    TransportError, async_trait,
};
use refab_driver_moonraker::sim::{FakeMoonraker, FakeMoonrakerConfig, SimModel};
use refab_driver_moonraker::{MoonrakerConfig, MoonrakerDriver};
use refab_driver_octoprint::sim::{FakeConfig, FakeOctoPrint};
use refab_driver_octoprint::{ApiKey as OctoPrintKey, OctoPrintConfig, OctoPrintDriver};
use refab_protocol::Secret;

/// The fake Moonraker's address on the "home network".
pub const MOONRAKER_HOST: &str = "192.168.77.10";
/// Its port (Moonraker's default).
pub const MOONRAKER_PORT: u16 = 7125;
/// The fake OctoPrint's address.
pub const OCTOPRINT_HOST: &str = "192.168.77.20";
/// Its port (OctoPrint's default).
pub const OCTOPRINT_PORT: u16 = 80;

/// A fake Voron on Moonraker that needs `key`, printing a line every
/// 2 ms.
pub fn fake_moonraker(key: &str) -> FakeMoonrakerConfig {
    FakeMoonrakerConfig {
        model: SimModel::Voron,
        api_key: Some(key.to_owned()),
        line_time: Duration::from_millis(2),
        status_interval: Duration::from_millis(100),
    }
}

/// A fake OctoPrint (driving an Ender 3) whose API key is `key`.
pub fn fake_octoprint(key: &str) -> FakeConfig {
    FakeConfig {
        api_key: key.to_owned(),
        line_time: Duration::from_millis(2),
        push_interval: Duration::from_millis(40),
        ..FakeConfig::default()
    }
}

/// Adds the access code in `X-Api-Key` to every request, as the
/// production HTTP transport does (`with_secret_header`).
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

/// One fake's push socket shared by every driver the bridge builds for
/// it (the add check, the printer task, a restart): one at a time, as on
/// a real network.
struct SharedPush(Arc<tokio::sync::Mutex<MemoryMessageTransport>>);

#[async_trait]
impl MessageTransport for SharedPush {
    async fn open(&mut self) -> Result<MessageConnection, TransportError> {
        self.0.lock().await.open().await
    }

    async fn close(&mut self) -> Result<(), TransportError> {
        self.0.lock().await.close().await
    }
}

/// A fake Moonraker on the network: what the test scripts and reads.
#[derive(Clone)]
pub struct MoonrakerHost {
    pub sim: FakeMoonraker,
    /// The cable between the PC and the printer's host: pulled, every
    /// request and socket fails as if it were unplugged.
    pub cable: PlugHandle,
    http: MemoryRequestTransport,
}

impl MoonrakerHost {
    pub fn new(cfg: FakeMoonrakerConfig) -> MoonrakerHost {
        let sim = FakeMoonraker::new(cfg);
        let me = sim.clone();
        let (http, cable) = MemoryRequestTransport::new(move |req: Request| {
            let me = me.clone();
            async move { Ok(me.handle_http(req)) }
        });
        // One simulated Klipper per printer, however many drivers connect.
        sim.start();
        MoonrakerHost { sim, cable, http }
    }

    /// The production driver over this fake's transports, with `key`.
    fn driver(&self, key: Option<&Secret>) -> MoonrakerDriver {
        let (ws, peer, _plug) = message_link(256);
        self.sim.serve(peer);
        let http = WithKey {
            inner: self.http.clone(),
            key: key.map(|k| k.expose().to_owned()),
        };
        MoonrakerDriver::new(
            Box::new(http),
            Box::new(ws),
            TokioClock::shared(),
            MoonrakerConfig::default(),
        )
        .with_api_key_sent(key.is_some())
    }

    /// How many times a print was started on it (`/printer/print/start`).
    pub fn starts(&self) -> usize {
        self.sim
            .requests()
            .iter()
            .filter(|r| r.contains("/printer/print/start"))
            .count()
    }

    /// Every request it got, as `METHOD path`.
    pub fn requests(&self) -> Vec<String> {
        self.sim.requests()
    }
}

/// A fake OctoPrint on the network.
#[derive(Clone)]
pub struct OctoPrintHost {
    pub fake: FakeOctoPrint,
    http: MemoryRequestTransport,
    push: Arc<tokio::sync::Mutex<MemoryMessageTransport>>,
}

impl OctoPrintHost {
    pub fn new(cfg: FakeConfig) -> OctoPrintHost {
        let (fake, http, push) = FakeOctoPrint::start(cfg);
        OctoPrintHost {
            fake,
            http,
            push: Arc::new(tokio::sync::Mutex::new(push)),
        }
    }

    fn driver(&self, key: Option<&Secret>) -> OctoPrintDriver {
        OctoPrintDriver::new(
            Arc::new(self.http.clone()),
            Some(Box::new(SharedPush(self.push.clone()))),
            OctoPrintKey::new(key.map_or("", |k| k.expose())),
            TokioClock::shared(),
            OctoPrintConfig::default(),
        )
    }

    /// How many times a print was started on it (`select` with
    /// `print: true`, as the driver starts one).
    pub fn starts(&self) -> usize {
        self.fake
            .requests()
            .iter()
            .filter(|r| {
                r.json
                    .as_ref()
                    .is_some_and(|j| j["command"] == "select" && j["print"] == true)
            })
            .count()
    }

    /// Every request but the read-only identification (`/api/version`
    /// and `/login/`, sent without a key) carried the right key, and there
    /// was at least one.
    pub fn every_keyed_request_ok(&self) -> bool {
        let keyed: Vec<_> = self
            .fake
            .requests()
            .into_iter()
            .filter(|r| !matches!(r.path.as_str(), "/api/version" | "/login/"))
            .collect();
        !keyed.is_empty() && keyed.iter().all(|r| r.key_ok)
    }
}

/// A network printer the factory knows, by its address.
#[derive(Clone)]
pub enum NetPrinter {
    Moonraker(MoonrakerHost),
    OctoPrint(OctoPrintHost),
}

impl NetPrinter {
    pub(crate) fn driver_name(&self) -> &'static str {
        match self {
            NetPrinter::Moonraker(_) => "moonraker",
            NetPrinter::OctoPrint(_) => "octoprint",
        }
    }

    /// The driver the bridge core asked for, for `config`.
    pub(crate) fn create(
        &self,
        config: &PrinterConfig,
        key: Option<Secret>,
    ) -> Result<Box<dyn PrinterDriver>, String> {
        if config.driver.as_str() != self.driver_name() {
            return Err(format!(
                "not_a_printer: no {} at this address",
                config.driver.as_str()
            ));
        }
        match self {
            // Guarded by the stored identity exactly as the product's
            // factory does it.
            NetPrinter::Moonraker(m) => {
                Ok(drivers::moonraker_driver(config, m.driver(key.as_ref())))
            }
            NetPrinter::OctoPrint(o) => Ok(Box::new(o.driver(key.as_ref()))),
        }
    }

    /// The driver's read-only identification, without a key.
    pub(crate) async fn identify(&self, driver: &str) -> Result<Identified, NetFailure> {
        if driver != self.driver_name() {
            return Err(NetFailure::new(
                code::NOT_A_PRINTER,
                format!("no {driver} at this address"),
            ));
        }
        match self {
            NetPrinter::Moonraker(m) => {
                let found = refab_driver_moonraker::identify(
                    &m.http,
                    &TokioClock::shared(),
                    refab_driver_moonraker::IDENTIFY_TIMEOUT,
                )
                .await
                .map_err(|e| NetFailure::new(failure_code(&e), e.to_string()))?;
                Ok(Identified {
                    needs_key: found.needs_key,
                    identity: found.identity,
                    name: found.hostname,
                    model: None,
                })
            }
            NetPrinter::OctoPrint(o) => {
                let found = refab_driver_octoprint::identify::identify(
                    Arc::new(o.http.clone()),
                    TokioClock::shared(),
                    drivers::IDENTIFY_TIMEOUT,
                )
                .await
                .map_err(|e| NetFailure::new(failure_code(&e), e.to_string()))?;
                Ok(Identified {
                    needs_key: found.needs_key,
                    identity: None,
                    name: None,
                    model: None,
                })
            }
        }
    }
}
