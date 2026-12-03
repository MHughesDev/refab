//! M2 end to end (work package M2-07; roadmap "M2 — Fleets, network
//! printers, auto-approve"): one install with three printers at once, a
//! fake Ender 3 on USB (the real `marlin_usb` driver on the fake Marlin
//! device), a fake Voron on Moonraker (Klipper) and a fake Ender 3 run by
//! OctoPrint, both on the private local network (`refab_e2e::net`), each
//! with an API key.
//!
//! Each of M2's exit criteria is one test:
//! - `e2e_m2_phone_adds_both_network_printers_with_keys`
//! - `e2e_m2_best_lands_each_job_on_the_right_printer`
//! - `e2e_m2_auto_approve_runs_one_and_the_other_asks`
//! - `e2e_m2_stop_ends_auto_approve_for_that_printer_only`
//! - `e2e_m2_kill_switch_stops_everything_and_holds_the_queue`
//! - `e2e_m2_bridge_restart_replays_nothing`
//!
//! and M2-04's own: `e2e_moonraker_with_key_prints_after_approval_then_stop`.
//!
//! The printers' set-up: the Ender 3 on USB has PLA loaded; the Voron
//! (350 mm) has PLA; the Ender 3 on OctoPrint (220 mm) has PETG. So a
//! 300 mm part in PLA fits only the Voron, and a small part in PETG only
//! the OctoPrint: `best` has one right answer for each.

use std::collections::HashSet;
use std::time::Duration;

use refab_e2e::gcode;
use refab_e2e::net::{
    self, MOONRAKER_HOST, MOONRAKER_PORT, MoonrakerHost, NetPrinter, OCTOPRINT_HOST,
    OCTOPRINT_PORT, OctoPrintHost,
};
use refab_e2e::p1::{self, McpAgent};
use refab_e2e::world::{World, ender3, fake_ender3};
use refab_e2e::{logs, random_hex, wait_for};
use refab_protocol::PrinterId;
use refab_protocol::events::PrinterState;
use serde_json::{Value, json};

const LONG: Duration = Duration::from_secs(40);
const SHORT: Duration = Duration::from_secs(10);

// --- The fleet -------------------------------------------------------------------

/// The Voron's profile and caps as a person sets them in the app after
/// adding it (under Klipper's own 290/120 °C), PLA loaded.
fn voron_setup() -> Value {
    json!({
        "machine.build_volume_mm": {"x": 350.0, "y": 350.0, "z": 330.0},
        "machine.nozzle_diameter_mm": 0.4,
        "machine.max_nozzle_c": 290,
        "machine.max_bed_c": 120,
        "safety.max_nozzle_c": 260,
        "safety.max_bed_c": 110,
        "materials_loaded": [
            {"slot": 0, "material": "PLA", "color": null, "brand": null, "remaining_g": null}
        ],
        "safety.require_bed_clear": true,
    })
}

/// The Ender 3 behind OctoPrint: the Ender 3's profile, PETG loaded.
fn octopi_ender() -> Value {
    let mut s = ender3(true);
    s["materials_loaded"] = json!([
        {"slot": 0, "material": "PETG", "color": null, "brand": null, "remaining_g": null}
    ]);
    s
}

/// One install with the three printers and an outside agent (Claude
/// Desktop on the PC) that may view, prepare, print and control.
struct Fleet {
    w: World,
    /// The Ender 3 on USB.
    marlin: PrinterId,
    /// The Voron on Moonraker.
    voron: PrinterId,
    /// The Ender 3 on OctoPrint.
    octo: PrinterId,
    moonraker: MoonrakerHost,
    octoprint: OctoPrintHost,
    voron_key: String,
    octo_key: String,
    agent: String,
    token: String,
}

/// The two network printers on the "home network", each wanting its key.
fn network(w: &World) -> (MoonrakerHost, OctoPrintHost, String, String) {
    let voron_key = format!("mr-e2e-{}", random_hex(12));
    let octo_key = random_hex(16).to_uppercase();
    let moonraker = MoonrakerHost::new(net::fake_moonraker(&voron_key));
    let octoprint = OctoPrintHost::new(net::fake_octoprint(&octo_key));
    w.bridge.drivers.put_network(
        MOONRAKER_HOST,
        MOONRAKER_PORT,
        NetPrinter::Moonraker(moonraker.clone()),
    );
    w.bridge.drivers.put_network(
        OCTOPRINT_HOST,
        OCTOPRINT_PORT,
        NetPrinter::OctoPrint(octoprint.clone()),
    );
    (moonraker, octoprint, voron_key, octo_key)
}

