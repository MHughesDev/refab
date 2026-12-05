//! W-04's commands against a stand-in server that records every request:
//! `Print a file` and `Print again` create the job and ask for approval, and
//! no request they send approves, confirms the bed or touches settings.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use refab_bridge_core::protocol::{Secret, TokenKeySet};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;
use crate::channel::Ready;

const CREDENTIAL: &str = "rft.0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const PRINTER: &str = "prn_01JD7X8K3M5N6P7Q8R9S0T1V2W";
const FILE: &str = "fil_01JD7X8K3M5N6P7Q8R9S0T1V2W";
const JOB: &str = "job_01JD7X8K3M5N6P7Q8R9S0T1V2W";
const OLD_JOB: &str = "job_01JD7X8K3M5N6P7Q8R9S0T1OLD";

#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    body: Vec<u8>,
}

type Reply = (u16, Vec<u8>);

/// A stand-in server: `reply` answers each request.
async fn server(
    reply: impl Fn(&Seen, usize) -> Reply + Send + Sync + 'static,
) -> (SocketAddr, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let record = seen.clone();
    let reply = Arc::new(reply);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let record = record.clone();
            let reply = reply.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut byte = [0u8; 1];
                while !buf.ends_with(b"\r\n\r\n") {
                    if socket.read(&mut byte).await.unwrap_or(0) == 0 {
                        return;
                    }
                    buf.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&buf).into_owned();
                let mut lines = head.split("\r\n");
                let mut first = lines.next().unwrap_or_default().split(' ');
                let method = first.next().unwrap_or_default().to_owned();
                let path = first.next().unwrap_or_default().to_owned();
                let length = lines
                    .filter_map(|l| l.split_once(':'))
                    .find(|(n, _)| n.trim().eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.trim().parse().ok())
                    .unwrap_or(0usize);
                let mut body = vec![0u8; length];
                let _ = socket.read_exact(&mut body).await;
                let s = Seen { method, path, body };
                let n = {
                    let mut r = record.lock().unwrap();
                    r.push(s.clone());
                    r.len()
                };
                let (status, answer) = reply(&s, n);
                let head = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    answer.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(&answer).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (addr, seen)
}

fn client(addr: SocketAddr) -> TrayClient {
    TrayClient::new(&Ready {
        loopback: addr,
        lan: None,
        cert_fingerprint: "0".repeat(64),
        tray_credential: Secret::new(CREDENTIAL.to_owned()),
        token_keys: TokenKeySet { keys: vec![] },
    })
}

fn job(id: &str, state: &str) -> Value {
    json!({"job": {"job_id": id, "printer_id": PRINTER, "file_id": FILE, "name": "cube", "state": state}})
}

fn ok(v: Value) -> Reply {
    (200, v.to_string().into_bytes())
}

/// A server that plays the jobs routes; `first_state` is what
/// `POST /v1/jobs` answers (`ready`, or `slicing`, then `ready`).
fn jobs_server(
    first_state: &'static str,
) -> impl Fn(&Seen, usize) -> Reply + Send + Sync + 'static {
    let polls = Arc::new(Mutex::new(0));
    move |s, _| match (s.method.as_str(), s.path.as_str()) {
        ("POST", p) if p.starts_with("/v1/files?") => (
            201,
            json!({"file": {"file_id": FILE}}).to_string().into_bytes(),
        ),
        ("POST", "/v1/jobs") => (201, job(JOB, first_state).to_string().into_bytes()),
        ("GET", p) if p == format!("/v1/jobs/{JOB}") => {
            let mut n = polls.lock().unwrap();
            *n += 1;
            ok(job(JOB, if *n < 2 { "slicing" } else { "ready" }))
        }
        ("GET", p) if p == format!("/v1/jobs/{OLD_JOB}") => ok(job(OLD_JOB, "completed")),
        ("POST", p) if p == format!("/v1/jobs/{JOB}/request-print") => {
            ok(job(JOB, "awaiting_approval"))
        }
        _ => (
            404,
            br#"{"error":{"code":"not_found","message":"no"}}"#.to_vec(),
        ),
    }
}

