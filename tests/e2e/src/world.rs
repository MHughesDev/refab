//! One install on the control PC: the server, the bridge (through the
//! proxy), the fake printer and a paired phone, set up the way a person sets
//! them up (the tray pairs the bridge and shows the QR code; the phone pairs,
//! adds the printer and sets its settings).

use std::sync::Arc;
use std::time::Duration;

use refab_api::secrets::MemorySecretStore;
use refab_driver_marlin_usb::sim::FakeMarlinConfig;
use refab_protocol::commands::{Connection, PrinterAdd};
use refab_protocol::{CommandBody, DriverName, PrinterId, Secret};
use serde_json::{Value, json};

use crate::bridge::Bridge;
use crate::model::ScriptedModel;
use crate::phone::Phone;
use crate::proxy::Proxy;
use crate::server::Server;
use crate::{TempDir, free_port, logs, wait_for};

/// A fake Ender 3 (Marlin 2.x, emergency parser) that heats in a blink and
/// homes in 20 ms; each move takes `move_ms`.
pub fn fake_ender3(move_ms: u64) -> FakeMarlinConfig {
    FakeMarlinConfig {
        move_time: Duration::from_millis(move_ms),
        home_time: Duration::from_millis(20),
        heat_rate_c_per_s: 5_000.0,
        ..FakeMarlinConfig::default()
    }
}

/// An Ender 3's printer-layer settings a person sets in the app: machine
/// profile, PLA loaded, caps 250/100 °C under the printer's 260/110, and
/// `safety.require_bed_clear` as given. `always_ask` (the default).
pub fn ender3(require_bed_clear: bool) -> Value {
    json!({
        "machine.build_volume_mm": {"x": 220.0, "y": 220.0, "z": 250.0},
        "machine.nozzle_diameter_mm": 0.4,
        "machine.max_nozzle_c": 260,
        "machine.max_bed_c": 110,
        "safety.max_nozzle_c": 250,
        "safety.max_bed_c": 100,
        "materials_loaded": [
            {"slot": 0, "material": "PLA", "color": null, "brand": null, "remaining_g": null}
        ],
        "safety.require_bed_clear": require_bed_clear,
    })
}

/// The install.
pub struct World {
    pub server: Server,
    pub proxy: Proxy,
    pub bridge: Bridge,
    pub phone: Phone,
    pub secrets: Arc<MemorySecretStore>,
    pub port: u16,
    pub lan_port: u16,
    pub dir: TempDir,
}

impl World {
    /// Start the server, pair and connect the bridge, pair a phone.
    pub async fn start(device: FakeMarlinConfig) -> World {
        logs::capture();
        let dir = TempDir::new("world");
        let secrets = Arc::new(MemorySecretStore::default());
        let port = free_port();
        let lan_port = free_port();
        let server = Server::start(
            &dir.path().join("server"),
            port,
            Some(lan_port),
            secrets.clone(),
        )
        .await;
        // The policy knows UTC (and Etc/GMT±N) only; a person sets it.
        let (status, res) = server
            .tray(
                "PATCH",
                "/v1/settings/install",
                Some(json!({"set": {"time_zone": "UTC"}})),
            )
            .await;
        assert_eq!(status, 200, "time zone: {res}");

        let proxy = Proxy::start(server.loopback()).await;
        let mut bridge = Bridge::start(dir.path().join("bridge"), proxy.addr(), device);
        let code = server.bridge_pairing_code().await;
        bridge.pair(&code, &server.token_keys()).await;
        bridge.connect();
        bridge.wait_connected().await;

        let (status, qr) = server.tray("POST", "/v1/pairing/qr", None).await;
        assert_eq!(status, 200, "QR code: {qr}");
        let phone = Phone::pair(qr["payload"].as_str().unwrap(), "Pixel 8").await;

        let world = World {
            server,
            proxy,
            bridge,
            phone,
            secrets,
            port,
            lan_port,
            dir,
        };
        let device_id = world.bridge.device_id().to_string();
        wait_for("the hub to see the bridge", Duration::from_secs(10), || {
            let world = &world;
            let device_id = device_id.clone();
            async move {
                let (_, res) = world.phone.call("GET", "/v1/devices", None).await;
                res["devices"]
                    .as_array()?
                    .iter()
                    .any(|d| d["device_id"] == device_id.as_str() && d["online"] == true)
                    .then_some(())
            }
        })
        .await;
        world
    }