async fn fleet() -> Fleet {
    let w = World::start(fake_ender3(2)).await;
    let (moonraker, octoprint, voron_key, octo_key) = network(&w);
    let marlin = w.add_printer(ender3(false)).await;
    let voron = w
        .add_network_printer(
            "moonraker",
            MOONRAKER_HOST,
            "Voron",
            Some(&voron_key),
            voron_setup(),
        )
        .await;
    let octo = w
        .add_network_printer(
            "octoprint",
            OCTOPRINT_HOST,
            "OctoPi Ender",
            Some(&octo_key),
            octopi_ender(),
        )
        .await;
    let (agent, token) = w
        .agent(json!(["view", "design", "prepare", "print", "control"]))
        .await;
    p1::start_slicer(&w);
    Fleet {
        w,
        marlin,
        voron,
        octo,
        moonraker,
        octoprint,
        voron_key,
        octo_key,
        agent,
        token,
    }
}

/// A binary STL of a `x × y × z` mm box (two triangles at opposite
/// corners: the slicer stand-in reads only its size).
fn box_stl(x: f32, y: f32, z: f32) -> Vec<u8> {
    let tris = [
        [[0.0, 0.0, 0.0], [x, 0.0, 0.0], [x, y, 0.0]],
        [[0.0, 0.0, z], [x, y, z], [0.0, y, z]],
    ];
    let mut b = vec![0u8; 80];
    b.extend_from_slice(&(tris.len() as u32).to_le_bytes());
    for t in tris {
        b.extend_from_slice(&[0u8; 12]);
        for v in t {
            for c in v {
                b.extend_from_slice(&f32::to_le_bytes(c));
            }
        }
        b.extend_from_slice(&[0u8; 2]);
    }
    b
}

impl Fleet {
    /// The phone uploads a model; its `file_id`.
    async fn model(&self, name: &str, x: f32, y: f32, z: f32) -> String {
        let (status, file) = self
            .w
            .phone
            .post_bytes(
                &format!("/v1/files?kind=mesh&name={name}"),
                "model/stl",
                box_stl(x, y, z),
            )
            .await;
        assert_eq!(status, 201, "upload: {file}");
        file["file"]["file_id"].as_str().unwrap().to_owned()
    }

    /// The agent's two jobs with `best`: a 300 mm part (fits only the
    /// Voron) and a small part in PETG (only the OctoPrint has PETG). Each
    /// sliced and `ready`; their job IDs.
    async fn queue_two_best(&self, agent: &McpAgent) -> (String, String) {
        let big = self.model("panel.stl", 300.0, 280.0, 10.0).await;
        let small = self.model("clip.stl", 40.0, 20.0, 10.0).await;
        // queue_job slices with the picked printer's loaded material;
        // slice takes the material asked for.
        let a = agent
            .ok("queue_job", json!({"printer": "best", "file_id": big}))
            .await;
        let b = agent
            .ok(
                "slice",
                json!({"printer": "best", "file_id": small, "material": "PETG"}),
            )
            .await;
        let a = a["job"]["job_id"].as_str().unwrap().to_owned();
        let b = b["job"]["job_id"].as_str().unwrap().to_owned();
        self.w.wait_job(&a, "ready", LONG).await;
        self.w.wait_job(&b, "ready", LONG).await;
        (a, b)
    }

    /// A person turns auto-approve on for `printer` in the app (with the
    /// standing acknowledgment, for this agent and PLA) and ticks "Allow
    /// auto-approve" for it in the tray on the PC.
    async fn auto_approve_on(&self, printer: &PrinterId) {
        let (status, res) = self
            .w
            .phone
            .call(
                "PATCH",
                &format!("/v1/settings/printer/{printer}"),
                Some(json!({"set": {
                    "approval_mode": "auto_approve",
                    "auto_approve.allowed_agents": [self.agent],
                    "auto_approve.materials": ["PLA"],
                    "auto_approve.bed_clear_ack": true,
                }})),
            )
            .await;
        assert_eq!(status, 200, "auto-approve on: {res}");
        self.w
            .bridge
            .core
            .set_allow_auto_approve(printer, true)
            .expect("the tray's tick");
        wait_for("the hub to see the tick", SHORT, || async {
            let s = settings(&self.w, printer).await;
            (s["local"]["allow_auto_approve"] == true).then_some(())
        })
        .await;
    }

    /// The approval mode the phone sees for `printer`.
    async fn mode(&self, printer: &PrinterId) -> Value {
        settings(&self.w, printer).await["resolved"]["approval_mode"].clone()
    }

    /// The agent queues an uploaded G-code `file` on `printer` and asks to
    /// print it; the job and the request's answer.
    async fn agent_prints(&self, printer: &PrinterId, file: &str) -> (String, Value) {
        let (status, res) = self
            .w
            .server
            .loopback_as(
                Some(&self.token),
                "POST",
                "/v1/jobs",
                Some(json!({"printer_id": printer, "file_id": file})),
            )
            .await;
        assert_eq!(status, 201, "queue: {res}");
        let job = res["job"]["job_id"].as_str().unwrap().to_owned();
        let (status, res) = self
            .w
            .server
            .loopback_as(
                Some(&self.token),
                "POST",
                &format!("/v1/jobs/{job}/request-print"),
                Some(json!({})),
            )
            .await;
        assert_eq!(status, 200, "request print: {res}");
        (job, res)
    }

