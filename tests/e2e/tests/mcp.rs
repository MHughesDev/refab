//! An outside agent on the PC over MCP, end to end (M3-01; mcp-tools spec,
//! "Transports"): the stdio launcher an agent such as Claude Code starts
//! (`refab-api mcp`, here in this process on pipes) forwards to the real
//! server's `/v1/mcp` on 127.0.0.1 with the grant token a person made in the
//! tray. The agent uploads a cube, queues it and asks to print it; it
//! cannot approve or confirm bed-clear through any tool or route; the
//! person approves on the phone, and the bridge's gate accepts the human
//! token.

use std::time::Duration;

use refab_api::mcp::stdio::Launcher;
use refab_e2e::gcode;
use refab_e2e::logs;
use refab_e2e::server::loopback_client;
use refab_e2e::world::{World, ender3, fake_ender3};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines};

const LONG: Duration = Duration::from_secs(40);
const SHORT: Duration = Duration::from_secs(10);

/// An MCP client on the launcher's standard input and output.
struct Agent {
    stdin: DuplexStream,
    stdout: Lines<BufReader<DuplexStream>>,
    task: tokio::task::JoinHandle<Result<(), String>>,
    next: u64,
}

impl Agent {
    /// Start the launcher as an agent would: the token in
    /// `REFAB_AGENT_TOKEN`, the server's loopback port.
    fn start(token: &str, w: &World) -> Agent {
        let token = token.to_owned();
        let listen = w.server.loopback().to_string();
        let env = move |name: &str| match name {
            "REFAB_AGENT_TOKEN" => Some(token.clone()),
            "REFAB_LISTEN_ADDR" => Some(listen.clone()),
            _ => None,
        };
        let launcher = Launcher::from_lookup(&env).expect("the launcher starts");
        let (stdin, launcher_in) = tokio::io::duplex(1 << 20);
        let (launcher_out, stdout) = tokio::io::duplex(1 << 20);
        let task = tokio::spawn(launcher.run(BufReader::new(launcher_in), launcher_out));
        Agent {
            stdin,
            stdout: BufReader::new(stdout).lines(),
            task,
            next: 1,
        }
    }

    async fn send(&mut self, message: &Value) {
        let line = format!("{message}\n");
        self.stdin.write_all(line.as_bytes()).await.unwrap();
    }