    /// Restart the server on the same data folder and ports (the tray
    /// restarting it): the bridge's connection is cut while it is down, as
    /// when the process ends, and the bridge reconnects on its own.
    pub async fn restart_server(&mut self) {
        self.proxy.pull();
        self.server.stop().await;
        self.server = Server::start(
            &self.dir.path().join("server"),
            self.port,
            Some(self.lan_port),
            self.secrets.clone(),
        )
        .await;
        self.proxy.set_target(self.server.loopback());
        self.proxy.plug();
    }

    /// The phone adds the fake printer with `POST /v1/printers` (the
    /// person's path in the app); the answer.
    pub async fn add_printer_via_api(&self) -> (u16, Value) {
        self.phone
            .call(
                "POST",
                "/v1/printers",
                Some(json!({
                    "device_id": self.bridge.device_id(),
                    "name": "Ender 3",
                    "driver": "marlin_usb",
                    "connection": {"kind": "usb", "port": "COM3"},
                })),
            )
            .await
    }

    /// Add the fake printer as `fleet::add_printer` does: the printer's
    /// rows, then `printer.add` through the hub with the access code. Used
    /// only when a code is relayed; [`World::add_printer`] otherwise goes
    /// through `POST /v1/printers`.
    async fn add_printer_stand_in(&self, access_code: Option<&str>) -> PrinterId {
        let printer = refab_api::ids::printer();
        let device = self.bridge.device_id();
        let mut tx = self.server.state.db.write().await.unwrap();
        sqlx::query(
            "INSERT INTO printers (printer_id, device_id, name, driver, connection, discovery_key, created_at)
             VALUES (?, ?, 'Ender 3', 'marlin_usb', '{\"kind\":\"usb\",\"port\":\"COM3\"}', NULL, unixepoch())",
        )
        .bind(printer.as_str())
        .bind(device.as_str())
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO settings_layers (scope, scope_id, settings, version, updated_at)
             VALUES ('printer', ?, '{}', 0, unixepoch())",
        )
        .bind(printer.as_str())
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let body = CommandBody::PrinterAdd(PrinterAdd {
            name: "Ender 3".into(),
            driver: DriverName::parse("marlin_usb").unwrap(),
            connection: Connection::Usb {
                port: "COM3".into(),
                baud: None,
            },
            access_code: access_code.map(Secret::new),
            discovery_key: None,
        });
        self.server
            .hub
            .dispatch(&device, Some(&printer), body, None)
            .await
            .expect("printer.add reaches the bridge");
        printer
    }

    /// Add the fake printer to the bridge and have the phone set
    /// `settings`; returns once the bridge reports it idle and has acked a
    /// `config.sync` holding it.
    pub async fn add_printer(&self, settings: Value) -> PrinterId {
        self.add_printer_with(settings, None).await
    }

    /// [`World::add_printer`] with a printer access code relayed once in
    /// `printer.add`, as the app's secure input does.
    pub async fn add_printer_with(&self, settings: Value, access_code: Option<&str>) -> PrinterId {
        // Without a code, the phone's own route (`POST /v1/printers`); with
        // one, the stand-in, which relays it as the app's secure input does.
        let printer = match access_code {
            None => {
                let (status, res) = self.add_printer_via_api().await;
                assert_eq!(status, 201, "add printer: {res}");
                PrinterId::parse(res["printer"]["printer_id"].as_str().unwrap()).unwrap()
            }
            Some(_) => self.add_printer_stand_in(access_code).await,
        };
        self.settle(&printer, settings).await;
        printer
    }

    /// The phone sets the new printer's `settings` (the person filling in
    /// its profile and caps right after adding it); returns once the bridge
    /// reports it idle and has acked a `config.sync` holding it.
    pub async fn settle(&self, printer: &PrinterId, settings: Value) {
        let (status, res) = self
            .phone
            .call(
                "PATCH",
                &format!("/v1/settings/printer/{printer}"),
                Some(json!({"set": settings})),
            )
            .await;
        assert_eq!(status, 200, "printer settings: {res}");
        self.wait_printer_state(printer, "idle").await;
        // The bridge has acked a config.sync that holds the printer.
        wait_for("config.sync acked", Duration::from_secs(10), || async {
            self.proxy
                .commands_of("config.sync")
                .iter()
                .rev()
                .find(|c| {
                    c["payload"]["printers"]
                        .as_array()
                        .is_some_and(|ps| ps.iter().any(|p| p["printer_id"] == printer.as_str()))
                })
                .and_then(|c| {
                    self.proxy
                        .acks_of(c["id"].as_str()?)
                        .iter()
                        .any(|a| a["status"] == "accepted")
                        .then_some(())
                })
        })
        .await;
    }

    /// The phone probes the address a person typed
    /// (`POST /v1/printers/probe`); the status and the answer.
    pub async fn probe(&self, host: &str, driver: Option<&str>) -> (u16, Value) {
        let mut body = json!({"device_id": self.bridge.device_id(), "host": host});
        if let Some(d) = driver {
            body["driver"] = json!(d);
        }
        self.phone
            .call("POST", "/v1/printers/probe", Some(body))
            .await
    }

    /// The phone adds the network printer `found` (a probe's answer) as
    /// `name`, with the API key the person typed in the add form; the
    /// status and the answer of `POST /v1/printers`.
    pub async fn add_network_via_api(
        &self,
        found: &Value,
        name: &str,
        key: Option<&str>,
    ) -> (u16, Value) {
        let address = found["address"].as_str().expect("an address");
        let (host, port) = address.rsplit_once(':').expect("host:port");
        let mut body = json!({
            "device_id": self.bridge.device_id(),
            "name": name,
            "driver": found["driver"],
            "connection": {"kind": "network", "host": host, "port": port.parse::<u16>().unwrap()},
            "discovery_key": found["discovery_key"],
        });
        if let Some(k) = key {
            body["access_code"] = json!(k);
        }
        self.phone.call("POST", "/v1/printers", Some(body)).await
    }

    /// A person adds a network printer from the phone as in the app: probe
    /// the typed `host` for `driver`, add it with `key`, then fill in its
    /// `settings`. Returns once it is idle and synced.
    pub async fn add_network_printer(
        &self,
        driver: &str,
        host: &str,
        name: &str,
        key: Option<&str>,
        settings: Value,
    ) -> PrinterId {
        let (status, res) = self.probe(host, Some(driver)).await;
        assert_eq!(status, 200, "probe {host}: {res}");
        let (status, res) = self.add_network_via_api(&res["found"], name, key).await;
        assert_eq!(status, 201, "add {name}: {res}");
        let printer = PrinterId::parse(res["printer"]["printer_id"].as_str().unwrap()).unwrap();
        self.settle(&printer, settings).await;
        printer
    }

    /// Wait until the server's view of the printer has `kind`.
    pub async fn wait_printer_state(&self, printer: &PrinterId, kind: &str) {
        let what = format!("printer {printer} {kind}");
        wait_for(&what, Duration::from_secs(15), || async {
            let (_, res) = self
                .phone
                .call("GET", &format!("/v1/printers/{printer}"), None)
                .await;
            (res["printer"]["state"]["kind"] == kind).then_some(())
        })
        .await;
    }

    /// The phone uploads a G-code file; its `file_id`.
    pub async fn upload(&self, name: &str, gcode: Vec<u8>) -> String {
        let file = self.phone.upload_gcode(name, gcode).await;
        file["file_id"].as_str().unwrap().to_owned()
    }

    /// The phone queues a job for `file_id` on `printer`; its `job_id`.
    pub async fn queue(&self, printer: &PrinterId, file_id: &str) -> String {
        let (status, res) = self
            .phone
            .call(
                "POST",
                "/v1/jobs",
                Some(json!({"printer_id": printer, "file_id": file_id})),
            )
            .await;
        assert_eq!(status, 201, "queue: {res}");
        assert_eq!(res["job"]["state"], "ready", "{res}");
        res["job"]["job_id"].as_str().unwrap().to_owned()
    }

    /// The phone (a person) uploads, queues and asks to print `gcode`;
    /// the job and the state it reached.
    pub async fn person_prints(&self, printer: &PrinterId, gcode: Vec<u8>) -> (String, String) {
        let file = self.upload("cube.gcode", gcode).await;
        let job = self.queue(printer, &file).await;
        let (status, res) = self
            .phone
            .call(
                "POST",
                &format!("/v1/jobs/{job}/request-print"),
                Some(json!({})),
            )
            .await;
        assert_eq!(status, 200, "request print: {res}");
        (job, res["job"]["state"].as_str().unwrap().to_owned())
    }

    /// The job as the phone sees it.
    pub async fn job(&self, job: &str) -> Value {
        let (status, res) = self
            .phone
            .call("GET", &format!("/v1/jobs/{job}"), None)
            .await;
        assert_eq!(status, 200, "get job: {res}");
        res["job"].clone()
    }

    /// Wait until the job is in `state` (the phone's view).
    pub async fn wait_job(&self, job: &str, state: &str, limit: Duration) -> Value {
        let what = format!("job {job} {state}");
        let mut last = Value::Null;
        let found = tokio::time::timeout(limit, async {
            loop {
                let j = self.job(job).await;
                if j["state"] == state {
                    return j;
                }
                last = j;
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await;
        match found {
            Ok(j) => j,
            Err(_) => panic!("timed out waiting for {what}; last {last}"),
        }
    }

    /// Wait until the job is final (`completed`, `failed` or
    /// `cancelled`); the job.
    pub async fn wait_job_final(&self, job: &str, limit: Duration) -> Value {
        let what = format!("job {job} final");
        wait_for(&what, limit, || async {
            let j = self.job(job).await;
            matches!(
                j["state"].as_str(),
                Some("completed" | "failed" | "cancelled")
            )
            .then_some(j)
        })
        .await
    }

    /// Create an outside agent's grant in the tray; its ID and token.
    pub async fn agent(&self, scopes: Value) -> (String, String) {
        let (status, res) = self
            .server
            .tray(
                "POST",
                "/v1/grants",
                Some(json!({"name": "Claude Desktop", "scopes": scopes})),
            )
            .await;
        assert_eq!(status, 201, "grant: {res}");
        (
            res["grant"]["agent_id"].as_str().unwrap().to_owned(),
            res["token"].as_str().unwrap().to_owned(),
        )
    }

    /// A person sets the model API key in the app's secure input, and the
    /// install's Assistant runs on `model` (a scripted model; no network).
    pub async fn assistant(&self, key: &str, model: Arc<ScriptedModel>) {
        let (status, res) = self
            .phone
            .call(
                "PUT",
                "/v1/secrets/model-api-key",
                Some(json!({"value": key})),
            )
            .await;
        assert_eq!(status, 204, "model API key: {res}");
        refab_api::assistant::install(
            &self.server.state,
            model,
            Arc::new(refab_api::assistant::source::ToolLayer),
            refab_api::assistant::Limits::default(),
        );
    }

    /// The commands the hub sent for `job` (by `payload.job_id`), in order.
    pub fn job_commands(&self, job: &str) -> Vec<Value> {
        self.proxy
            .commands()
            .into_iter()
            .filter(|f| f.json["payload"]["job_id"] == job)
            .map(|f| f.json)
            .collect()
    }
}