    /// A person approves the job's pending request on the phone, ticking
    /// bed-clear.
    async fn approve(&self, job: &str) {
        let approval = self.w.job(job).await["approval_request_id"]
            .as_str()
            .expect("a pending approval")
            .to_owned();
        let (status, res) = self
            .w
            .phone
            .call(
                "POST",
                &format!("/v1/jobs/{job}/approve"),
                Some(json!({"approval_request_id": approval, "bed_clear_confirmed": true})),
            )
            .await;
        assert_eq!(status, 200, "approve: {res}");
    }

    /// The `job.start` commands the hub sent for `job`.
    fn starts(&self, job: &str) -> Vec<Value> {
        self.w
            .job_commands(job)
            .into_iter()
            .filter(|c| c["type"] == "job.start")
            .collect()
    }
}

/// The printer's settings as the phone sees them.
async fn settings(w: &World, printer: &PrinterId) -> Value {
    let (status, res) = w
        .phone
        .call("GET", &format!("/v1/settings/printer/{printer}"), None)
        .await;
    assert_eq!(status, 200, "settings: {res}");
    res
}

/// Every command ID the hub sent is unique, and none was sent on more than
/// one connection: nothing is ever replayed.
fn no_command_sent_twice(w: &World) {
    let mut seen = HashSet::new();
    for c in w.proxy.commands() {
        let id = c.json["id"].as_str().unwrap().to_owned();
        assert!(seen.insert(id.clone()), "command {id} was sent twice");
    }
}

