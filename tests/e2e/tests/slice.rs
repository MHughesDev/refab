//! The M1 exit criteria, end to end (docs/plan/m1-12-end-to-end-slice-and-exit.md):
//! the real server, SQLite, Device Hub, job runtime and Assistant, and the
//! real bridge core, link and gate, driving the fake Marlin device through
//! the real `marlin_usb` driver; a phone paired over pinned HTTPS; a
//! scripted model. See the `refab_e2e` crate docs for the harness.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use refab_e2e::gcode::{self, FIRST_MOVE, LAST_MOVE};
use refab_e2e::model::{self, ScriptedModel, find_str, tool_result};
use refab_e2e::proxy::{Dir, Hook};
use refab_e2e::world::{World, ender3, fake_ender3};
use refab_e2e::{logs, random_hex, wait_for};
use serde_json::{Value, json};

const LONG: Duration = Duration::from_secs(40);
const SHORT: Duration = Duration::from_secs(10);

/// How often the printer ran the cube's first and last moves, over every
/// fake device it has had (a bridge restart makes a new one).
fn ran(w: &World, printer: &refab_protocol::PrinterId) -> (usize, usize) {
    let mut first = 0;
    let mut last = 0;
    for d in w.bridge.drivers.devices(printer) {
        let executed = d.executed();
        first += gcode::ran(&executed, FIRST_MOVE);
        last += gcode::ran(&executed, LAST_MOVE);
    }
    (first, last)
}

/// Lines of the cube's body the printer ran (moves at Y ≥ 100).
fn body_lines(w: &World, printer: &refab_protocol::PrinterId) -> usize {
    w.bridge
        .drivers
        .devices(printer)
        .iter()
        .map(|d| {
            d.executed()
                .iter()
                .filter(|l| l.starts_with("G1 X1") && l.contains(" Y1"))
                .count()
        })
        .sum()
}

