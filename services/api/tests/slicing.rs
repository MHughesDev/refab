//! Slicing against a fake slicer program (`refab-fake-slicer`, a test
//! binary copied under OrcaSlicer's and PrusaSlicer's program names), over
//! the HTTP API (job-lifecycle spec, "Slicing"; P1-10): the slicer is found
//! by its banner, gets the command line and config Refab writes in its own
//! run folder with a minimal environment, and its G-code becomes the job's;
//! the time limit and cancel stop it (and its children); its errors fail
//! the job with its words; crashes are retried; with no slicer a model is
//! refused plainly and ready G-code still works.

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode};
use common::{Harness, TempDir, call_raw};
use refab_api::slicing::{self, ProcessRunner, SlicerConfig, SlicerKind, locate};
use serde_json::{Value, json};

/// A binary STL: a 40 × 20 × 10 mm box's two corner triangles.
fn stl() -> Vec<u8> {
    let tris: [[[f32; 3]; 3]; 2] = [
        [[0.0, 0.0, 0.0], [40.0, 0.0, 0.0], [40.0, 20.0, 0.0]],
        [[0.0, 0.0, 10.0], [40.0, 20.0, 10.0], [0.0, 20.0, 10.0]],
    ];
    let mut b = vec![0u8; 80];
    b.extend_from_slice(&2u32.to_le_bytes());
    for t in tris {
        b.extend_from_slice(&[0u8; 12]);
        for v in t {
            for c in v {
                b.extend_from_slice(&c.to_le_bytes());
            }
        }
        b.extend_from_slice(&[0u8; 2]);
    }
    b
}

/// The fake slicer copied to `dir` under `name` (with `.exe` on Windows).
fn install_fake(dir: &Path, name: &str) -> PathBuf {
    let to = dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(env!("CARGO_BIN_EXE_refab-fake-slicer"), &to).unwrap();
    to
}

fn set_mode(program: &Path, mode: &str) {
    std::fs::write(program.with_extension("mode"), mode).unwrap();
}