/// Every frame the bridge sent the server, as text.
fn bridge_reports(w: &World) -> String {
    w.proxy
        .frames()
        .into_iter()
        .filter(|f| matches!(f.dir, refab_e2e::proxy::Dir::ToServer))
        .map(|f| f.json.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// What the phone can read about the install: printers, settings, the
/// activity log and the notifications, as text.
async fn everything_the_phone_reads(w: &World, printers: &[&PrinterId]) -> String {
    let mut out = String::new();
    for path in [
        "/v1/printers",
        "/v1/activity?limit=200",
        "/v1/notifications",
    ] {
        let (_, res) = w.phone.call("GET", path, None).await;
        out.push_str(&res.to_string());
    }
    for p in printers {
        for path in [
            format!("/v1/printers/{p}"),
            format!("/v1/printers/{p}/profile"),
            format!("/v1/settings/printer/{p}"),
        ] {
            let (_, res) = w.phone.call("GET", &path, None).await;
            out.push_str(&res.to_string());
        }
    }
    out
}

// --- 1 ---------------------------------------------------------------------------

/// A person adds the Voron (Moonraker) and the OctoPrint from the phone:
/// each typed address is probed, the printer says it needs a key, and the
/// add checks the key against the printer before anything is stored (a
/// wrong key stores nothing). The key reaches the printer and nothing
/// else: no answer, report, notification, activity entry or log line
/// holds it. An agent can neither probe nor add with a key.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_m2_phone_adds_both_network_printers_with_keys() {
    let w = World::start(fake_ender3(2)).await;
    let (moonraker, octoprint, voron_key, octo_key) = network(&w);
    let (_, token) = w.agent(json!(["view", "prepare", "print"])).await;

    // The person types the Voron's address: it needs a key.
    let (status, probed) = w.probe(MOONRAKER_HOST, None).await;
    assert_eq!(status, 200, "probe: {probed}");
    let voron_found = probed["found"].clone();
    assert_eq!(voron_found["driver"], "moonraker", "{probed}");
    assert_eq!(voron_found["source"], "typed");
    assert_eq!(voron_found["needs_key"], true);
    assert_eq!(voron_found["checked"], true);
    assert_eq!(
        voron_found["address"],
        format!("{MOONRAKER_HOST}:{MOONRAKER_PORT}")
    );

    // No key, then a wrong one: nothing is stored either time.
    let (status, res) = w.add_network_via_api(&voron_found, "Voron", None).await;
    assert_eq!(status, 422, "{res}");
    assert_eq!(res["error"]["code"], "printer_check_failed", "{res}");
    assert_eq!(res["error"]["detail"]["reason"], "key_required", "{res}");
    let wrong = format!("mr-wrong-{}", random_hex(8));
    let (status, res) = w
        .add_network_via_api(&voron_found, "Voron", Some(&wrong))
        .await;
    assert_eq!(status, 422, "{res}");
    assert_eq!(res["error"]["detail"]["reason"], "key_refused", "{res}");
    let (_, printers) = w.phone.call("GET", "/v1/printers", None).await;
    assert_eq!(printers["printers"], json!([]), "nothing kept");

    // The right key.
    let (status, res) = w
        .add_network_via_api(&voron_found, "Voron", Some(&voron_key))
        .await;
    assert_eq!(status, 201, "add the Voron: {res}");
    assert_eq!(res["access_code_relayed"], true);
    let voron = PrinterId::parse(res["printer"]["printer_id"].as_str().unwrap()).unwrap();
    let mut answers = res.to_string();

    // The OctoPrint, typed without a driver: the bridge tries moonraker,
    // then octoprint.
    let (status, probed) = w.probe(OCTOPRINT_HOST, None).await;
    assert_eq!(status, 200, "probe: {probed}");
    let octo_found = probed["found"].clone();
    assert_eq!(octo_found["driver"], "octoprint", "{probed}");
    assert_eq!(octo_found["needs_key"], true);
    let (status, res) = w
        .add_network_via_api(&octo_found, "OctoPi Ender", Some(&octo_key))
        .await;
    assert_eq!(status, 201, "add the OctoPrint: {res}");
    let octo = PrinterId::parse(res["printer"]["printer_id"].as_str().unwrap()).unwrap();
    answers.push_str(&res.to_string());

    // Both new printers start in always_ask with no profile; the person
    // fills it in, and both come up idle on the bridge.
    for p in [&voron, &octo] {
        assert_eq!(
            settings(&w, p).await["resolved"]["approval_mode"],
            "always_ask"
        );
    }
    w.settle(&voron, voron_setup()).await;
    w.settle(&octo, octopi_ender()).await;
    let (_, printers) = w.phone.call("GET", "/v1/printers", None).await;
    let drivers: Vec<&str> = printers["printers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["driver"].as_str().unwrap())
        .collect();
    assert_eq!(drivers, ["moonraker", "octoprint"], "{printers}");

    // The keys reached the printers, and only there.
    assert!(
        moonraker
            .requests()
            .iter()
            .any(|r| r.starts_with("GET /printer/objects") || r.starts_with("GET /printer/info")),
        "the Voron was reached with its key: {:?}",
        moonraker.requests()
    );
    assert!(octoprint.every_keyed_request_ok(), "the OctoPrint's key");
    // Relayed once each in a successful printer.add (the refused tries
    // carried their own), never in a config.sync.
    let adds = w.proxy.commands_of("printer.add");
    assert_eq!(
        adds.iter()
            .filter(|c| c.to_string().contains(&voron_key))
            .count(),
        1
    );
    assert_eq!(
        adds.iter()
            .filter(|c| c.to_string().contains(&octo_key))
            .count(),
        1
    );
    for sync in w.proxy.commands_of("config.sync") {
        let text = sync.to_string();
        assert!(!text.contains(&voron_key) && !text.contains(&octo_key));
    }
    answers.push_str(&everything_the_phone_reads(&w, &[&voron, &octo]).await);
    let reports = bridge_reports(&w);
    for key in [&voron_key, &octo_key, &wrong] {
        assert!(!answers.contains(key.as_str()), "a key in an answer");
        assert!(!reports.contains(key.as_str()), "a key in a bridge report");
        assert!(!logs::contains(key), "a key in a log line");
    }

    // An agent cannot probe an address or add a printer with a key.
    let (status, res) = w
        .server
        .loopback_as(
            Some(&token),
            "POST",
            "/v1/printers/probe",
            Some(json!({"device_id": w.bridge.device_id(), "host": MOONRAKER_HOST})),
        )
        .await;
    assert_eq!(
        (status, res["error"]["code"].clone()),
        (403, json!("human_only"))
    );
    let (status, res) = w
        .server
        .loopback_as(
            Some(&token),
            "POST",
            "/v1/printers",
            Some(json!({
                "device_id": w.bridge.device_id(),
                "name": "Sneaky",
                "driver": "octoprint",
                "connection": {"kind": "network", "host": OCTOPRINT_HOST},
                "discovery_key": octo_found["discovery_key"],
                "access_code": octo_key,
            })),
        )
        .await;
    assert_eq!(
        (status, res["error"]["code"].clone()),
        (403, json!("human_only"))
    );
}

// --- 2 ---------------------------------------------------------------------------

/// An agent queues two models with `printer: "best"`: the 300 mm PLA part
/// lands on the Voron (the only printer it fits), the PETG part on the
/// OctoPrint (the only one with PETG loaded); each is sliced for its
/// printer, and the Ender 3 on USB gets neither.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_m2_best_lands_each_job_on_the_right_printer() {
    let f = fleet().await;
    let agent = McpAgent::new(&f.w, &f.token);
    let big = f.model("panel.stl", 300.0, 280.0, 10.0).await;

    // The router's dry run: only the Voron is eligible, and the others
    // say why.
    let pick = agent.ok("pick_best_printer", json!({"file_id": big})).await;
    assert_eq!(pick["printer_id"], f.voron.as_str(), "{pick}");
    let reasons: Vec<(String, Value)> = pick["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["printer_id"].as_str().unwrap().to_owned(),
                c["reason"].clone(),
            )
        })
        .collect();
    assert!(
        reasons.contains(&(f.marlin.to_string(), json!("too_large"))),
        "{pick}"
    );

    let (a, b) = f.queue_two_best(&agent).await;
    let (ja, jb) = (f.w.job(&a).await, f.w.job(&b).await);
    assert_eq!(ja["printer_id"], f.voron.as_str(), "{ja}");
    assert_eq!(jb["printer_id"], f.octo.as_str(), "{jb}");
    for j in [&ja, &jb] {
        assert_eq!(j["routing"], "best", "{j}");
        assert_eq!(j["routed"]["reason"], "picked", "{j}");
        assert!(j["slice_profile_sha256"].is_string(), "sliced: {j}");
    }
    // Sliced for the printer it landed on: the PETG preset on the OctoPrint.
    let slice = agent.ok("get_slice", json!({"job_id": b})).await;
    assert_eq!(slice["slice"]["material"], "PETG", "{slice}");
    let slice = agent.ok("get_slice", json!({"job_id": a})).await;
    assert_eq!(slice["slice"]["material"], "PLA", "{slice}");
    // Nothing was sent to any printer: routing never approves or starts.
    assert!(f.starts(&a).is_empty() && f.starts(&b).is_empty());
    assert_eq!(f.moonraker.starts() + f.octoprint.starts(), 0);
}