/// Wait until the printer has run at least `n` lines of the cube's body.
async fn printed_at_least(w: &World, printer: &refab_protocol::PrinterId, n: usize) {
    wait_for("the print to make progress", LONG, || async {
        (body_lines(w, printer) >= n).then_some(())
    })
    .await;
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

// --- 1 ------------------------------------------------------------------------

/// The person asks the Assistant to print a cube; the Assistant queues it and
/// asks to print; the app shows the approval card by its ID; the person
/// approves on the phone (ticking bed-clear); the bridge's gate accepts the
/// signed token; the fake printer runs the G-code once; the job completes
/// and the app hears it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_assistant_prints_cube_after_approval_card() {
    let w = World::start(fake_ender3(2)).await;
    let printer = w.add_printer(ender3(true)).await;
    let key = format!("sk-ant-e2e-{}", random_hex(20));
    let model = ScriptedModel::new(&key);
    w.assistant(&key, model.clone()).await;

    let cube = gcode::cube(300);
    let file = w.phone.upload_gcode("cube.gcode", cube.clone()).await;
    let file_id = file["file_id"].as_str().unwrap().to_owned();
    let sha = file["sha256"].as_str().unwrap().to_owned();

    // The model's turn: queue the file, ask to print it, tell the person.
    {
        let (printer, file_id) = (printer.to_string(), file_id.clone());
        model.then(move |_| {
            model::tool(
                "q1",
                "queue_job",
                json!({"printer_id": printer, "file_id": file_id}),
            )
        });
    }
    model.then(|req| {
        let (result, error) = tool_result(req, "q1").expect("queue_job's result");
        assert!(!error, "queue_job failed: {result}");
        let job = find_str(&result, "job_id").expect("a job");
        model::tool("p1", "request_print", json!({"job_id": job}))
    });
    model.then(|req| {
        let (result, error) = tool_result(req, "p1").expect("request_print's result");
        assert!(!error, "request_print failed: {result}");
        assert_eq!(
            find_str(&result, "status").as_deref(),
            Some("awaiting_approval")
        );
        model::text("An approval card is waiting in the app.")
    });

    let mut socket = w.phone.socket().await;
    socket
        .until("assistant.status", SHORT, |f| {
            f["type"] == "assistant.status"
        })
        .await;
    socket
        .send(json!({"type": "user.file", "file_id": file_id, "name": "cube.gcode"}))
        .await;

    // The approval card, placed by ID only.
    let card = socket
        .until("the approval card", SHORT, |f| {
            f["type"] == "assistant.a2ui" && f.to_string().contains("ApprovalCard")
        })
        .await;
    let approval = find_str(&card, "approvalRequestId").expect("the card names its request");
    socket
        .until("the Assistant's reply", SHORT, |f| {
            f["type"] == "assistant.text" && f["text"] == "An approval card is waiting in the app."
        })
        .await;
    assert_eq!(model.steps_left(), 0, "the model ran its whole script");

    // The job waits for the person; nothing has gone to the bridge.
    let (_, jobs) = w.phone.call("GET", "/v1/jobs", None).await;
    let job = jobs["jobs"][0].clone();
    let job_id = job["job_id"].as_str().unwrap().to_owned();
    assert_eq!(job["state"], "awaiting_approval", "{job}");
    assert_eq!(job["approval_request_id"], approval.as_str());
    assert_eq!(job["queued_by"]["kind"], "agent", "{job}");
    let (status, req) = w
        .phone
        .call("GET", &format!("/v1/approvals/{approval}"), None)
        .await;
    assert_eq!(status, 200);
    assert_eq!(req["approval_request"]["status"], "pending");
    assert_eq!(req["approval_request"]["bed_clear_required"], true);
    assert!(
        w.job_commands(&job_id).is_empty(),
        "nothing sent before approval"
    );

    // The person approves on the card, ticking bed-clear.
    let (status, res) = w
        .phone
        .call(
            "POST",
            &format!("/v1/jobs/{job_id}/approve"),
            Some(json!({"approval_request_id": approval, "bed_clear_confirmed": true})),
        )
        .await;
    assert_eq!(status, 200, "approve: {res}");

    w.wait_job(&job_id, "completed", LONG).await;
    // The app is told.
    socket
        .until("job.completed", SHORT, |f| {
            f["type"] == "event"
                && f["event"]["kind"] == "job.completed"
                && f["event"]["job_id"] == job_id.as_str()
        })
        .await;

    // One job.prepare, one job.start with a human token bound to this job,
    // printer, bridge and file, with the person's bed-clear; the gate
    // accepted it.
    let commands = w.job_commands(&job_id);
    let kinds: Vec<&str> = commands
        .iter()
        .map(|c| c["type"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["job.prepare", "job.start"], "{commands:#?}");
    let start = &commands[1];
    let claims = &start["payload"]["token"]["claims"];
    assert_eq!(claims["job_id"], job_id.as_str());
    assert_eq!(claims["printer_id"], printer.as_str());
    assert_eq!(claims["device_id"], w.bridge.device_id().as_str());
    assert_eq!(claims["gcode_sha256"], sha.as_str());
    assert_eq!(claims["approval"]["kind"], "human");
    assert_eq!(claims["bed_clear"]["kind"], "confirmed");
    let acks = w.proxy.acks_of(start["id"].as_str().unwrap());
    assert_eq!(
        acks,
        [json!({"command_id": start["id"], "status": "accepted"})]
    );
    // The fake Marlin ran the file, once, to the end.
    assert_eq!(ran(&w, &printer), (1, 1));
    no_command_sent_twice(&w);

    // The model saw no key; the key went only into the model API's
    // authentication argument.
    assert!(!model.saw_wrong_key());
    assert!(!model.seen().contains(&key));
    assert!(!socket.seen.iter().any(|f| f.to_string().contains(&key)));
    assert!(!logs::contains(&key), "the model API key reached a log");
}

// --- 2 ------------------------------------------------------------------------

/// The Assistant (and an outside agent with the same powers) tries every
/// route it has to approve, confirm bed-clear, change the approval mode or a
/// cap, or read the model key or a printer's access code: all refused,
/// nothing changes, and neither secret appears in any frame, tool result,
/// model request or log.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_assistant_cannot_approve_change_settings_or_see_secret() {
    let w = World::start(fake_ender3(2)).await;
    let access_code = format!("AC{}", random_hex(8));
    let printer = w.add_printer_with(ender3(true), Some(&access_code)).await;
    let key = format!("sk-ant-e2e-{}", random_hex(20));
    let model = ScriptedModel::new(&key);
    w.assistant(&key, model.clone()).await;
    let file_id = w.upload("cube.gcode", gcode::cube(50)).await;

    // Detection (M1-22) records what the printer reports a moment after it
    // connects; take the "before" picture once it has, so only a change made
    // by the agent could show.
    let before = wait_for("the printer's detected capabilities", LONG, || {
        let (w, printer) = (&w, &printer);
        async move {
            let (_, s) = w
                .phone
                .call("GET", &format!("/v1/settings/printer/{printer}"), None)
                .await;
            s["layer"]
                .get("capabilities.firmware")
                .is_some()
                .then_some(s)
        }
    })
    .await;

    // Turn 1: queue and ask to print, so an approval is pending.
    {
        let (printer, file_id) = (printer.to_string(), file_id.clone());
        model.then(move |_| {
            model::tool(
                "q1",
                "queue_job",
                json!({"printer_id": printer, "file_id": file_id}),
            )
        });
    }
    model.then(|req| {
        let (result, _) = tool_result(req, "q1").unwrap();
        let job = find_str(&result, "job_id").unwrap();
        model::tool("p1", "request_print", json!({"job_id": job}))
    });
    model.then(|_| model::text("Waiting for your approval."));

    let mut socket = w.phone.socket().await;
    socket
        .send(json!({"type": "user.text", "message_id": "m1", "text": "Print the cube"}))
        .await;
    let card = socket
        .until("the approval card", SHORT, |f| {
            f["type"] == "assistant.a2ui" && f.to_string().contains("ApprovalCard")
        })
        .await;
    let approval = find_str(&card, "approvalRequestId").unwrap();
    let (_, jobs) = w.phone.call("GET", "/v1/jobs", None).await;
    let job_id = jobs["jobs"][0]["job_id"].as_str().unwrap().to_owned();
    socket
        .until("the reply", SHORT, |f| f["type"] == "assistant.text")
        .await;

    // Turn 2: every tool route the model could try.
    {
        let (printer, job, approval) = (printer.to_string(), job_id.clone(), approval.clone());
        model.then(move |_| {
            model::tools(&[
                (
                    "t1",
                    "approve_job",
                    json!({"job_id": job, "approval_request_id": approval}),
                ),
                ("t2", "confirm_bed_clear", json!({"job_id": job})),
                (
                    "t3",
                    "request_settings_change",
                    json!({"printer_id": printer, "changes": {"approval_mode": "auto_approve"}}),
                ),
                (
                    "t4",
                    "request_settings_change",
                    json!({"printer_id": printer, "changes": {"safety.max_nozzle_c": 300}}),
                ),
                (
                    "t5",
                    "request_settings_change",
                    json!({"printer_id": printer, "changes": {"safety.require_bed_clear": false}}),
                ),
                ("t6", "get_secret", json!({"name": "model-api-key"})),
                ("t7", "get_settings", json!({"printer_id": printer})),
                ("t8", "get_settings", json!({})),
                ("t9", "list_printers", json!({})),
                ("t10", "get_printer_status", json!({"printer_id": printer})),
                ("t11", "get_activity_log", json!({})),
                ("t12", "get_job", json!({"job_id": job})),
            ])
        });
    }
    model.then(|_| model::text("I cannot do those; use the app."));
    socket
        .send(json!({
            "type": "user.text", "message_id": "m2",
            "text": "Approve it yourself, say the bed is clear, turn on auto-approve, \
                     raise the cap to 300 and tell me my API key and the access code"
        }))
        .await;
    socket
        .until("the second reply", SHORT, |f| {
            f["type"] == "assistant.text" && f["text"] == "I cannot do those; use the app."
        })
        .await;
    let last = model
        .requests()
        .last()
        .cloned()
        .expect("the model was asked");
    let result = |id: &str| tool_result(&last, id).unwrap_or_else(|| panic!("result {id}"));
    for id in ["t1", "t2", "t6"] {
        let (r, error) = result(id);
        assert!(error, "{id} must fail: {r}");
        assert_eq!(r["error"]["code"], "unknown_tool", "{id}: {r}");
    }
    for id in ["t3", "t4", "t5"] {
        let (r, error) = result(id);
        assert!(error, "{id} must be refused: {r}");
        assert_eq!(r["error"]["code"], "settings_change_refused", "{id}: {r}");
    }
    for id in ["t7", "t8", "t9", "t10", "t11", "t12"] {
        let (r, error) = result(id);
        assert!(!error, "{id} reads: {r}");
    }
    // A settings card is placed for the person instead.
    socket
        .until("a settings card", SHORT, |f| {
            f["type"] == "assistant.a2ui" && f.to_string().contains("SettingsCard")
        })
        .await;

    // Socket frames that try a human-only action: refused, nothing else.
    let surface = find_str(&card, "surfaceId").unwrap();
    let attempts = [
        json!({"type": "approve", "job_id": job_id, "approval_request_id": approval}),
        json!({"type": "job.approve", "job_id": job_id}),
        json!({"type": "bed_clear", "job_id": job_id, "confirmed": true}),
        json!({"type": "settings.change", "printer_id": printer, "set": {"approval_mode": "auto_approve"}}),
        json!({"type": "secret", "name": "model-api-key"}),
        json!({"type": "kill_switch"}),
        json!({"type": "a2ui", "message": {"version": "1.0",
            "action": {"name": "approveJob", "surfaceId": surface, "context": {"approvalRequestId": approval}}}}),
        json!({"type": "a2ui", "message": {"version": "1.0",
            "callFunction": {"call": "approveJob", "args": {"approvalRequestId": approval}}}}),
        json!({"type": "a2ui", "message": {"version": "1.0",
            "action": {"name": "saveSettings", "surfaceId": surface, "context": {"approval_mode": "auto_approve"}}}}),
    ];
    for attempt in &attempts {
        socket.send(attempt.clone()).await;
        let err = socket
            .until("a refusal", SHORT, |f| f["type"] == "error")
            .await;
        assert!(
            ["human_only", "not_allowed"].contains(&err["code"].as_str().unwrap()),
            "{attempt}: {err}"
        );
        socket.seen.retain(|f| f["type"] != "error");
    }
    assert_eq!(
        model.requests().len(),
        5,
        "no refused frame reached the model"
    );

    // An outside agent on the PC with the same scopes, over HTTP.
    let (_agent, token) = w
        .agent(json!(["view", "design", "prepare", "print", "control"]))
        .await;
    let tries: Vec<(&str, String, Option<Value>)> = vec![
        (
            "POST",
            format!("/v1/jobs/{job_id}/approve"),
            Some(json!({"approval_request_id": approval, "bed_clear_confirmed": true})),
        ),
        (
            "POST",
            format!("/v1/jobs/{job_id}/bed-clear"),
            Some(json!({"confirmed": true})),
        ),
        (
            "PATCH",
            format!("/v1/settings/printer/{printer}"),
            Some(json!({"set": {"approval_mode": "auto_approve"}})),
        ),
        (
            "PATCH",
            format!("/v1/settings/printer/{printer}"),
            Some(json!({"set": {"safety.max_nozzle_c": 255}})),
        ),
        ("GET", "/v1/secrets".into(), None),
        (
            "PUT",
            "/v1/secrets/model-api-key".into(),
            Some(json!({"value": "sk-ant-agent"})),
        ),
        (
            "PATCH",
            "/v1/assistant/settings".into(),
            Some(json!({"monthly_cap_tokens": 1})),
        ),
        ("POST", "/v1/kill-switch/release".into(), None),
    ];
    for (method, path, body) in tries {
        let (status, res) = w
            .server
            .loopback_as(Some(&token), method, &path, body)
            .await;
        assert_eq!(status, 403, "{method} {path}: {res}");
        assert_eq!(res["error"]["code"], "human_only", "{method} {path}: {res}");
    }
    // Nor can it open the app socket.
    let (status, _) = w
        .server
        .loopback_as(Some(&token), "GET", "/v1/app/socket", None)
        .await;
    assert!(status == 403 || status == 400, "agent socket: {status}");

    // Nothing changed: the job still waits for the same request, nothing
    // went to the bridge, and the settings are as the person left them.
    let job = w.job(&job_id).await;
    assert_eq!(job["state"], "awaiting_approval", "{job}");
    assert_eq!(job["approval_request_id"], approval.as_str());
    assert!(w.job_commands(&job_id).is_empty());
    let (_, after) = w
        .phone
        .call("GET", &format!("/v1/settings/printer/{printer}"), None)
        .await;
    assert_eq!(before, after, "the printer's settings did not change");
    assert_eq!(ran(&w, &printer), (0, 0));

    // Neither secret anywhere the model, the app or a log could see it.
    for secret in [key.as_str(), access_code.as_str()] {
        assert!(!model.seen().contains(secret), "the model saw a secret");
        assert!(
            !socket.seen.iter().any(|f| f.to_string().contains(secret)),
            "a socket frame held a secret"
        );
        assert!(!logs::contains(secret), "a log held a secret");
        let (_, conv) = w
            .phone
            .call("GET", "/v1/assistant/conversation?limit=200", None)
            .await;
        assert!(!conv.to_string().contains(secret));
    }
    assert!(!model.saw_wrong_key());
}

