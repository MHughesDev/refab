//! Best-printer routing end to end (M2-05; ADR-0046; jobs-api spec,
//! "Routing (M2)"): two fake Ender 3s on the real bridge, one busy
//! printing; an outside agent queues a model with `printer: "best"` over
//! MCP, and the router picks the idle one. The approval the person sees
//! names that printer and the G-code sliced for it; the bridge's gate
//! accepts the token minted for exactly that printer and G-code.

use std::time::Duration;

use refab_e2e::gcode;
use refab_e2e::p1::{self, McpAgent};
use refab_e2e::world::{World, ender3, fake_ender3};
use serde_json::json;

const LONG: Duration = Duration::from_secs(40);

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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_best_picks_the_idle_printer_and_the_approval_names_it() {
    let w = World::start(fake_ender3(5)).await;
    p1::start_slicer(&w);
    let busy = w.add_printer(ender3(false)).await;
    let idle = w.add_printer(ender3(false)).await;

    // The person starts a long print on one printer.
    let (first, _) = w.person_prints(&busy, gcode::cube(4000)).await;
    w.wait_job(&first, "printing", LONG).await;

    // A model, uploaded from the phone.
    let (status, file) = w
        .phone
        .post_bytes(
            "/v1/files?kind=mesh&name=bracket.stl",
            "model/stl",
            box_stl(40.0, 20.0, 10.0),
        )
        .await;
    assert_eq!(status, 201, "upload: {file}");
    let model = file["file"]["file_id"].as_str().unwrap().to_owned();

    let (_, token) = w.agent(json!(["view", "prepare", "print"])).await;
    let agent = McpAgent::new(&w, &token);

    // The router's dry run already names the idle printer.
    let pick = agent
        .ok("pick_best_printer", json!({"file_id": model}))
        .await;
    assert_eq!(pick["printer_id"], idle.as_str(), "{pick}");
    let busy_row = pick["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["printer_id"] == busy.as_str())
        .expect("the busy printer is ranked too");
    assert_eq!(busy_row["jobs_ahead"], 1, "{pick}");

    // queue_job with best: sliced for the idle printer.
    let queued = agent
        .ok("queue_job", json!({"printer": "best", "file_id": model}))
        .await;
    let job = queued["job"]["job_id"].as_str().unwrap().to_owned();
    assert_eq!(queued["job"]["printer_id"], idle.as_str(), "{queued}");
    assert_eq!(queued["job"]["routing"], "best");
    assert_eq!(queued["job"]["routed"]["reason"], "picked");
    let ready = w.wait_job(&job, "ready", LONG).await;
    assert!(ready["slice_profile_sha256"].is_string(), "{ready}");

    // request_print: the person is asked, for that printer.
    let asked = agent.ok("request_print", json!({"job_id": job})).await;
    assert_eq!(asked["status"], "awaiting_approval", "{asked}");
    let job_view = w.job(&job).await;
    let approval = job_view["approval_request_id"]
        .as_str()
        .expect("a pending approval")
        .to_owned();
    let (status, req) = w
        .phone
        .call("GET", &format!("/v1/approvals/{approval}"), None)
        .await;
    assert_eq!(status, 200, "{req}");
    let req = &req["approval_request"];
    assert_eq!(req["printer_id"], idle.as_str(), "{req}");
    assert_eq!(req["routed"], true, "the card says Picked for you");
    let sha = req["gcode_sha256"]
        .as_str()
        .expect("the G-code it approves");
    assert!(
        w.job_commands(&job).is_empty(),
        "nothing sent before approval"
    );

    let (status, res) = w
        .phone
        .call(
            "POST",
            &format!("/v1/jobs/{job}/approve"),
            Some(json!({"approval_request_id": approval, "bed_clear_confirmed": false})),
        )
        .await;
    assert_eq!(status, 200, "approve: {res}");
    w.wait_job(&job, "completed", LONG).await;

    // The token is for the approved printer and G-code, and the gate took it.
    let commands = w.job_commands(&job);
    let start = commands
        .iter()
        .find(|c| c["type"] == "job.start")
        .expect("a job.start");
    let claims = &start["payload"]["token"]["claims"];
    assert_eq!(claims["printer_id"], idle.as_str());
    assert_eq!(claims["gcode_sha256"], sha);
    assert_eq!(claims["approval"]["kind"], "human");
    let acks = w.proxy.acks_of(start["id"].as_str().unwrap());
    assert_eq!(acks[0]["status"], "accepted", "{acks:?}");
    // The busy printer's print went on undisturbed.
    assert_eq!(w.job(&first).await["printer_id"], busy.as_str());
}