// --- 3 ---------------------------------------------------------------------------

/// The Voron is in auto-approve (the person's acknowledgment in the app,
/// the tick in the tray), the OctoPrint is not. The agent asks to print
/// both `best` jobs: the Voron's starts and completes with no person; the
/// OctoPrint's asks, and starts only after the person approves it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_m2_auto_approve_runs_one_and_the_other_asks() {
    let f = fleet().await;
    f.auto_approve_on(&f.voron).await;
    let agent = McpAgent::new(&f.w, &f.token);
    let (a, b) = f.queue_two_best(&agent).await;

    let on_voron = agent.ok("request_print", json!({"job_id": a})).await;
    assert_ne!(on_voron["status"], "awaiting_approval", "{on_voron}");
    let on_octo = agent.ok("request_print", json!({"job_id": b})).await;
    assert_eq!(on_octo["status"], "awaiting_approval", "{on_octo}");

    // The Voron's job ran with a standing token, no person involved.
    let done = f.w.wait_job(&a, "completed", LONG).await;
    assert!(done["approval_request_id"].is_null(), "{done}");
    let starts = f.starts(&a);
    assert_eq!(starts.len(), 1);
    let claims = &starts[0]["payload"]["token"]["claims"];
    assert_eq!(claims["approval"]["kind"], "standing", "{claims}");
    assert_eq!(claims["printer_id"], f.voron.as_str());
    assert_eq!(f.moonraker.starts(), 1, "{:?}", f.moonraker.requests());

    // The OctoPrint's waits for a person: nothing reached the printer.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(f.w.job(&b).await["state"], "awaiting_approval");
    assert!(f.starts(&b).is_empty(), "a start without a person");
    assert_eq!(f.octoprint.starts(), 0);

    // The person approves it on the phone; it prints, with a human token.
    f.approve(&b).await;
    f.w.wait_job(&b, "completed", LONG).await;
    let starts = f.starts(&b);
    assert_eq!(starts.len(), 1);
    assert_eq!(
        starts[0]["payload"]["token"]["claims"]["approval"]["kind"],
        "human"
    );
    assert_eq!(f.octoprint.starts(), 1);
    assert!(f.octoprint.every_keyed_request_ok());
    // The keys stayed between the bridge and the printers.
    for key in [&f.voron_key, &f.octo_key] {
        assert!(!logs::contains(key), "a key in a log line");
        assert!(!bridge_reports(&f.w).contains(key.as_str()));
    }
    // A completed print keeps auto-approve on.
    assert_eq!(f.mode(&f.voron).await, "auto_approve");
    no_command_sent_twice(&f.w);
}

// --- 4 ---------------------------------------------------------------------------