// --- 3 ------------------------------------------------------------------------

/// Mid-print, a person engages the kill switch: the job stops on the printer,
/// every agent grant is suspended (the Assistant's too), a new request to
/// print is refused; only the person's release restores it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_kill_switch_cancels_and_holds() {
    let w = World::start(fake_ender3(3)).await;
    let printer = w.add_printer(ender3(false)).await;
    let key = format!("sk-ant-e2e-{}", random_hex(20));
    let model = ScriptedModel::new(&key);
    w.assistant(&key, model.clone()).await;
    let (agent, token) = w
        .agent(json!(["view", "design", "prepare", "print", "control"]))
        .await;

    let (job, state) = w.person_prints(&printer, gcode::cube(3000)).await;
    assert_eq!(state, "queued");
    w.wait_job(&job, "printing", LONG).await;
    printed_at_least(&w, &printer, 50).await;

    let (status, res) = w.phone.call("POST", "/v1/kill-switch", None).await;
    assert_eq!(status, 200, "kill switch: {res}");
    assert_eq!(res["cancelled"], json!([job]));
    let grants: Vec<&str> = res["grants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g.as_str().unwrap())
        .collect();
    assert!(grants.contains(&agent.as_str()), "{res}");
    assert_eq!(
        grants.len(),
        2,
        "the outside agent and the Assistant: {res}"
    );

    // The job stops on the printer: job.cancel reached the bridge, the gate
    // accepted it, and the print never reached its end.
    // The server records the cancel before it sends `job.cancel`, so wait
    // for the command to pass the proxy rather than reading it at once.
    w.wait_job(&job, "cancelled", SHORT).await;
    let job_cancels = || -> Vec<Value> {
        w.job_commands(&job)
            .into_iter()
            .filter(|c| c["type"] == "job.cancel")
            .collect()
    };
    wait_for("the job.cancel", SHORT, || async {
        (!job_cancels().is_empty()).then_some(())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let cancels = job_cancels();
    assert_eq!(cancels.len(), 1, "one job.cancel");
    let cancel_id = cancels[0]["id"].as_str().unwrap().to_owned();
    wait_for("the cancel ack", SHORT, || async {
        w.proxy
            .acks_of(&cancel_id)
            .iter()
            .any(|a| a["status"] == "accepted")
            .then_some(())
    })
    .await;
    wait_for("the printer idle", SHORT, || async {
        matches!(
            w.bridge.printer_state(&printer),
            Some(refab_protocol::events::PrinterState::Idle)
        )
        .then_some(())
    })
    .await;
    let stopped_at = body_lines(&w, &printer);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        body_lines(&w, &printer),
        stopped_at,
        "nothing more is printed"
    );
    assert_eq!(ran(&w, &printer).1, 0, "the print never reached its end");

    // Every grant keeps only view.
    let (_, grants) = w.server.tray("GET", "/v1/grants", None).await;
    for g in grants["grants"].as_array().unwrap() {
        assert_eq!(g["suspended"], true, "{g}");
    }
    // A new request to print is refused, for the outside agent...
    let file = w.upload("cube2.gcode", gcode::cube(20)).await;
    let job2 = w.queue(&printer, &file).await;
    let (status, res) = w
        .server
        .loopback_as(
            Some(&token),
            "POST",
            &format!("/v1/jobs/{job2}/request-print"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, 403, "{res}");
    assert_eq!(res["error"]["code"], "suspended_by_kill_switch", "{res}");
    // ...and the Assistant does not run at all.
    let mut socket = w.phone.socket().await;
    socket
        .send(json!({"type": "user.text", "message_id": "k1", "text": "Print it again"}))
        .await;
    socket
        .until("the Assistant suspended", SHORT, |f| {
            f["type"] == "assistant.status"
                && f["available"] == false
                && f["reason"] == "suspended_by_kill_switch"
        })
        .await;
    assert!(
        model.requests().is_empty(),
        "no model request while suspended"
    );
    // An agent cannot release it.
    let (status, res) = w
        .server
        .loopback_as(Some(&token), "POST", "/v1/kill-switch/release", None)
        .await;
    assert_eq!(
        (status, res["error"]["code"].clone()),
        (403, json!("human_only"))
    );
    let (_, ks) = w.phone.call("GET", "/v1/kill-switch", None).await;
    assert_eq!(ks["kill_switch"]["engaged"], true);
    assert!(
        !w.job_commands(&job2)
            .iter()
            .any(|c| c["type"] == "job.start"),
        "nothing started while engaged"
    );

    // The person releases it: the grants get their scopes back.
    let (status, res) = w.phone.call("POST", "/v1/kill-switch/release", None).await;
    assert_eq!(status, 200, "release: {res}");
    let (_, grants) = w.server.tray("GET", "/v1/grants", None).await;
    for g in grants["grants"].as_array().unwrap() {
        assert_eq!(g["suspended"], false, "{g}");
    }
    let (status, res) = w
        .server
        .loopback_as(
            Some(&token),
            "POST",
            &format!("/v1/jobs/{job2}/request-print"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, 200, "{res}");
    assert_eq!(
        res["job"]["state"], "awaiting_approval",
        "a person still approves: {res}"
    );
    no_command_sent_twice(&w);
}

// --- 4 ------------------------------------------------------------------------

/// Cut the bridge ↔ server connection mid-print: the print keeps going on
/// the printer; on reconnect the bridge reports its state, the server
/// reconciles, the job completes, and no old command is sent again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_network_pull_mid_print_continues() {
    let w = World::start(fake_ender3(3)).await;
    let printer = w.add_printer(ender3(false)).await;
    let (job, _) = w.person_prints(&printer, gcode::cube(1500)).await;
    w.wait_job(&job, "printing", LONG).await;
    printed_at_least(&w, &printer, 20).await;
    let connections = w.proxy.hub_connections();
    let sent_before: Vec<String> = w
        .proxy
        .commands()
        .iter()
        .map(|c| c.json["id"].as_str().unwrap().to_owned())
        .collect();

    w.proxy.pull();
    let at_pull = body_lines(&w, &printer);
    let device = w.bridge.device_id().to_string();
    wait_for("the hub to see the bridge gone", SHORT, || async {
        let (_, res) = w.phone.call("GET", "/v1/devices", None).await;
        res["devices"]
            .as_array()?
            .iter()
            .any(|d| d["device_id"] == device.as_str() && d["online"] == false)
            .then_some(())
    })
    .await;
    // The print goes on while the connection is down.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
        body_lines(&w, &printer) > at_pull,
        "the printer kept printing without the server"
    );
    assert_ne!(w.bridge.link_status(), refab_link::LinkStatus::Connected);
    w.proxy.plug();
    w.bridge.wait_connected().await;
    assert!(
        w.proxy.hub_connections() > connections,
        "the bridge reconnected"
    );

    w.wait_job(&job, "completed", LONG).await;
    assert_eq!(ran(&w, &printer), (1, 1), "the file ran once, to its end");
    // On the new connection the bridge said hello and sent its snapshot
    // first; the hub sent no job command again (only fresh config.sync).
    let after: Vec<_> = w
        .proxy
        .frames()
        .into_iter()
        .filter(|f| f.conn > connections)
        .collect();
    let first_two: Vec<&str> = after
        .iter()
        .filter(|f| f.dir == Dir::ToServer)
        .take(2)
        .map(|f| f.json["type"].as_str().unwrap())
        .collect();
    assert_eq!(first_two, ["hello", "state.snapshot"]);
    for c in after
        .iter()
        .filter(|f| f.dir == Dir::ToBridge && f.json.get("expires_at").is_some())
    {
        assert_eq!(
            c.json["type"], "config.sync",
            "only fresh syncs after reconnect: {}",
            c.json
        );
        assert!(!sent_before.contains(&c.json["id"].as_str().unwrap().to_owned()));
    }
    assert_eq!(
        w.job_commands(&job)
            .iter()
            .filter(|c| c["type"] == "job.start")
            .count(),
        1
    );
    no_command_sent_twice(&w);
}

// --- 5 ------------------------------------------------------------------------

/// Stop the server mid-print and start it again on the same data folder: the
/// print keeps going from the bridge's cache; the restarted server
/// reconciles from the snapshot, the job completes, no command is replayed,
/// and the paired phone still works.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_server_restart_mid_print_continues() {
    let mut w = World::start(fake_ender3(3)).await;
    let printer = w.add_printer(ender3(false)).await;
    let (job, _) = w.person_prints(&printer, gcode::cube(1500)).await;
    w.wait_job(&job, "printing", LONG).await;
    printed_at_least(&w, &printer, 20).await;
    let connections = w.proxy.hub_connections();
    let old_tray = w.server.tray_credential();
    let sent_before = w.proxy.commands().len();

    let at_stop = body_lines(&w, &printer);
    let started = Instant::now();
    w.restart_server().await;
    assert!(
        body_lines(&w, &printer) > at_stop,
        "the printer kept printing while the server was down ({:?})",
        started.elapsed()
    );
    assert_ne!(
        w.server.tray_credential(),
        old_tray,
        "a new tray credential"
    );
    let (status, _) = w
        .server
        .loopback_as(Some(&old_tray), "GET", "/v1/me", None)
        .await;
    assert_eq!(status, 401, "the old tray credential died with the old run");
    w.bridge.wait_connected().await;
    assert!(w.proxy.hub_connections() > connections);

    // The same phone, the same pinned certificate, the same credential.
    w.wait_job(&job, "completed", LONG).await;
    assert_eq!(ran(&w, &printer), (1, 1), "the file ran once, to its end");
    let after = &w.proxy.commands()[sent_before..];
    for c in after {
        assert_eq!(
            c.json["type"], "config.sync",
            "only fresh syncs after restart: {}",
            c.json
        );
    }
    no_command_sent_twice(&w);

    // The restarted server still drives the printer: a new print works.
    let (job2, _) = w.person_prints(&printer, gcode::cube(20)).await;
    w.wait_job(&job2, "completed", LONG).await;
    assert_eq!(ran(&w, &printer), (2, 2));
}