    /// A request and its answer.
    async fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next;
        self.next += 1;
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        loop {
            let line = tokio::time::timeout(SHORT, self.stdout.next_line())
                .await
                .expect("an answer in time")
                .unwrap()
                .expect("the launcher is running");
            let answer: Value = serde_json::from_str(&line).expect("one JSON message per line");
            if answer["id"] == id {
                return answer;
            }
        }
    }

    /// A tool call: its structured result and whether it is an error.
    async fn call(&mut self, name: &str, arguments: Value) -> (Value, bool) {
        let answer = self
            .request("tools/call", json!({"name": name, "arguments": arguments}))
            .await;
        let result = &answer["result"];
        assert!(result.is_object(), "{name}: {answer}");
        (
            result["structuredContent"].clone(),
            result["isError"].as_bool().unwrap_or(false),
        )
    }

    async fn stop(self) {
        drop(self.stdin);
        let done = tokio::time::timeout(SHORT, self.task).await.unwrap();
        assert!(matches!(done, Ok(Ok(()))), "{done:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn e2e_mcp_agent_queues_and_requests_print_but_cannot_approve() {
    let w = World::start(fake_ender3(2)).await;
    let printer = w.add_printer(ender3(true)).await;
    // A person makes the agent's grant in the tray; its token is shown once.
    let (agent_id, token) = w
        .agent(json!(["view", "design", "prepare", "print", "control"]))
        .await;

    let mut agent = Agent::start(&token, &w);
    let init = agent
        .request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "claude-code", "version": "2.0"}
            }),
        )
        .await;
    assert_eq!(init["result"]["serverInfo"]["name"], "refab", "{init}");
    agent
        .send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
        .await;
    let list = agent.request("tools/list", json!({})).await;
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    for needed in ["upload_file", "queue_job", "request_print", "get_job"] {
        assert!(names.contains(&needed), "{needed} in {names:?}");
    }
    assert!(!names.iter().any(|n| n.contains("approve")), "{names:?}");

    // Upload the cube through the one-time URL on 127.0.0.1.
    let (upload, is_error) = agent
        .call(
            "upload_file",
            json!({"name": "cube.gcode", "kind": "gcode"}),
        )
        .await;
    assert!(!is_error, "{upload}");
    let url = upload["upload_url"].as_str().unwrap();
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    let res = loopback_client()
        .put(url)
        .body(gcode::cube(50))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 201);
    let file_id = upload["file_id"].as_str().unwrap();

    // Queue it and ask to print: the printer asks a person.
    let (queued, is_error) = agent
        .call(
            "queue_job",
            json!({"printer_id": printer, "file_id": file_id}),
        )
        .await;
    assert!(!is_error, "{queued}");
    let job_id = queued["job"]["job_id"].as_str().unwrap().to_owned();
    let (asked, is_error) = agent.call("request_print", json!({"job_id": job_id})).await;
    assert!(!is_error, "{asked}");
    assert_eq!(asked["status"], "awaiting_approval", "{asked}");

    // The agent cannot approve or confirm bed-clear: no tool, and the human
    // routes refuse its token; a settings change is refused too.
    for name in ["approve_job", "confirm_bed_clear", "approve"] {
        let (result, is_error) = agent.call(name, json!({"job_id": job_id})).await;
        assert!(is_error);
        assert_eq!(result["code"], "unknown_tool", "{name}");
    }
    let (result, is_error) = agent
        .call(
            "request_settings_change",
            json!({"printer_id": printer, "changes": {"approval_mode": "auto_approve"}}),
        )
        .await;
    assert!(is_error, "{result}");
    assert_eq!(result["code"], "settings_change_refused", "{result}");
    let approval = w.job(&job_id).await["approval_request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    for (path, body) in [
        (
            format!("/v1/jobs/{job_id}/approve"),
            json!({"approval_request_id": approval, "bed_clear_confirmed": true}),
        ),
        (format!("/v1/jobs/{job_id}/bed-clear"), json!({})),
    ] {
        let (status, res) = w
            .server
            .loopback_as(Some(&token), "POST", &path, Some(body))
            .await;
        assert_eq!(status, 403, "{path}: {res}");
        assert_eq!(res["error"]["code"], "human_only", "{res}");
    }
    let (job, _) = agent.call("get_job", json!({"job_id": job_id})).await;
    assert_eq!(job["job"]["state"], "awaiting_approval", "{job}");
    assert_eq!(job["job"]["queued_by"]["kind"], "agent", "{job}");
    assert!(
        w.job_commands(&job_id).is_empty(),
        "nothing reached the bridge before a person approved"
    );

    // The person approves on the phone, ticking bed-clear; it prints.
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
    let start = w
        .job_commands(&job_id)
        .into_iter()
        .find(|c| c["type"] == "job.start")
        .expect("one job.start");
    assert_eq!(
        start["payload"]["token"]["claims"]["approval"]["kind"],
        "human"
    );
    let (job, _) = agent.call("get_job", json!({"job_id": job_id})).await;
    assert_eq!(job["job"]["state"], "completed", "{job}");
    agent.stop().await;

    // The activity log names the grant for every call; the token is in no
    // log.
    let (status, log) = w.server.tray("GET", "/v1/activity?limit=200", None).await;
    assert_eq!(status, 200, "{log}");
    let calls: Vec<&Value> = log["activity"]
        .as_array()
        .expect("entries")
        .iter()
        .filter(|e| e["action"] == "tool.called")
        .collect();
    assert!(calls.len() >= 8, "{log}");
    for e in &calls {
        assert_eq!(e["actor_id"], agent_id.as_str(), "{e}");
    }
    assert!(!logs::contains(&token), "the grant token reached a log");
}