/// Auto-approve is on for the Voron and for the Ender 3 on USB. Stop
/// Printer on the Voron ends it there (and its acknowledgment), and only
/// there: the Ender 3 keeps it, and the agent's next job on the Ender 3
/// still starts with no person while its next job on the Voron asks.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_m2_stop_ends_auto_approve_for_that_printer_only() {
    let f = fleet().await;
    f.auto_approve_on(&f.voron).await;
    f.auto_approve_on(&f.marlin).await;

    // The agent's print on the Voron starts on its own.
    let long = f.w.upload("long.gcode", gcode::cube(8000)).await;
    let (job, res) = f.agent_prints(&f.voron, &long).await;
    assert!(res["job"]["approval_request_id"].is_null(), "{res}");
    f.w.wait_job(&job, "printing", LONG).await;

    // The person presses Stop on the Voron.
    let (status, res) =
        f.w.phone
            .call("POST", &format!("/v1/printers/{}/stop", f.voron), None)
            .await;
    assert_eq!(status, 202, "stop: {res}");
    wait_for("the Voron's auto-approve off", SHORT, || async {
        let s = settings(&f.w, &f.voron).await;
        (s["resolved"]["approval_mode"] == "always_ask"
            && s["resolved"]["auto_approve"]["bed_clear_ack"].is_null())
        .then_some(())
    })
    .await;
    // The halt reached the printer.
    wait_for("the emergency stop on the Voron", SHORT, || async {
        f.moonraker
            .requests()
            .iter()
            .any(|r| r.contains("emergency_stop"))
            .then_some(())
    })
    .await;
    let (_, events) = f.w.phone.call("GET", "/v1/notifications", None).await;
    let off: Vec<&Value> = events["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "auto_approve.off")
        .collect();
    assert_eq!(off.len(), 1, "{events}");
    assert_eq!(off[0]["printer_id"], f.voron.as_str(), "{events}");

    // The Ender 3 on USB keeps it, with its acknowledgment.
    let marlin = settings(&f.w, &f.marlin).await;
    assert_eq!(marlin["resolved"]["approval_mode"], "auto_approve");
    assert!(
        marlin["resolved"]["auto_approve"]["bed_clear_ack"].is_object(),
        "{marlin}"
    );
    let short = f.w.upload("cube.gcode", gcode::cube(50)).await;
    let (on_marlin, res) = f.agent_prints(&f.marlin, &short).await;
    assert_ne!(res["job"]["state"], "awaiting_approval", "{res}");
    f.w.wait_job(&on_marlin, "completed", LONG).await;
    assert_eq!(
        f.starts(&on_marlin)[0]["payload"]["token"]["claims"]["approval"]["kind"],
        "standing"
    );

    // The Voron's next job needs a person; nothing starts there.
    let (on_voron, res) = f.agent_prints(&f.voron, &short).await;
    assert_eq!(res["job"]["state"], "awaiting_approval", "{res}");
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(f.starts(&on_voron).is_empty(), "a start without a person");
}

// --- 5 ---------------------------------------------------------------------------