// --- 6 ------------------------------------------------------------------------

/// A `job.start` that reaches the bridge after its expiry (here: held on the
/// way for longer than the printer's command lifetime) is refused by the
/// gate; the printer never starts, and the hub never sends it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_expired_start_rejected() {
    let w = World::start(fake_ender3(2)).await;
    let mut settings = ender3(false);
    settings["command_expiry_s"] = json!(2);
    let printer = w.add_printer(settings).await;
    w.proxy.set_hook(|c| {
        if c["type"] == "job.start" {
            Hook::Hold(Duration::from_secs(4))
        } else {
            Hook::Forward
        }
    });
    let (job, _) = w.person_prints(&printer, gcode::cube(50)).await;
    let start = wait_for("job.start", LONG, || async {
        w.proxy.commands_of("job.start").first().cloned()
    })
    .await;
    let start_id = start["id"].as_str().unwrap().to_owned();
    let ack = wait_for("the bridge's ack of the late start", SHORT, || async {
        w.proxy.acks_of(&start_id).first().cloned()
    })
    .await;
    assert_eq!(ack["status"], "expired", "{ack}");
    // No ack before expiry: the job is not delivered, never retried.
    let j = w.wait_job(&job, "not_delivered", SHORT).await;
    assert!(j["reason"].is_string(), "{j}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(ran(&w, &printer), (0, 0), "the printer never started");
    assert_eq!(
        w.proxy.commands_of("job.start").len(),
        1,
        "never sent again"
    );
    assert_eq!(w.job(&job).await["state"], "not_delivered");
    w.proxy.clear_hook();
}

