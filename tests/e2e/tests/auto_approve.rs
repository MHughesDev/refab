//! M2-06 end to end: auto-approve (ADR-0047, `safety-policy.md`
//! "Auto-approve"). An agent's job starts with no person on the fake
//! Marlin printer when a person turned the mode on with the standing
//! acknowledgment and ticked "Allow auto-approve" on the PC; after Stop
//! Printer, it needs a person again.

use std::time::Duration;

use refab_e2e::gcode::{self, FIRST_MOVE, LAST_MOVE};
use refab_e2e::wait_for;
use refab_e2e::world::{World, ender3, fake_ender3};
use serde_json::{Value, json};

const LONG: Duration = Duration::from_secs(40);
const SHORT: Duration = Duration::from_secs(10);

/// The agent queues `file` on `printer` and asks to print it; the job and
/// the request's answer.
async fn agent_prints(
    w: &World,
    token: &str,
    printer: &refab_protocol::PrinterId,
    file: &str,
) -> (String, Value) {
    let (status, res) = w
        .server
        .loopback_as(
            Some(token),
            "POST",
            "/v1/jobs",
            Some(json!({"printer_id": printer, "file_id": file})),
        )
        .await;
    assert_eq!(status, 201, "queue: {res}");
    let job = res["job"]["job_id"].as_str().unwrap().to_owned();
    let (status, res) = w
        .server
        .loopback_as(
            Some(token),
            "POST",
            &format!("/v1/jobs/{job}/request-print"),
            Some(json!({})),
        )
        .await;
    assert_eq!(status, 200, "request print: {res}");
    (job, res)
}

/// The printer's settings as the phone sees them.
async fn settings(w: &World, printer: &refab_protocol::PrinterId) -> Value {
    let (status, res) = w
        .phone
        .call("GET", &format!("/v1/settings/printer/{printer}"), None)
        .await;
    assert_eq!(status, 200, "settings: {res}");
    res
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_auto_approve_starts_without_a_person_until_stop() {
    let w = World::start(fake_ender3(2)).await;
    // Bed-clear required: under auto-approve the standing acknowledgment
    // stands in for the person's confirmation.
    let printer = w.add_printer(ender3(true)).await;
    let (agent, token) = w
        .agent(json!(["view", "design", "prepare", "print", "control"]))
        .await;

    // The agent cannot turn it on (rule 6).
    let (status, res) = w
        .server
        .loopback_as(
            Some(&token),
            "PATCH",
            &format!("/v1/settings/printer/{printer}"),
            Some(json!({"set": {
                "approval_mode": "auto_approve",
                "auto_approve.bed_clear_ack": true,
                "auto_approve.max_jobs_per_day": 100,
            }})),
        )
        .await;
    assert!((400..500).contains(&status), "an agent wrote it: {res}");

    // A person turns it on in the app, with the acknowledgment; the server
    // fills in who and when.
    let (status, res) = w
        .phone
        .call(
            "PATCH",
            &format!("/v1/settings/printer/{printer}"),
            Some(json!({"set": {
                "approval_mode": "auto_approve",
                "auto_approve.allowed_agents": [agent],
                "auto_approve.materials": ["PLA"],
                "auto_approve.bed_clear_ack": true,
            }})),
        )
        .await;
    assert_eq!(status, 200, "turn on: {res}");
    // And ticks "Allow auto-approve" in the tray on the PC.
    w.bridge
        .core
        .set_allow_auto_approve(&printer, true)
        .expect("tick");
    wait_for("the hub to see the tick", SHORT, || async {
        (settings(&w, &printer).await["local"]["allow_auto_approve"] == true).then_some(())
    })
    .await;

    // The agent's job starts with no person: no approval request, no
    // bed-clear wait, a standing token.
    let file = w.upload("cube.gcode", gcode::cube(100)).await;
    let (job, res) = agent_prints(&w, &token, &printer, &file).await;
    assert_ne!(res["job"]["state"], "awaiting_approval", "{res}");
    assert!(res["job"]["approval_request_id"].is_null(), "{res}");
    w.wait_job(&job, "completed", LONG).await;
    let starts = w
        .job_commands(&job)
        .into_iter()
        .filter(|c| c["type"] == "job.start")
        .count();
    assert_eq!(starts, 1);
    let executed = w.bridge.device(&printer).executed();
    assert_eq!(gcode::ran(&executed, FIRST_MOVE), 1);
    assert_eq!(gcode::ran(&executed, LAST_MOVE), 1);
    // A finished print keeps it on.
    assert_eq!(
        settings(&w, &printer).await["resolved"]["approval_mode"],
        "auto_approve"
    );

    // Stop Printer on the phone ends it.
    let (status, res) = w
        .phone
        .call("POST", &format!("/v1/printers/{printer}/stop"), None)
        .await;
    assert_eq!(status, 202, "stop: {res}");
    wait_for("auto-approve off", SHORT, || async {
        let s = settings(&w, &printer).await;
        (s["resolved"]["approval_mode"] == "always_ask"
            && s["resolved"]["auto_approve"]["bed_clear_ack"].is_null())
        .then_some(())
    })
    .await;
    let (_, events) = w.phone.call("GET", "/v1/notifications", None).await;
    assert!(
        events["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "auto_approve.off"),
        "{events}"
    );

    // The agent's next job needs a person again, and nothing starts.
    let (job2, res) = agent_prints(&w, &token, &printer, &file).await;
    assert_eq!(res["job"]["state"], "awaiting_approval", "{res}");
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(
        !w.job_commands(&job2)
            .iter()
            .any(|c| c["type"] == "job.start"),
        "a start without a person"
    );
    assert_eq!(w.job(&job2).await["state"], "awaiting_approval");
}