/// All three printers are printing (the Ender 3 for the person, the Voron
/// for the agent under auto-approve, the OctoPrint after the person's
/// approval) and the agent has a fourth job queued behind the Voron's.
/// The person presses the kill switch: every print is cancelled on its
/// printer, the queued job is held, auto-approve is off everywhere and the
/// agent keeps only `view`. Nothing starts until a person releases it,
/// and the release does not turn auto-approve back on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_m2_kill_switch_stops_everything_and_holds_the_queue() {
    let f = fleet().await;
    f.auto_approve_on(&f.voron).await;
    let long = f.w.upload("long.gcode", gcode::cube(8000)).await;

    let (on_marlin, _) = f.w.person_prints(&f.marlin, gcode::cube(8000)).await;
    let (on_voron, _) = f.agent_prints(&f.voron, &long).await;
    let (on_octo, res) = f.agent_prints(&f.octo, &long).await;
    assert_eq!(res["job"]["state"], "awaiting_approval", "{res}");
    f.approve(&on_octo).await;
    for j in [&on_marlin, &on_voron, &on_octo] {
        f.w.wait_job(j, "printing", LONG).await;
    }
    // The agent's next job on the Voron, approved by the standing decision,
    // waits in the queue for the printer.
    let (behind, res) = f.agent_prints(&f.voron, &long).await;
    assert_eq!(res["job"]["state"], "queued", "{res}");

    let (status, res) = f.w.phone.call("POST", "/v1/kill-switch", None).await;
    assert_eq!(status, 200, "kill switch: {res}");
    let cancelled: HashSet<&str> = res["cancelled"]
        .as_array()
        .unwrap()
        .iter()
        .map(|j| j.as_str().unwrap())
        .collect();
    assert_eq!(
        cancelled,
        HashSet::from([on_marlin.as_str(), on_voron.as_str(), on_octo.as_str()]),
        "{res}"
    );
    assert_eq!(res["held"], json!([behind]), "{res}");
    for j in [&on_marlin, &on_voron, &on_octo] {
        f.w.wait_job(j, "cancelled", SHORT).await;
    }

    // Each printer stopped printing: job.cancel reached the bridge once per
    // job and each driver cancelled on its printer.
    for j in [&on_marlin, &on_voron, &on_octo] {
        wait_for("the job.cancel accepted", SHORT, || async {
            let cancels: Vec<Value> =
                f.w.job_commands(j)
                    .into_iter()
                    .filter(|c| c["type"] == "job.cancel")
                    .collect();
            (cancels.len() == 1
                && f.w
                    .proxy
                    .acks_of(cancels[0]["id"].as_str()?)
                    .iter()
                    .any(|a| a["status"] == "accepted"))
            .then_some(())
        })
        .await;
    }
    wait_for("the Voron stopped", SHORT, || async {
        (f.moonraker.sim.klipper_state().0 != "printing").then_some(())
    })
    .await;
    wait_for("the OctoPrint stopped", SHORT, || async {
        (f.octoprint.fake.phase() != refab_driver_octoprint::sim::Phase::Printing).then_some(())
    })
    .await;
    wait_for("the Ender 3 idle", SHORT, || async {
        matches!(
            f.w.bridge.printer_state(&f.marlin),
            Some(PrinterState::Idle)
        )
        .then_some(())
    })
    .await;
    assert_eq!(
        gcode::ran(&f.w.bridge.device(&f.marlin).executed(), gcode::LAST_MOVE),
        0,
        "the Ender 3's print never reached its end"
    );

    // Auto-approve is off on every printer, the agent keeps only view.
    for p in [&f.marlin, &f.voron, &f.octo] {
        assert_eq!(f.mode(p).await, "always_ask");
    }
    let (_, grants) = f.w.server.tray("GET", "/v1/grants", None).await;
    for g in grants["grants"].as_array().unwrap() {
        assert_eq!(g["suspended"], true, "{g}");
    }
    let held = f.w.job(&behind).await;
    assert_eq!(held["held"], true, "{held}");
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(f.starts(&behind).is_empty(), "the held job never started");
    let (status, res) =
        f.w.server
            .loopback_as(Some(&f.token), "POST", "/v1/kill-switch/release", None)
            .await;
    assert_eq!(
        (status, res["error"]["code"].clone()),
        (403, json!("human_only"))
    );

    // The person releases it: the job is back in the queue, checked again,
    // and now needs a person, since auto-approve stayed off.
    let (status, res) =
        f.w.phone
            .call("POST", "/v1/kill-switch/release", None)
            .await;
    assert_eq!(status, 200, "release: {res}");
    assert_eq!(res["released"], json!([behind]), "{res}");
    assert_eq!(f.mode(&f.voron).await, "always_ask");
    f.w.wait_job(&behind, "awaiting_approval", SHORT).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(f.starts(&behind).is_empty(), "a start without a person");
    assert_eq!(f.moonraker.starts(), 1);
    assert_eq!(f.octoprint.starts(), 1);
    no_command_sent_twice(&f.w);
}

// --- 6 ---------------------------------------------------------------------------

/// Prints have run on the Voron (auto-approve) and the OctoPrint (a
/// person's approval). The bridge restarts: it comes back to all three
/// printers, and nothing is replayed: no command is sent again, the
/// printers start nothing, and an old `job.start` delivered again on the
/// new connection is acked `duplicate`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_m2_bridge_restart_replays_nothing() {
    let mut f = fleet().await;
    f.auto_approve_on(&f.voron).await;
    let agent = McpAgent::new(&f.w, &f.token);
    let (a, b) = f.queue_two_best(&agent).await;
    agent.ok("request_print", json!({"job_id": a})).await;
    agent.ok("request_print", json!({"job_id": b})).await;
    f.approve(&b).await;
    f.w.wait_job(&a, "completed", LONG).await;
    f.w.wait_job(&b, "completed", LONG).await;
    let old_start = f.starts(&a)[0]["id"].as_str().unwrap().to_owned();
    let sent_before = f.w.proxy.commands().len();

    f.w.bridge.restart().await;
    f.w.bridge.wait_connected().await;
    for p in [&f.marlin, &f.voron, &f.octo] {
        f.w.wait_printer_state(p, "idle").await;
    }
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(f.moonraker.starts(), 1, "{:?}", f.moonraker.requests());
    assert_eq!(f.octoprint.starts(), 1);
    // Only fresh commands since the restart (a config.sync), none of them a
    // start, a resume or anything for the old jobs.
    let since: Vec<Value> = f.w.proxy.commands()[sent_before..]
        .iter()
        .map(|c| c.json.clone())
        .collect();
    for c in &since {
        assert_eq!(c["type"], "config.sync", "only fresh syncs: {c}");
    }
    no_command_sent_twice(&f.w);
    for j in [&a, &b] {
        assert_eq!(f.w.job(j).await["state"], "completed");
    }

    // The old start, delivered again: the bridge's store on disk knows it.
    assert!(f.w.proxy.redeliver(&old_start), "delivered again");
    wait_for("the duplicate ack", SHORT, || async {
        let acks = f.w.proxy.acks_of(&old_start);
        acks.iter()
            .any(|a| a["status"] != "accepted")
            .then(|| acks.last().unwrap()["status"].clone())
    })
    .await;
    let statuses: Vec<Value> =
        f.w.proxy
            .acks_of(&old_start)
            .iter()
            .map(|a| a["status"].clone())
            .collect();
    assert!(
        statuses[1..]
            .iter()
            .all(|s| s == "duplicate" || s == "expired"),
        "{statuses:?}"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(f.moonraker.starts(), 1, "still started once");
}