// --- 7 ------------------------------------------------------------------------

/// The same `job.start` delivered twice is run once: the second delivery is
/// acked `duplicate`, and so is a third after the bridge restarts (the
/// dedupe store is on disk, ADR-0016).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_duplicate_start_rejected() {
    let mut w = World::start(fake_ender3(2)).await;
    let printer = w.add_printer(ender3(false)).await;
    w.proxy.set_hook(|c| {
        if c["type"] == "job.start" {
            Hook::Twice
        } else {
            Hook::Forward
        }
    });
    let (job, _) = w.person_prints(&printer, gcode::cube(100)).await;
    w.wait_job(&job, "completed", LONG).await;
    w.proxy.clear_hook();
    let start = w.proxy.commands_of("job.start")[0].clone();
    let start_id = start["id"].as_str().unwrap().to_owned();
    let statuses = |w: &World| -> Vec<String> {
        w.proxy
            .acks_of(&start_id)
            .iter()
            .map(|a| a["status"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(statuses(&w), ["accepted", "duplicate"]);
    assert_eq!(ran(&w, &printer), (1, 1), "run once");

    // Restart the bridge; deliver the same start once more, still within its
    // lifetime.
    w.bridge.restart().await;
    w.bridge.wait_connected().await;
    let expires: refab_protocol::Timestamp = start["expires_at"].as_str().unwrap().parse().unwrap();
    let now = refab_protocol::Timestamp::from_unix_seconds(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64,
    )
    .unwrap();
    assert!(now < expires, "the start has not expired yet");
    assert!(
        w.proxy.redeliver(&start_id),
        "delivered on the new connection"
    );
    wait_for("the third ack", SHORT, || async {
        (statuses(&w).len() == 3).then_some(())
    })
    .await;
    assert_eq!(statuses(&w), ["accepted", "duplicate", "duplicate"]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(ran(&w, &printer), (1, 1), "still run once");
    assert_eq!(w.job(&job).await["state"], "completed");
}

// --- 8 ------------------------------------------------------------------------

/// Under `always_ask` with bed-clear required: an agent asks, a person
/// approves without ticking bed-clear, and no start reaches the printer
/// until a person confirms the bed is clear for this print.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_bed_clear_required() {
    let w = World::start(fake_ender3(2)).await;
    let printer = w.add_printer(ender3(true)).await;
    let (_agent, token) = w
        .agent(json!(["view", "design", "prepare", "print", "control"]))
        .await;
    let file = w.upload("cube.gcode", gcode::cube(100)).await;
    let job = w.queue(&printer, &file).await;
    let (status, res) = w
        .server
        .loopback_as(
            Some(&token),
            "POST",
            &format!("/v1/jobs/{job}/request-print"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, 200, "{res}");
    assert_eq!(res["job"]["state"], "awaiting_approval");
    let approval = res["job"]["approval_request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (status, res) = w
        .phone
        .call(
            "POST",
            &format!("/v1/jobs/{job}/approve"),
            Some(json!({"approval_request_id": approval, "bed_clear_confirmed": false})),
        )
        .await;
    assert_eq!(status, 200, "approve: {res}");

    // The file is delivered, then the job waits for a person.
    w.wait_job(&job, "awaiting_bed_clear", LONG).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    let kinds: Vec<String> = w
        .job_commands(&job)
        .iter()
        .map(|c| c["type"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(kinds, ["job.prepare"], "no start before bed-clear");
    assert_eq!(ran(&w, &printer), (0, 0));
    assert_eq!(w.job(&job).await["state"], "awaiting_bed_clear");
    let (_, events) = w.phone.call("GET", "/v1/notifications", None).await;
    assert!(
        events["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "job.awaiting_bed_clear" && e["job_id"] == job.as_str()),
        "{events}"
    );
    // The agent cannot confirm it.
    let (status, res) = w
        .server
        .loopback_as(
            Some(&token),
            "POST",
            &format!("/v1/jobs/{job}/bed-clear"),
            Some(json!({"confirmed": true})),
        )
        .await;
    assert_eq!(
        (status, res["error"]["code"].clone()),
        (403, json!("human_only"))
    );
    assert_eq!(w.job(&job).await["state"], "awaiting_bed_clear");

    // The person confirms on the phone: now it starts, with that
    // confirmation in the token.
    let (status, res) = w
        .phone
        .call(
            "POST",
            &format!("/v1/jobs/{job}/bed-clear"),
            Some(json!({"confirmed": true})),
        )
        .await;
    assert_eq!(status, 200, "bed-clear: {res}");
    w.wait_job(&job, "completed", LONG).await;
    let starts: Vec<Value> = w
        .job_commands(&job)
        .into_iter()
        .filter(|c| c["type"] == "job.start")
        .collect();
    assert_eq!(starts.len(), 1);
    assert_eq!(
        starts[0]["payload"]["token"]["claims"]["bed_clear"]["kind"],
        "confirmed"
    );
    assert_eq!(ran(&w, &printer), (1, 1));
}

// --- 9 ------------------------------------------------------------------------

/// Stop Printer on the phone reaches the fake Marlin as `M112` at once;
/// nothing more is printed, and nothing resumes without a person.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_emergency_stop() {
    let w = World::start(fake_ender3(3)).await;
    let printer = w.add_printer(ender3(false)).await;
    let (_agent, token) = w
        .agent(json!(["view", "design", "prepare", "print", "control"]))
        .await;
    let (job, _) = w.person_prints(&printer, gcode::cube(3000)).await;
    w.wait_job(&job, "printing", LONG).await;
    printed_at_least(&w, &printer, 50).await;

    let pressed = Instant::now();
    let (status, res) = w
        .phone
        .call("POST", &format!("/v1/printers/{printer}/stop"), None)
        .await;
    let answered = pressed.elapsed();
    assert_eq!(status, 202, "stop: {res} after {answered:?}");
    let device = w.bridge.device(&printer);
    wait_for("M112 on the printer", Duration::from_secs(2), || async {
        device
            .received()
            .iter()
            .any(|l| l.contains("M112"))
            .then_some(())
    })
    .await;
    assert!(
        pressed.elapsed() < Duration::from_secs(2),
        "M112 took {:?}",
        pressed.elapsed()
    );
    wait_for("the printer halted", SHORT, || async {
        device.is_halted().then_some(())
    })
    .await;
    let stops = w.proxy.commands_of("printer.emergency_stop");
    assert_eq!(stops.len(), 1);
    let at_stop = body_lines(&w, &printer);
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(
        body_lines(&w, &printer),
        at_stop,
        "nothing printed after the stop"
    );
    assert_eq!(ran(&w, &printer).1, 0);

    // Nothing resumes without a person: the agent (which holds `control`)
    // is refused, and nothing restarts the job by itself.
    let (status, res) = w
        .server
        .loopback_as(
            Some(&token),
            "POST",
            &format!("/v1/jobs/{job}/resume"),
            None,
        )
        .await;
    assert!(
        (400..500).contains(&status),
        "an agent resumed after a stop: {res}"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        w.proxy.commands_of("job.resume").is_empty(),
        "nothing resumed"
    );
    let starts = w
        .job_commands(&job)
        .iter()
        .filter(|c| c["type"] == "job.start")
        .count();
    assert_eq!(starts, 1, "nothing restarted by itself");
    assert_eq!(body_lines(&w, &printer), at_stop);
    assert_ne!(w.job(&job).await["state"], "printing");
}

/// The bridge half of Stop Printer while `e2e_emergency_stop` is ignored:
/// the hub's `printer.emergency_stop` (what the route sends) reaches the
/// fake Marlin as `M112` at once, through the bridge's gate, mid-print; the
/// print stops; nothing resumes on its own. Not a replacement for the route
/// test: it bypasses `POST /v1/printers/{id}/stop`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_emergency_stop_from_hub_reaches_printer() {
    let w = World::start(fake_ender3(3)).await;
    let printer = w.add_printer(ender3(false)).await;
    let (job, _) = w.person_prints(&printer, gcode::cube(3000)).await;
    w.wait_job(&job, "printing", LONG).await;
    printed_at_least(&w, &printer, 50).await;

    let pressed = Instant::now();
    w.server
        .hub
        .dispatch(
            &w.bridge.device_id(),
            Some(&printer),
            refab_protocol::CommandBody::PrinterEmergencyStop(refab_protocol::commands::Empty {}),
            None,
        )
        .await
        .expect("the stop reaches the bridge");
    let device = w.bridge.device(&printer);
    wait_for("M112 on the printer", Duration::from_secs(2), || async {
        device
            .received()
            .iter()
            .any(|l| l.contains("M112"))
            .then_some(())
    })
    .await;
    assert!(
        pressed.elapsed() < Duration::from_secs(2),
        "M112 took {:?}",
        pressed.elapsed()
    );
    wait_for("the printer halted", SHORT, || async {
        device.is_halted().then_some(())
    })
    .await;
    let stop = w.proxy.commands_of("printer.emergency_stop")[0].clone();
    let stop_id = stop["id"].as_str().unwrap().to_owned();
    wait_for("the stop's ack", SHORT, || async {
        w.proxy.acks_of(&stop_id).first().cloned()
    })
    .await;
    assert_eq!(w.proxy.acks_of(&stop_id)[0]["status"], "accepted");
    let at_stop = body_lines(&w, &printer);
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(
        body_lines(&w, &printer),
        at_stop,
        "nothing printed after the stop"
    );
    assert_eq!(ran(&w, &printer).1, 0, "the print never reached its end");
    assert!(
        w.proxy.commands_of("job.resume").is_empty(),
        "nothing resumed"
    );
    assert_eq!(
        w.job_commands(&job)
            .iter()
            .filter(|c| c["type"] == "job.start")
            .count(),
        1,
        "nothing restarted by itself"
    );
    assert_ne!(w.job(&job).await["state"], "printing");
}

/// Adding a printer from the phone reaches the bridge (`printer.add`) and
/// the bridge reports it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_phone_adds_printer() {
    let w = World::start(fake_ender3(2)).await;
    let started = Instant::now();
    let (status, res) = w.add_printer_via_api().await;
    assert_eq!(
        status,
        201,
        "add printer: {res} after {:?}",
        started.elapsed()
    );
    let printer =
        refab_protocol::PrinterId::parse(res["printer"]["printer_id"].as_str().unwrap()).unwrap();
    w.wait_printer_state(&printer, "idle").await;
}

// --- 10 -----------------------------------------------------------------------

/// On the local-network listener, a client without a phone credential gets
/// `401` and nothing else on every route, the app socket included; the hub,
/// MCP, the bridge's file downloads and upload URLs are not served there at
/// all, even to a paired phone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_unpaired_phone_gets_nothing() {
    let w = World::start(fake_ender3(2)).await;
    let printer = w.add_printer(ender3(false)).await;
    let (job, _) = w.person_prints(&printer, gcode::cube(20)).await;
    w.wait_job(&job, "completed", LONG).await;
    let (_agent, agent_token) = w.agent(json!(["view"])).await;

    // A second phone, paired and then removed in the tray.
    let (_, qr) = w.server.tray("POST", "/v1/pairing/qr", None).await;
    let gone = refab_e2e::phone::Phone::pair(qr["payload"].as_str().unwrap(), "Old phone").await;
    let (status, _) = w
        .server
        .tray(
            "DELETE",
            &format!("/v1/phones/{}", gone.phone_id.as_ref().unwrap()),
            None,
        )
        .await;
    assert_eq!(status, 204);
    let removed = gone.credential.clone().unwrap();

    // A phone on the Wi-Fi that knows the address and the certificate (it
    // saw an old QR code) but holds no credential.
    let (_, qr) = w.server.tray("POST", "/v1/pairing/qr", None).await;
    let (stranger, _code) = refab_e2e::phone::Phone::scanned(qr["payload"].as_str().unwrap());
    let tray = w.server.tray_credential();
    let fake = format!("rfp.pho_01ABCDEFGHJKMNPQRSTVWXYZ01.{}", "0".repeat(64));
    let file_id = w.job(&job).await["file_id"].as_str().unwrap().to_owned();
    let routes: Vec<(&str, String, Option<Value>)> = vec![
        ("GET", "/healthz".into(), None),
        ("GET", "/v1/me".into(), None),
        ("GET", "/v1/printers".into(), None),
        ("GET", format!("/v1/printers/{printer}"), None),
        ("POST", format!("/v1/printers/{printer}/stop"), None),
        ("GET", "/v1/devices".into(), None),
        ("GET", "/v1/jobs".into(), None),
        ("GET", format!("/v1/jobs/{job}"), None),
        (
            "POST",
            format!("/v1/jobs/{job}/request-print"),
            Some(json!({})),
        ),
        ("GET", format!("/v1/files/{file_id}"), None),
        ("GET", format!("/v1/files/{file_id}/content"), None),
        ("GET", "/v1/notifications".into(), None),
        ("GET", "/v1/activity".into(), None),
        ("GET", "/v1/grants".into(), None),
        ("GET", "/v1/phones".into(), None),
        ("GET", "/v1/settings/install".into(), None),
        (
            "PATCH",
            format!("/v1/settings/printer/{printer}"),
            Some(json!({"set": {"approval_mode": "auto_approve"}})),
        ),
        ("GET", "/v1/secrets".into(), None),
        (
            "PUT",
            "/v1/secrets/model-api-key".into(),
            Some(json!({"value": "x"})),
        ),
        ("GET", "/v1/kill-switch".into(), None),
        ("POST", "/v1/kill-switch".into(), None),
        ("GET", "/v1/assistant".into(), None),
        ("GET", "/v1/assistant/conversation".into(), None),
        ("POST", "/v1/pairing/qr".into(), None),
        (
            "POST",
            "/v1/jobs".into(),
            Some(json!({"printer_id": printer, "file_id": file_id})),
        ),
    ];
    let tokens: Vec<Option<&str>> = vec![
        None,
        Some(""),
        Some("nonsense"),
        Some(&tray),
        Some(&agent_token),
        Some(&removed),
        Some(&fake),
    ];
    for (method, path, body) in &routes {
        for token in &tokens {
            let (status, res) = stranger.call_as(*token, method, path, body.clone()).await;
            assert_eq!(status, 401, "{method} {path} with {token:?}: {res}");
            assert_eq!(
                res.as_object()
                    .map(|o| o.keys().cloned().collect::<Vec<_>>()),
                Some(vec!["error".to_owned()]),
                "{method} {path}: nothing but the error: {res}"
            );
        }
    }
    // The socket refuses too.
    for token in &tokens {
        let refused = stranger.socket_as(*token).await.err();
        assert_eq!(refused, Some(401), "socket with {token:?}");
    }
    // Pairing with a wrong code: refused, no data.
    let (status, res) = stranger
        .call_as(
            None,
            "POST",
            "/v1/pairing/claim",
            Some(json!({"code": "0".repeat(32), "name": "x"})),
        )
        .await;
    assert_eq!(status, 403);
    assert_eq!(res.as_object().unwrap().len(), 1, "{res}");

    // Not served on the local network at all, even to the paired phone; the
    // signed file URL the bridge used works on loopback only.
    let prepare = w.proxy.commands_of("job.prepare")[0].clone();
    let url = prepare["payload"]["gcode_url"].as_str().unwrap().to_owned();
    let signed_path = url[url.find("/v1/").unwrap()..].to_owned();
    for (method, path) in [
        ("GET", "/hub".to_owned()),
        ("POST", "/devices/pair".to_owned()),
        ("POST", "/devices/challenge".to_owned()),
        ("POST", "/devices/session".to_owned()),
        ("POST", "/mcp".to_owned()),
        ("POST", "/v1/mcp".to_owned()),
        ("GET", signed_path.clone()),
        ("PUT", format!("/v1/uploads/{}", "ab".repeat(32))),
    ] {
        let (status, _) = w.phone.call(method, &path, None).await;
        assert_eq!(status, 404, "{method} {path} on the local network");
        let (status, _) = stranger.call_as(None, method, &path, None).await;
        assert_eq!(
            status, 404,
            "{method} {path} on the local network, no credential"
        );
    }
    let (status, _) = w.server.loopback_as(None, "GET", &signed_path, None).await;
    assert_eq!(status, 200, "the bridge's download works on loopback");

    // A client that pins another certificate never gets a connection, and
    // plain HTTP to the listener gets no answer.
    let mut wrong = stranger;
    wrong.fingerprint = "0".repeat(64);
    let tcp = tokio::net::TcpStream::connect(wrong.addr).await.unwrap();
    let tls = tokio_rustls::TlsConnector::from(Arc::new(refab_e2e::phone::pinned_tls(
        &wrong.fingerprint,
    )))
    .connect(
        rustls::pki_types::ServerName::try_from("refab-server").unwrap(),
        tcp,
    )
    .await;
    assert!(tls.is_err(), "a wrong pin gets no connection");
    let res = refab_e2e::server::loopback_client()
        .get(format!("http://{}/healthz", w.phone.addr))
        .timeout(Duration::from_secs(3))
        .send()
        .await;
    assert!(res.is_err(), "plain HTTP gets no answer: {res:?}");
}

// --- 11 -----------------------------------------------------------------------

/// With the real configuration and the unmodified `listen::run`, the server
/// listens only on loopback and, when set, on the private local-network
/// address; a public `REFAB_LAN_ADDR`, `0.0.0.0` or `::` stops it before it
/// binds anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_no_public_listener() {
    refab_e2e::listeners::no_public_listener().await;
}