/// The argument lists of every run of `program`.
fn runs_of(program: &Path) -> Vec<Vec<String>> {
    std::fs::read_to_string(program.with_extension("args"))
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn use_program(h: &Harness, program: Option<&Path>, timeout: Duration) {
    slicing::register(
        &h.install().install_id.to_string(),
        SlicerConfig {
            path: program.map(Path::to_owned),
            search: false,
            timeout,
            retry_delays: vec![Duration::from_millis(50), Duration::from_millis(50)],
            runner: Arc::new(ProcessRunner),
            work_dir: Some(h.data.0.join("slicing")),
        },
    );
}

/// A paired bridge's Ender 3 with its build volume and nozzle set.
async fn printer(h: &Harness) -> String {
    let device = h.pair_bridge().await;
    let printer = h.add_printer(&device, None).await;
    let (status, body) = h
        .call(
            Method::PATCH,
            &format!("/v1/settings/printer/{printer}"),
            Some(&h.tray),
            Some(json!({"set": {
                "machine.build_volume_mm": {"x": 220.0, "y": 220.0, "z": 250.0},
                "machine.nozzle_diameter_mm": 0.4,
                "machine.max_nozzle_c": 260,
                "machine.max_bed_c": 110,
            }})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    printer.to_string()
}

async fn upload(h: &Harness, kind: &str, name: &str, bytes: Vec<u8>) -> String {
    let (status, body) = call_raw(
        &h.router,
        Method::POST,
        &format!("/v1/files?kind={kind}&name={name}"),
        Some(&h.tray),
        Some(("application/octet-stream", bytes)),
    )
    .await;
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body["file"]["file_id"].as_str().unwrap().to_owned()
}

async fn queue(h: &Harness, printer: &str, file: &str) -> (StatusCode, Value) {
    h.call(
        Method::POST,
        "/v1/jobs",
        Some(&h.tray),
        Some(json!({"printer_id": printer, "file_id": file})),
    )
    .await
}

/// Reads the job until it leaves `slicing`.
async fn settled(h: &Harness, job: &str) -> Value {
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        let (status, body) = h
            .call(Method::GET, &format!("/v1/jobs/{job}"), Some(&h.tray), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        if body["job"]["state"] != "slicing" && body["job"]["state"] != "draft" {
            return body["job"].clone();
        }
        assert!(Instant::now() < until, "still slicing: {body}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn slice_of(h: &Harness, job: &str) -> Value {
    use refab_api::principal::{Person, PersonVia, Principal};
    let tray = Principal::Person(Person::new(PersonVia::Tray, h.install().person_id.clone()));
    let job = refab_protocol::JobId::parse(job).unwrap();
    let view = slicing::get_slice(&h.app, &tray, &job).await.unwrap();
    serde_json::to_value(view.slice).unwrap()
}

fn arg_after<'a>(args: &'a [String], flag: &str) -> &'a str {
    let i = args.iter().position(|a| a == flag).expect(flag);
    &args[i + 1]
}

/// The process `pid` has ended (Linux).
#[cfg(target_os = "linux")]
async fn gone(pid_file: &Path) {
    let pid = std::fs::read_to_string(pid_file).unwrap();
    let proc = PathBuf::from(format!("/proc/{}", pid.trim()));
    let until = Instant::now() + Duration::from_secs(5);
    while proc.exists() {
        // A zombie is ended too.
        let status = std::fs::read_to_string(proc.join("status")).unwrap_or_default();
        if status.contains("State:\tZ") {
            return;
        }
        assert!(Instant::now() < until, "the slicer {pid} still runs");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// PrusaSlicer's command line: `--export-gcode`, its own data folder,
/// Refab's config, the output file and the model, all in the job's run
/// folder; the environment carries none of the server's variables; the
/// G-code it wrote becomes the job's, which is then `ready`.
#[tokio::test]
async fn fake_slicer_prusaslicer_command_line_and_output() {
    let h = Harness::new().await;
    let bin = TempDir::new("slicer-bin");
    let program = install_fake(&bin.0, "prusa-slicer-console");
    set_mode(&program, "env");
    use_program(&h, Some(&program), Duration::from_secs(60));
    let printer = printer(&h).await;
    let model = upload(&h, "mesh", "bracket.stl", stl()).await;
    let (status, body) = queue(&h, &printer, &model).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let job_id = body["job"]["job_id"].as_str().unwrap().to_owned();
    let job = settled(&h, &job_id).await;
    assert_eq!(job["state"], "ready", "{job}");
    assert_ne!(job["file_id"], json!(model));

    let runs = runs_of(&program);
    assert_eq!(runs.len(), 1);
    let args = &runs[0];
    assert_eq!(args[0], "--export-gcode");
    let run_dir = Path::new(arg_after(args, "--load"))
        .parent()
        .unwrap()
        .to_owned();
    assert!(run_dir.starts_with(h.data.0.join("slicing")), "{run_dir:?}");
    assert_eq!(
        Path::new(arg_after(args, "--datadir")),
        run_dir.join("datadir")
    );
    assert_eq!(
        Path::new(arg_after(args, "--output")),
        run_dir.join("out").join("model.gcode")
    );
    assert_eq!(arg_after(args, "--center"), "110,110");
    assert_eq!(Path::new(args.last().unwrap()), run_dir.join("model.stl"));
    assert!(!run_dir.exists(), "the run folder is removed");

    // A minimal environment, with no secrets or server settings.
    let env = std::fs::read_to_string(program.with_extension("env")).unwrap();
    let names: Vec<&str> = env.lines().collect();
    assert!(names.contains(&"HOME") || cfg!(windows), "{names:?}");
    for name in &names {
        assert!(
            [
                "PATH", "SystemRoot", "windir", "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE",
                "LANG", "LC_ALL", "HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP",
                "TMPDIR",
            ]
            .contains(name)
                // Set by the OS loader itself on some systems.
                || name.starts_with("__"),
            "{name} passed to the slicer"
        );
    }

    // The G-code is a stored file, the slicer's output.
    let (status, gcode) = call_raw(
        &h.router,
        Method::GET,
        &format!("/v1/files/{}/content", job["file_id"].as_str().unwrap()),
        Some(&h.tray),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let text = String::from_utf8(gcode.to_vec()).unwrap();
    assert!(text.contains("Refab test fake slicer"), "{text}");
    assert!(text.contains("M104 S210"), "PLA by default: {text}");

    let s = slice_of(&h, &job_id).await;
    assert_eq!(s["state"], "done");
    assert_eq!(
        s["slicer"],
        json!({"name": "prusaslicer", "version": "2.8.1+fake-202409181416"})
    );
    assert_eq!(s["print_time_s"], 723);
}

/// OrcaSlicer, found by its banner: its command line loads Refab's
/// machine, process and filament settings and writes to an output folder.
#[tokio::test]
async fn fake_slicer_orcaslicer_found_and_command_line() {
    let h = Harness::new().await;
    let bin = TempDir::new("slicer-bin");
    let orca = install_fake(&bin.0, "orca-slicer");
    let prusa = install_fake(&bin.0, "prusa-slicer");

    // The standard places, in order: OrcaSlicer is preferred.
    let path = bin.0.to_string_lossy().into_owned();
    let lookup = move |k: &str| (k == "PATH").then(|| path.clone());
    let candidates = locate::candidates(&lookup);
    let scratch = TempDir::new("slicer-probe");
    let (found, how) = locate::find(&ProcessRunner, None, &candidates, &scratch.0)
        .await
        .expect("found on the PATH");
    assert_eq!(how, locate::How::Path);
    assert_eq!(found.kind, SlicerKind::OrcaSlicer);
    assert_eq!(found.version, "02.01.01-fake");
    let given = Some((prusa.as_path(), locate::How::Chosen));
    let (found, how) = locate::find(&ProcessRunner, given, &candidates, &scratch.0)
        .await
        .expect("the chosen program");
    assert_eq!(
        (found.kind, how),
        (SlicerKind::PrusaSlicer, locate::How::Chosen)
    );
    // A program that is not a slicer is not used.
    let not = bin.0.join("not-a-slicer");
    std::fs::write(&not, "x").unwrap();
    assert_eq!(
        locate::find(
            &ProcessRunner,
            Some((not.as_path(), locate::How::Chosen)),
            &candidates,
            &scratch.0
        )
        .await,
        None
    );

    use_program(&h, Some(&orca), Duration::from_secs(60));
    let printer = printer(&h).await;
    let model = upload(&h, "mesh", "bracket.stl", stl()).await;
    let (_, body) = queue(&h, &printer, &model).await;
    let job_id = body["job"]["job_id"].as_str().unwrap().to_owned();
    let job = settled(&h, &job_id).await;
    assert_eq!(job["state"], "ready", "{job}");
    let args = &runs_of(&orca)[0];
    let settings = arg_after(args, "--load-settings");
    assert!(
        settings.ends_with("process.json") && settings.contains("machine.json;"),
        "{settings}"
    );
    assert!(arg_after(args, "--load-filaments").ends_with("filament.json"));
    assert_eq!(arg_after(args, "--slice"), "0");
    assert!(arg_after(args, "--outputdir").ends_with("out"));
    assert_eq!(slice_of(&h, &job_id).await["slicer"]["name"], "orcaslicer");
}

/// The time limit: a slicer that hangs is stopped (it, not only the
/// waiting) and the job fails `timed_out`, without retrying.
#[tokio::test]
async fn fake_slicer_timeout_stops_it() {
    let h = Harness::new().await;
    let bin = TempDir::new("slicer-bin");
    let program = install_fake(&bin.0, "prusa-slicer-console");
    set_mode(&program, "hang");
    use_program(&h, Some(&program), Duration::from_secs(2));
    let printer = printer(&h).await;
    let model = upload(&h, "mesh", "bracket.stl", stl()).await;
    let (_, body) = queue(&h, &printer, &model).await;
    let job_id = body["job"]["job_id"].as_str().unwrap().to_owned();
    let job = settled(&h, &job_id).await;
    assert_eq!(job["state"], "failed", "{job}");
    assert_eq!(
        job["reason"],
        "PrusaSlicer took longer than 2 seconds and was stopped"
    );
    assert_eq!(slice_of(&h, &job_id).await["error"]["code"], "timed_out");
    assert_eq!(runs_of(&program).len(), 1, "a timeout is not retried");
    #[cfg(target_os = "linux")]
    gone(&program.with_extension("pid")).await;
}

/// Cancelling the job stops the slicer.
#[tokio::test]
async fn fake_slicer_cancel_stops_it() {
    let h = Harness::new().await;
    let bin = TempDir::new("slicer-bin");
    let program = install_fake(&bin.0, "prusa-slicer-console");
    set_mode(&program, "hang");
    use_program(&h, Some(&program), Duration::from_secs(60));
    let printer = printer(&h).await;
    let model = upload(&h, "mesh", "bracket.stl", stl()).await;
    let (_, body) = queue(&h, &printer, &model).await;
    let job_id = body["job"]["job_id"].as_str().unwrap().to_owned();
    let pid = program.with_extension("pid");
    let until = Instant::now() + Duration::from_secs(10);
    while !pid.exists() {
        assert!(Instant::now() < until, "the slicer never started");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let (status, body) = h
        .call(
            Method::POST,
            &format!("/v1/jobs/{job_id}/cancel"),
            Some(&h.tray),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["job"]["state"], "cancelled");
    #[cfg(target_os = "linux")]
    gone(&pid).await;
}

/// The slicer's error fails the job at once with its words; a crash is
/// retried and then works; three crashes fail the job.
#[tokio::test]
async fn fake_slicer_errors_and_crashes() {
    let h = Harness::new().await;
    let bin = TempDir::new("slicer-bin");
    let program = install_fake(&bin.0, "prusa-slicer-console");
    use_program(&h, Some(&program), Duration::from_secs(60));
    let printer = printer(&h).await;
    let model = upload(&h, "mesh", "bracket.stl", stl()).await;

    set_mode(&program, "fail");
    let (_, body) = queue(&h, &printer, &model).await;
    let job_id = body["job"]["job_id"].as_str().unwrap().to_owned();
    let job = settled(&h, &job_id).await;
    assert_eq!(job["state"], "failed");
    assert!(
        job["reason"]
            .as_str()
            .unwrap()
            .contains("Objects could not fit on the bed"),
        "{job}"
    );
    assert_eq!(
        slice_of(&h, &job_id).await["error"]["code"],
        "slicer_failed"
    );
    assert_eq!(runs_of(&program).len(), 1);

    set_mode(&program, "crash_once");
    let (_, body) = queue(&h, &printer, &model).await;
    let job_id = body["job"]["job_id"].as_str().unwrap().to_owned();
    assert_eq!(settled(&h, &job_id).await["state"], "ready");
    assert_eq!(runs_of(&program).len(), 3, "crashed once, then worked");

    set_mode(&program, "crash");
    let (_, body) = queue(&h, &printer, &model).await;
    let job_id = body["job"]["job_id"].as_str().unwrap().to_owned();
    assert_eq!(settled(&h, &job_id).await["state"], "failed");
    assert_eq!(slice_of(&h, &job_id).await["error"]["code"], "crashed");
    assert_eq!(runs_of(&program).len(), 6, "three attempts in all");

    set_mode(&program, "empty");
    let (_, body) = queue(&h, &printer, &model).await;
    let job_id = body["job"]["job_id"].as_str().unwrap().to_owned();
    assert_eq!(settled(&h, &job_id).await["state"], "failed");
    assert_eq!(slice_of(&h, &job_id).await["error"]["code"], "no_output");
}

/// No slicer installed: a model is refused with `409 slicer_missing` and a
/// plain message, and no job is made; ready G-code still queues.
#[tokio::test]
async fn no_slicer_clear_message_and_ready_gcode_still_works() {
    let h = Harness::new().await;
    use_program(&h, None, Duration::from_secs(60));
    let printer = printer(&h).await;
    let model = upload(&h, "mesh", "bracket.stl", stl()).await;
    let (status, body) = queue(&h, &printer, &model).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "slicer_missing");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("install OrcaSlicer or PrusaSlicer"),
        "{message}"
    );
    let (_, list) = h.call(Method::GET, "/v1/jobs", Some(&h.tray), None).await;
    assert_eq!(list["jobs"], json!([]), "no job is made");

    let gcode = upload(
        &h,
        "gcode",
        "cube.gcode",
        b";MATERIAL:PLA\nM140 S60\nM104 S210\nG28\nG1 X10 Y10 Z0.2\n".to_vec(),
    )
    .await;
    let (status, body) = queue(&h, &printer, &gcode).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["job"]["state"], "ready");
}

/// Sliced G-code is held to the same checks as any other: one that heats
/// past the printer's cap is refused at the print request.
#[tokio::test]
async fn sliced_gcode_goes_through_scan_and_approval() {
    let h = Harness::new().await;
    let bin = TempDir::new("slicer-bin");
    let program = install_fake(&bin.0, "prusa-slicer-console");
    set_mode(&program, "hot");
    use_program(&h, Some(&program), Duration::from_secs(60));
    let printer = printer(&h).await;
    let model = upload(&h, "mesh", "bracket.stl", stl()).await;
    let (_, body) = queue(&h, &printer, &model).await;
    let job_id = body["job"]["job_id"].as_str().unwrap().to_owned();
    assert_eq!(settled(&h, &job_id).await["state"], "ready");
    let (status, body) = h
        .call(
            Method::POST,
            &format!("/v1/jobs/{job_id}/request-print"),
            Some(&h.assistant),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"]["code"], "over_cap", "{body}");
}