/// No request approves, denies, confirms the bed, or changes a setting or
/// the approval mode.
fn assert_never_approves(seen: &[Seen]) {
    for s in seen {
        for word in [
            "approve",
            "deny",
            "bed-clear",
            "settings",
            "approval",
            "resume",
            "secrets",
        ] {
            assert!(!s.path.contains(word), "{} {} was sent", s.method, s.path);
        }
        let body = String::from_utf8_lossy(&s.body);
        assert!(!body.contains("bed_clear_confirmed"), "{body}");
        assert!(!body.contains("approval_mode"), "{body}");
    }
}

fn temp_file(name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "refab-desk-{}-{}",
        std::process::id(),
        crate::data::stamp_now()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

const FAST: Duration = Duration::from_millis(5);

#[tokio::test]
async fn print_a_file_creates_job_and_waits_for_approval() {
    let (addr, seen) = server(jobs_server("ready")).await;
    let c = client(addr);
    let path = temp_file("cube one.gcode", b"G28\nG1 X10\n");
    let answer = print_file(Some(&c), &path, PRINTER, SLICE_WAIT, FAST)
        .await
        .unwrap();
    assert_eq!(answer["state"], "awaiting_approval");

    let seen = seen.lock().unwrap().clone();
    let lines: Vec<String> = seen
        .iter()
        .map(|s| format!("{} {}", s.method, s.path))
        .collect();
    assert_eq!(
        lines,
        [
            "POST /v1/files?kind=gcode&name=cube%20one.gcode".to_owned(),
            "POST /v1/jobs".to_owned(),
            format!("POST /v1/jobs/{JOB}/request-print"),
        ]
    );
    assert_eq!(seen[0].body, b"G28\nG1 X10\n");
    let created: Value = serde_json::from_slice(&seen[1].body).unwrap();
    assert_eq!(
        created,
        json!({"printer_id": PRINTER, "file_id": FILE, "name": "cube one"})
    );
    assert_eq!(seen[2].body, b"{}");
    assert_never_approves(&seen);

    // A model is sliced first; the approval is asked once it is ready.
    let (addr, seen) = server(jobs_server("slicing")).await;
    let path = temp_file("bracket.stl", b"solid bracket");
    let answer = print_file(Some(&client(addr)), &path, PRINTER, SLICE_WAIT, FAST)
        .await
        .unwrap();
    assert_eq!(answer["state"], "awaiting_approval");
    let seen = seen.lock().unwrap().clone();
    assert!(seen[0].path.starts_with("/v1/files?kind=mesh&"));
    assert_eq!(
        seen.last().unwrap().path,
        format!("/v1/jobs/{JOB}/request-print")
    );
    assert_never_approves(&seen);

    // Not printable, a bad printer ID, no server: nothing is sent.
    let (addr, seen) = server(jobs_server("ready")).await;
    let c = client(addr);
    let txt = temp_file("notes.txt", b"hi");
    assert_eq!(
        print_file(Some(&c), &txt, PRINTER, SLICE_WAIT, FAST)
            .await
            .unwrap_err()
            .code,
        "not_printable"
    );
    let gcode = temp_file("a.gcode", b"G28");
    assert_eq!(
        print_file(Some(&c), &gcode, "prn_../x", SLICE_WAIT, FAST)
            .await
            .unwrap_err()
            .code,
        "bad_request"
    );
    assert_eq!(
        print_file(None, &gcode, PRINTER, SLICE_WAIT, FAST)
            .await
            .unwrap_err()
            .code,
        "server_down"
    );
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn print_a_file_shows_a_policy_refusal_and_stops() {
    let (addr, seen) = server(|s, _| match (s.method.as_str(), s.path.as_str()) {
        ("POST", p) if p.starts_with("/v1/files?") => (
            201,
            json!({"file": {"file_id": FILE}}).to_string().into_bytes(),
        ),
        ("POST", "/v1/jobs") => (201, job(JOB, "ready").to_string().into_bytes()),
        _ => (
            403,
            br#"{"error":{"code":"suspended_by_kill_switch","message":"Everything is stopped."}}"#
                .to_vec(),
        ),
    })
    .await;
    let path = temp_file("cube.gcode", b"G28");
    let e = print_file(Some(&client(addr)), &path, PRINTER, SLICE_WAIT, FAST)
        .await
        .unwrap_err();
    assert_eq!(e.code, "suspended_by_kill_switch");
    assert_eq!(e.message, "Everything is stopped.");
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 3);
    assert_never_approves(&seen);
}

#[tokio::test]
async fn print_again_uses_same_file_and_printer() {
    let (addr, seen) = server(jobs_server("ready")).await;
    let c = client(addr);
    let answer = print_again(Some(&c), OLD_JOB, SLICE_WAIT, FAST)
        .await
        .unwrap();
    assert_eq!(answer["job_id"], JOB);
    assert_eq!(answer["state"], "awaiting_approval");
    let seen = seen.lock().unwrap().clone();
    let lines: Vec<String> = seen
        .iter()
        .map(|s| format!("{} {}", s.method, s.path))
        .collect();
    assert_eq!(
        lines,
        [
            format!("GET /v1/jobs/{OLD_JOB}"),
            "POST /v1/jobs".to_owned(),
            format!("POST /v1/jobs/{JOB}/request-print"),
        ]
    );
    let created: Value = serde_json::from_slice(&seen[1].body).unwrap();
    assert_eq!(
        created,
        json!({"printer_id": PRINTER, "file_id": FILE, "name": "cube"})
    );
    assert_never_approves(&seen);

    // Not for a job that has not finished.
    let (addr, seen) = server(|_, _| ok(job(OLD_JOB, "printing"))).await;
    let e = print_again(Some(&client(addr)), OLD_JOB, SLICE_WAIT, FAST)
        .await
        .unwrap_err();
    assert_eq!(e.code, "job_not_finished");
    assert_eq!(seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn backups_stream_to_the_chosen_file_and_restores_from_it() {
    let zip = b"PK\x03\x04 a back-up".to_vec();
    let body = zip.clone();
    let (addr, seen) = server(move |s, _| match s.path.as_str() {
        "/v1/backup" => (200, body.clone()),
        "/v1/restore" => (
            202,
            json!({"restore": {"files": 2, "bytes": 10}, "restart": true})
                .to_string()
                .into_bytes(),
        ),
        _ => (404, vec![]),
    })
    .await;
    let c = client(addr);
    let dest = temp_file("placeholder", b"").with_file_name("refab-backup.zip");
    assert_eq!(back_up(Some(&c), &dest).await.unwrap(), zip.len() as u64);
    assert_eq!(std::fs::read(&dest).unwrap(), zip);
    assert!(!partial(&dest).exists());
    let staged = restore_backup(Some(&c), &dest).await.unwrap();
    assert_eq!(staged["files"], 2);
    assert_eq!(seen.lock().unwrap()[1].body, zip);

    // A refusal leaves no file behind.
    let (addr, _) = server(|_, _| {
        (
            409,
            br#"{"error":{"code":"job_delivering","message":"A job is being sent."}}"#.to_vec(),
        )
    })
    .await;
    let dest = dest.with_file_name("refused.zip");
    let e = back_up(Some(&client(addr)), &dest).await.unwrap_err();
    assert_eq!(e.code, "job_delivering");
    assert!(!dest.exists() && !partial(&dest).exists());
}

#[tokio::test]
async fn activity_exports_every_page_as_csv() {
    let (addr, seen) = server(|s, _| {
        if s.path.contains("before=") {
            ok(json!({"activity": [{"at": "2026-12-01T10:00:00Z", "actor_kind": "agent", "actor_id": "agt_1", "action": "=cmd", "detail": {"a": "b,c"}}], "next_before": null}))
        } else {
            ok(json!({"activity": [{"at": "2026-12-02T10:00:00Z", "actor_kind": "person", "actor_id": "tray", "action": "job.created", "printer_id": PRINTER, "result": "ok", "detail": {}}], "next_before": "act_2"}))
        }
    })
    .await;
    let dest = temp_file("placeholder2", b"").with_file_name("activity.csv");
    let filter = ActivityFilter {
        actor: Some("tray".into()),
        ..ActivityFilter::default()
    };
    assert_eq!(
        export_activity(Some(&client(addr)), &filter, &dest)
            .await
            .unwrap(),
        2
    );
    let csv = std::fs::read_to_string(&dest).unwrap();
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(
        lines[0],
        "time,who_kind,who,action,printer,subject,result,detail"
    );
    assert!(lines[1].starts_with("2026-12-02T10:00:00Z,person,tray,job.created,"));
    assert!(lines[2].contains(",'=cmd,"), "{}", lines[2]);
    assert!(lines[2].ends_with(r#","{""a"":""b,c""}""#), "{}", lines[2]);
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen[0].path, "/v1/activity?limit=500&actor=tray");
    assert_eq!(
        seen[1].path,
        "/v1/activity?limit=500&actor=tray&before=act_2"
    );
}

#[tokio::test]
async fn the_openai_compatible_key_goes_with_the_saved_origin() {
    let (addr, seen) = server(|s, _| match (s.method.as_str(), s.path.as_str()) {
        ("GET", "/v1/assistant") => ok(json!({"settings": {"provider": "openai_compatible", "base_url": "https://OpenRouter.ai/api/v1"}})),
        ("PUT", _) => (204, vec![]),
        _ => (404, vec![]),
    })
    .await;
    let c = client(addr);
    set_openai_compatible_api_key(Some(&c), Secret::new("sk-or-secret-value"))
        .await
        .unwrap();
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen[1].path, "/v1/secrets/openai-compatible-api-key");
    let body: Value = serde_json::from_slice(&seen[1].body).unwrap();
    assert_eq!(
        body,
        json!({"value": "sk-or-secret-value", "origin": "https://openrouter.ai:443"})
    );

    // No saved address: nothing is sent.
    let (addr, seen) =
        server(|_, _| ok(json!({"settings": {"provider": "openai_compatible", "base_url": null}})))
            .await;
    let e = set_openai_compatible_api_key(Some(&client(addr)), Secret::new("k"))
        .await
        .unwrap_err();
    assert_eq!(e.code, "no_base_url");
    assert_eq!(seen.lock().unwrap().len(), 1);
    // Only the two model keys can be removed here.
    assert_eq!(
        remove_model_api_key(Some(&c), "printer-access-code")
            .await
            .unwrap_err()
            .code,
        "bad_request"
    );
}

#[test]
fn print_kinds_and_query_values() {
    assert_eq!(print_kind("Cube.GCODE"), Some("gcode"));
    assert_eq!(print_kind("part.3mf"), Some("mesh"));
    assert_eq!(print_kind("part.step"), Some("cad"));
    assert_eq!(print_kind("readme"), None);
    assert_eq!(query_value("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
    assert_eq!(
        origin_of("http://127.0.0.1:11434/v1").as_deref(),
        Some("http://127.0.0.1:11434")
    );
    assert_eq!(origin_of("ftp://x"), None);
}

/// P1-23: Settings › About reads the install's THIRD-PARTY-NOTICES.txt and
/// nothing else.
#[test]
fn third_party_notices_reads_the_install_file() {
    let dir = tempfile::tempdir().unwrap();
    // No resource folder, or no file in it (a development build).
    assert_eq!(third_party_notices(None).unwrap_err().code, "not_found");
    let e = third_party_notices(Some(dir.path())).unwrap_err();
    assert_eq!(e.code, "not_found");
    assert!(
        e.message.contains("THIRD-PARTY-NOTICES.txt"),
        "{}",
        e.message
    );
    // A folder by that name is not the file.
    std::fs::create_dir(dir.path().join(NOTICES_FILE)).unwrap();
    assert_eq!(
        third_party_notices(Some(dir.path())).unwrap_err().code,
        "not_found"
    );
    std::fs::remove_dir(dir.path().join(NOTICES_FILE)).unwrap();
    // The file's text, as written.
    let text = "Refab 0.1.0: third-party notices\n\nRust crates\n  serde 1.0: MIT OR Apache-2.0\n";
    std::fs::write(dir.path().join(NOTICES_FILE), text).unwrap();
    assert_eq!(third_party_notices(Some(dir.path())).unwrap().text, text);
    // Over 32 MiB is refused.
    let f = std::fs::File::create(dir.path().join(NOTICES_FILE)).unwrap();
    f.set_len(NOTICES_MAX + 1).unwrap();
    assert_eq!(
        third_party_notices(Some(dir.path())).unwrap_err().code,
        "too_large"
    );
}