// --- M2-04 -----------------------------------------------------------------------

/// A Moonraker that needs an API key, added from the phone with it; an
/// agent asks to print, a person approves, it prints; the person presses
/// Stop and the halt reaches Klipper. The key never shows in any captured
/// log line, answer, event or bridge report.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_moonraker_with_key_prints_after_approval_then_stop() {
    let w = World::start(fake_ender3(2)).await;
    let key = format!("mr-e2e-{}", random_hex(12));
    let moonraker = MoonrakerHost::new(net::fake_moonraker(&key));
    w.bridge.drivers.put_network(
        MOONRAKER_HOST,
        MOONRAKER_PORT,
        NetPrinter::Moonraker(moonraker.clone()),
    );
    let voron_id = w
        .add_network_printer(
            "moonraker",
            MOONRAKER_HOST,
            "Voron",
            Some(&key),
            voron_setup(),
        )
        .await;
    let (_, token) = w
        .agent(json!(["view", "prepare", "print", "control"]))
        .await;
    let mut answers = String::new();

    // The agent asks; the person sees the request and approves it.
    let file = w.upload("long.gcode", gcode::cube(8000)).await;
    let (status, res) = w
        .server
        .loopback_as(
            Some(&token),
            "POST",
            "/v1/jobs",
            Some(json!({"printer_id": voron_id, "file_id": file})),
        )
        .await;
    assert_eq!(status, 201, "queue: {res}");
    answers.push_str(&res.to_string());
    let job = res["job"]["job_id"].as_str().unwrap().to_owned();
    let (status, res) = w
        .server
        .loopback_as(
            Some(&token),
            "POST",
            &format!("/v1/jobs/{job}/request-print"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, 200, "request print: {res}");
    assert_eq!(res["job"]["state"], "awaiting_approval", "{res}");
    answers.push_str(&res.to_string());
    let approval = w.job(&job).await["approval_request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, req) = w
        .phone
        .call("GET", &format!("/v1/approvals/{approval}"), None)
        .await;
    assert_eq!(status, 200, "{req}");
    assert_eq!(req["approval_request"]["printer_id"], voron_id.as_str());
    answers.push_str(&req.to_string());
    assert!(moonraker.starts() == 0, "nothing before the approval");
    let (status, res) = w
        .phone
        .call(
            "POST",
            &format!("/v1/jobs/{job}/approve"),
            Some(json!({"approval_request_id": approval, "bed_clear_confirmed": true})),
        )
        .await;
    assert_eq!(status, 200, "approve: {res}");
    answers.push_str(&res.to_string());
    w.wait_job(&job, "printing", LONG).await;
    assert_eq!(moonraker.starts(), 1);
    assert!(
        moonraker.sim.files().iter().any(|f| f.ends_with(".gcode")),
        "the file was uploaded with the key: {:?}",
        moonraker.requests()
    );

    // Stop.
    let (status, res) = w
        .phone
        .call("POST", &format!("/v1/printers/{voron_id}/stop"), None)
        .await;
    assert_eq!(status, 202, "stop: {res}");
    answers.push_str(&res.to_string());
    wait_for("Klipper shut down", SHORT, || async {
        (moonraker.sim.klipper_state().1 == "shutdown").then_some(())
    })
    .await;
    let after = w.wait_job_final(&job, LONG).await;
    assert_ne!(after["state"], "completed", "{after}");
    answers.push_str(&after.to_string());
    // A stopped print never starts again by itself.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(moonraker.starts(), 1);

    answers.push_str(&everything_the_phone_reads(&w, &[&voron_id]).await);
    let mut socket = w.phone.socket().await;
    socket.drain(Duration::from_millis(500)).await;
    let socket_frames = serde_json::to_string(&socket.seen).unwrap();
    assert!(!answers.contains(&key), "the key in an answer");
    assert!(!socket_frames.contains(&key), "the key on the app socket");
    assert!(!bridge_reports(&w).contains(&key), "the key in a report");
    assert!(!logs::contains(&key), "the key in a log line");
    // It travelled once, in printer.add.
    let carried: Vec<Value> = w
        .proxy
        .commands()
        .into_iter()
        .filter(|c| c.json.to_string().contains(&key))
        .map(|c| c.json)
        .collect();
    assert_eq!(carried.len(), 1, "{carried:?}");
    assert_eq!(carried[0]["type"], "printer.add");
}
