//! A fake worker for the worker host's tests (P1-04; never shipped): it
//! speaks the worker protocol like `refab_workers` and runs `noop.echo`
//! (`worker-protocol.md`, "Tasks"): `sleep_s`, `progress_steps`, `fail`,
//! `allocate_mb`, `write_bytes` and `ignore_cancel`. Its arguments make it
//! break the protocol on purpose:
//!
//! - `--no-hello`: never says `hello` (`start_timeout`);
//! - `--garbage`: writes a line that is not JSON first (`protocol_error`);
//! - `--bad-version`: says `hello` with `v: 2` (`protocol_error`);
//! - `--crash-until N`: exits without a last message on attempts below N
//!   (`crashed`, then a retry);
//! - `--silent`: goes quiet after its `run` (`stalled`);
//! - `--bad-hash`: reports a wrong SHA-256 for its output;
//! - `--link-output`: makes its output a symbolic link (Unix);
//! - `--gpu-fails`: on a GPU tier, ends `gpu_failed` (retry on the CPU);
//!   on the CPU, `input_invalid`;
//! - `--tasks a,b`: the tasks it lists (default `noop.echo`);
//! - `--dump-env`: writes its environment's names and values to its log.

use std::io::{BufRead, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use refab_protocol::worker::{
    ErrorCode, Fraction, Hello, HostMessage, Output, OutputName, Progress, RunError, RunPath,
    RunResult, StageName, Task, Tier, Version, WorkerMessage, decode_line, encode_line,
    tasks::EchoParams,
};
use sha2::{Digest, Sha256};

fn send(message: &WorkerMessage) {
    let line = encode_line(message).expect("encodes");
    let mut out = std::io::stdout().lock();
    out.write_all(&line).expect("stdout");
    out.flush().expect("stdout");
}

fn has(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if has(&args, "--dump-env") {
        for (k, v) in std::env::vars() {
            eprintln!("env {k}={v}");
        }
    }
    if has(&args, "--no-hello") {
        std::thread::sleep(Duration::from_secs(3600));
        return;
    }
    if has(&args, "--garbage") {
        println!("this is not a protocol line");
    }
    let tasks: Vec<Task> = value(&args, "--tasks")
        .unwrap_or("noop.echo")
        .split(',')
        .filter_map(|t| serde_json::from_value(serde_json::Value::from(t)).ok())
        .collect();
    if has(&args, "--bad-version") {
        println!(
            r#"{{"type": "hello", "v": 2, "worker_version": "0.0.0", "tasks": ["noop.echo"]}}"#
        );
    } else {
        send(&WorkerMessage::Hello(Hello {
            v: Version,
            worker_version: "0.1.0-fake".into(),
            tasks,
        }));
    }

    let stdin = std::io::stdin();
    let mut line = Vec::new();
    if stdin.lock().read_until(b'\n', &mut line).unwrap_or(0) == 0 {
        std::process::exit(0);
    }
    let Ok(HostMessage::Run(run)) = decode_line::<HostMessage>(&line) else {
        eprintln!("the first message was not a run");
        std::process::exit(2);
    };
    let run_id = run.run_id.clone();
    eprintln!("fake worker: run {} attempt {}", run_id, run.attempt);

    // Cancel (or a closed standard input) on its own thread.
    let cancelled = Arc::new(AtomicBool::new(false));
    {
        let cancelled = cancelled.clone();
        std::thread::spawn(move || {
            let stdin = std::io::stdin();
            let mut line = Vec::new();
            loop {
                line.clear();
                match stdin.lock().read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if let Ok(HostMessage::Cancel(_)) = decode_line::<HostMessage>(&line) {
                            break;
                        }
                    }
                }
            }
            cancelled.store(true, Ordering::SeqCst);
        });
    }

    if let Some(n) = value(&args, "--crash-until").and_then(|n| n.parse::<u32>().ok())
        && run.attempt.get() < n
    {
        std::process::exit(3);
    }
    if has(&args, "--silent") {
        std::thread::sleep(Duration::from_secs(3600));
        return;
    }
    let fail = |code: ErrorCode, retryable: bool, retry_on_cpu: bool| {
        send(&WorkerMessage::Error(RunError {
            run_id: run_id.clone(),
            code,
            message: "The fake worker failed on purpose.".into(),
            retryable,
            retry_on_cpu,
            detail: serde_json::json!({"errors": [{"code": "geometry_failed", "path": "/features/0",
                                                   "feature_id": "fake", "message": "On purpose."}]})
            .as_object()
            .cloned(),
        }));
        std::process::exit(0);
    };
    if has(&args, "--gpu-fails") {
        if run.tier == Tier::Cpu {
            fail(ErrorCode::InputInvalid, false, false);
        }
        fail(ErrorCode::GpuFailed, false, true);
    }

    let params: EchoParams =
        serde_json::from_value(serde_json::Value::Object(run.params.clone())).unwrap_or_default();
    let ignore_cancel = params.ignore_cancel.unwrap_or(false);

    let held: Option<Vec<u8>> = params.allocate_mb.map(|mb| {
        let mut v = vec![0u8; (mb as usize) * 1024 * 1024];
        for i in (0..v.len()).step_by(4096) {
            v[i] = 1;
        }
        v
    });

    let mut outputs = Vec::new();
    if let Some(bytes) = params.write_bytes {
        let data = vec![7u8; bytes as usize];
        let path = std::path::Path::new("out/echo.bin");
        if has(&args, "--link-output") {
            std::fs::write("tmp/real.bin", &data).expect("writes");
            #[cfg(unix)]
            std::os::unix::fs::symlink("../tmp/real.bin", path).expect("links");
        } else {
            std::fs::write(path, &data).expect("writes");
        }
        let mut sha = hex(&Sha256::digest(&data));
        if has(&args, "--bad-hash") {
            sha = "0".repeat(64);
        }
        outputs.push(Output {
            name: OutputName::parse("echo").expect("name"),
            path: RunPath::parse("out/echo.bin").expect("path"),
            media_type: "application/octet-stream".into(),
            sha256: sha.parse().expect("sha"),
            bytes,
        });
    }

    let steps = params.progress_steps.unwrap_or(0);
    let sleep = Duration::from_secs_f64(params.sleep_s.unwrap_or(0.0).max(0.0));
    let started = Instant::now();
    let mut sent = 0;
    loop {
        if cancelled.load(Ordering::SeqCst) && !ignore_cancel {
            fail(ErrorCode::Cancelled, false, false);
        }
        let elapsed = started.elapsed();
        let due = if sleep.is_zero() {
            steps
        } else {
            ((elapsed.as_secs_f64() / sleep.as_secs_f64()) * f64::from(steps)).floor() as u32
        };
        while sent < due.min(steps) {
            sent += 1;
            send(&WorkerMessage::Progress(Progress {
                run_id: run_id.clone(),
                stage: StageName::parse("echo").expect("stage"),
                stage_index: 1.try_into().expect("nonzero"),
                stage_count: 1.try_into().expect("nonzero"),
                fraction: Fraction::new(f64::from(sent) / f64::from(steps)).expect("fraction"),
                message: Some(format!("Echo: {sent} of {steps}")),
            }));
        }
        if elapsed >= sleep && sent >= steps {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(held);

    if let Some(code) = params.fail {
        let retryable = matches!(code, ErrorCode::EngineFailed | ErrorCode::Internal);
        fail(code, retryable, code == ErrorCode::GpuFailed);
    }
    send(&WorkerMessage::Result(RunResult {
        run_id,
        outputs,
        data: run.params.clone(),
        warnings: Vec::new(),
    }));
}
