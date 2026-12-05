//! Worker protocol tests: proptest round trips for every message and every
//! task's params and data, the spec's examples, unknown fields ignored,
//! unknown types and versions refused, and framing.

use std::collections::BTreeMap;

use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::tasks::*;
use super::*;
use crate::design::{DesignError, DesignErrorCode, DesignInvalid, List, Name, Unit};
use crate::ids::{PrinterId, Sha256Hex};
use crate::time::Timestamp;

const SPEC: &str = include_str!("../../../../docs/specs/worker-protocol.md");

/// The first ```json fence after `heading` in the spec.
fn spec_example(heading: &str) -> Value {
    let start = SPEC
        .find(heading)
        .unwrap_or_else(|| panic!("{heading} not in the spec"));
    let rest = &SPEC[start..];
    let open = rest.find("```json\n").expect("a json fence") + "```json\n".len();
    let close = rest[open..].find("\n```").expect("a closed fence");
    serde_json::from_str(&rest[open..open + close]).expect("the fence is JSON")
}

// ---------------------------------------------------------------- strategies

fn run_id() -> BoxedStrategy<RunId> {
    "wrk_[0-7][0-9A-HJKMNP-TV-Z]{25}"
        .prop_map(|s| RunId::parse(&s).unwrap())
        .boxed()
}

fn run_path() -> BoxedStrategy<RunPath> {
    "(in|out|tmp)(/[A-Za-z0-9_-][A-Za-z0-9._-]{0,8}[A-Za-z0-9_-]){1,3}"
        .prop_map(|s| RunPath::parse(&s).unwrap())
        .boxed()
}

fn snake() -> BoxedStrategy<String> {
    "[a-z][a-z0-9_]{0,15}".boxed()
}

fn number() -> BoxedStrategy<f64> {
    prop_oneof![(-1e6..1e6f64), (-1000i32..1000).prop_map(f64::from)].boxed()
}

fn json_leaf() -> BoxedStrategy<Value> {
    prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        number().prop_map(Value::from),
        ".{0,12}".prop_map(Value::from),
    ]
    .boxed()
}

fn json_object() -> BoxedStrategy<JsonObject> {
    let value = json_leaf().prop_recursive(2, 16, 3, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..3).prop_map(Value::from),
            proptest::collection::btree_map("[a-z_]{1,8}", inner, 0..3)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    });
    proptest::collection::btree_map("[a-z_]{1,8}", value, 0..4)
        .prop_map(|m| m.into_iter().collect())
        .boxed()
}

fn task() -> BoxedStrategy<Task> {
    proptest::sample::select(Task::ALL.to_vec()).boxed()
}

fn hello() -> BoxedStrategy<Hello> {
    (".{0,16}", proptest::collection::vec(task(), 0..7))
        .prop_map(|(worker_version, tasks)| Hello {
            v: Version,
            worker_version,
            tasks,
        })
        .boxed()
}

fn gpu() -> BoxedStrategy<Gpu> {
    (
        proptest::sample::select(vec![
            GpuVendor::Nvidia,
            GpuVendor::Amd,
            GpuVendor::Intel,
            GpuVendor::Other,
        ]),
        ".{0,16}",
        "[0-9A-F:.]{0,16}",
        any::<u64>(),
        proptest::option::of("[0-9]\\.[0-9]"),
        proptest::option::of("[0-9]{2}\\.[0-9]"),
    )
        .prop_map(
            |(vendor, name, pci_bus_id, vram_mb, cuda_compute_capability, driver_cuda_version)| {
                Gpu {
                    vendor,
                    name,
                    pci_bus_id,
                    vram_mb,
                    cuda_compute_capability,
                    driver_cuda_version,
                }
            },
        )
        .boxed()
}

fn engine() -> BoxedStrategy<Engine> {
    (".{0,12}", ".{0,12}", ".{0,24}", ".{0,8}")
        .prop_map(|(name, version, root, programs_dir)| Engine {
            name,
            version,
            root,
            programs_dir,
        })
        .boxed()
}

fn input() -> BoxedStrategy<Input> {
    prop_oneof![
        run_path().prop_map(Input::File),
        proptest::collection::vec(run_path(), 0..4).prop_map(Input::Files),
        proptest::collection::btree_map(snake(), run_path(), 0..3).prop_map(Input::ById),
    ]
    .boxed()
}

fn run() -> BoxedStrategy<Run> {
    (
        run_id(),
        any::<std::num::NonZeroU32>(),
        task(),
        proptest::sample::select(vec![Tier::Cuda, Tier::OtherGpu, Tier::Cpu]),
        proptest::option::of(gpu()),
        proptest::option::of(engine()),
        any::<[u64; 4]>(),
        any::<Timestamp>(),
        proptest::collection::btree_map(snake(), input(), 0..4),
        json_object(),
    )
        .prop_map(
            |(run_id, attempt, task, tier, gpu, engine, l, deadline, inputs, params)| Run {
                v: Version,
                run_id,
                attempt,
                task,
                tier,
                gpu,
                engine,
                limits: Limits {
                    time_s: l[0],
                    memory_mb: l[1],
                    output_mb: l[2],
                    disk_mb: l[3],
                },
                deadline,
                inputs,
                params,
            },
        )
        .boxed()
}

fn cancel() -> BoxedStrategy<Cancel> {
    (
        run_id(),
        proptest::sample::select(vec![
            CancelReason::Person,
            CancelReason::Superseded,
            CancelReason::Shutdown,
        ]),
    )
        .prop_map(|(run_id, reason)| Cancel { run_id, reason })
        .boxed()
}

fn progress() -> BoxedStrategy<Progress> {
    (
        run_id(),
        snake(),
        any::<std::num::NonZeroU32>(),
        any::<std::num::NonZeroU32>(),
        0.0..=1.0f64,
        proptest::option::of(".{0,24}"),
    )
        .prop_map(
            |(run_id, stage, stage_index, stage_count, fraction, message)| Progress {
                run_id,
                stage: StageName::parse(&stage).unwrap(),
                stage_index,
                stage_count,
                fraction: Fraction::new(fraction).unwrap(),
                message,
            },
        )
        .boxed()
}

fn output() -> BoxedStrategy<Output> {
    (
        "[a-z0-9][a-z0-9_]{0,12}",
        run_path(),
        "[a-z]+/[a-z0-9.+-]+",
        any::<Sha256Hex>(),
        any::<u64>(),
    )
        .prop_map(|(name, path, media_type, sha256, bytes)| Output {
            name: OutputName::parse(&name).unwrap(),
            path,
            media_type,
            sha256,
            bytes,
        })
        .boxed()
}

fn warning() -> BoxedStrategy<Warning> {
    (snake(), ".{0,24}")
        .prop_map(|(code, message)| Warning {
            code: WarningCode::parse(&code).unwrap(),
            message,
        })
        .boxed()
}

fn result() -> BoxedStrategy<RunResult> {
    (
        run_id(),
        proptest::collection::vec(output(), 0..4),
        json_object(),
        proptest::collection::vec(warning(), 0..3),
    )
        .prop_map(|(run_id, outputs, data, warnings)| RunResult {
            run_id,
            outputs,
            data,
            warnings,
        })
        .boxed()
}

const CODES: [ErrorCode; 32] = {
    use ErrorCode::*;
    [
        BadRequest,
        UnsupportedTask,
        InputMissing,
        InputInvalid,
        EngineMissing,
        EngineFailed,
        GpuFailed,
        TooFewPhotosRegistered,
        ScaleCardNotFound,
        ScaleInconsistent,
        MeshEmpty,
        GroundNotFound,
        RepairFailed,
        DesignInvalid,
        GeometryFailed,
        SelectionEmpty,
        SelectionTooLarge,
        ReferenceInvalid,
        ResultNotSolid,
        ResultTooLarge,
        Cancelled,
        Internal,
        StartTimeout,
        Stalled,
        Crashed,
        Interrupted,
        TimedOut,
        MemoryExceeded,
        DiskFull,
        DiskExceeded,
        ProtocolError,
        Busy,
    ]
};

fn error() -> BoxedStrategy<RunError> {
    (
        run_id(),
        proptest::sample::select(CODES.to_vec()),
        ".{0,24}",
        any::<bool>(),
        any::<bool>(),
        proptest::option::of(json_object()),
    )
        .prop_map(
            |(run_id, code, message, retryable, retry_on_cpu, detail)| RunError {
                run_id,
                code,
                message,
                retryable,
                retry_on_cpu,
                detail,
            },
        )
        .boxed()
}

fn worker_message() -> BoxedStrategy<WorkerMessage> {
    prop_oneof![
        hello().prop_map(WorkerMessage::Hello),
        progress().prop_map(WorkerMessage::Progress),
        result().prop_map(WorkerMessage::Result),
        error().prop_map(WorkerMessage::Error),
    ]
    .boxed()
}

fn host_message() -> BoxedStrategy<HostMessage> {
    prop_oneof![
        run().prop_map(|r| HostMessage::Run(Box::new(r))),
        cancel().prop_map(HostMessage::Cancel)
    ]
    .boxed()
}

// ---------------------------------------------------------------- round trips

fn runner() -> TestRunner {
    TestRunner::new(Config {
        cases: 128,
        failure_persistence: None,
        ..Config::default()
    })
}

/// JSON round trip is identity, on the value and on the text, and the
/// framed line decodes to the same message.
fn roundtrip<T>(value: &T) -> Result<(), TestCaseError>
where
    T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let text = serde_json::to_string(value).map_err(|e| TestCaseError::fail(e.to_string()))?;
    let back: T =
        serde_json::from_str(&text).map_err(|e| TestCaseError::fail(format!("{e}: {text}")))?;
    prop_assert_eq!(&back, value);
    prop_assert_eq!(serde_json::to_string(&back).unwrap(), text.clone());
    let line = encode_line(value).map_err(|e| TestCaseError::fail(e.to_string()))?;
    prop_assert_eq!(line.iter().filter(|b| **b == b'\n').count(), 1);
    prop_assert_eq!(line.last(), Some(&b'\n'));
    let decoded: T = decode_line(&line).map_err(|e| TestCaseError::fail(e.to_string()))?;
    prop_assert_eq!(&decoded, value);
    Ok(())
}

#[test]
fn every_worker_message_round_trips() {
    runner().run(&worker_message(), |m| roundtrip(&m)).unwrap();
}

#[test]
fn every_host_message_round_trips() {
    runner().run(&host_message(), |m| roundtrip(&m)).unwrap();
}

#[test]
fn each_message_type_round_trips() {
    let mut r = runner();
    r.run(&hello().prop_map(WorkerMessage::Hello), |m| roundtrip(&m))
        .unwrap();
    r.run(&progress().prop_map(WorkerMessage::Progress), |m| {
        roundtrip(&m)
    })
    .unwrap();
    r.run(&result().prop_map(WorkerMessage::Result), |m| roundtrip(&m))
        .unwrap();
    r.run(&error().prop_map(WorkerMessage::Error), |m| roundtrip(&m))
        .unwrap();
    r.run(&run().prop_map(|r| HostMessage::Run(Box::new(r))), |m| {
        roundtrip(&m)
    })
    .unwrap();
    r.run(&cancel().prop_map(HostMessage::Cancel), |m| roundtrip(&m))
        .unwrap();
}

// ------------------------------------------------------------ spec examples

fn example_worker(heading: &str) -> WorkerMessage {
    serde_json::from_value(spec_example(heading)).unwrap_or_else(|e| panic!("{heading}: {e}"))
}

#[test]
fn the_spec_examples_parse_and_round_trip() {
    for heading in ["### `hello`", "### `progress`", "### `result`"] {
        let example = spec_example(heading);
        let message = example_worker(heading);
        assert_eq!(
            serde_json::to_value(&message).unwrap(),
            example,
            "{heading}"
        );
    }
    let example = spec_example("### `run`");
    let run: HostMessage = serde_json::from_value(example.clone()).unwrap();
    assert_eq!(serde_json::to_value(&run).unwrap(), example);

    let HostMessage::Run(run) = run else {
        panic!("a run")
    };
    assert_eq!(run.task, Task::CadBuild);
    assert_eq!(
        run.inputs["document"],
        Input::File(RunPath::parse("in/document.json").unwrap())
    );
    assert_eq!(run.inputs["references"], Input::ById(BTreeMap::new()));
    let TaskParams::CadBuild(params) = TaskParams::parse(run.task, &run.params).unwrap() else {
        panic!("cad.build params")
    };
    assert_eq!(
        params.exports,
        [Export::Step, Export::Stl, Export::ThreeMf, Export::Glb]
    );
    assert_eq!(params.render_px.get(), 1024);

    let WorkerMessage::Hello(hello) = example_worker("### `hello`") else {
        panic!("hello")
    };
    assert_eq!(hello.tasks, Task::ALL);

    let WorkerMessage::Result(result) = example_worker("### `result`") else {
        panic!("result")
    };
    let TaskData::CadBuild(data) = TaskData::parse(Task::CadBuild, &result.data).unwrap() else {
        panic!("cad.build data")
    };
    assert_eq!(data.solids, 1);
    assert!(result.outputs[0].path.is_under("out"));

    // The cancel message is given inline.
    let cancel: HostMessage = serde_json::from_value(
        json!({"type": "cancel", "run_id": "wrk_01JEZ3Q6V8C0000000000000W1", "reason": "person"}),
    )
    .unwrap();
    assert!(matches!(
        cancel,
        HostMessage::Cancel(Cancel {
            reason: CancelReason::Person,
            ..
        })
    ));
}

#[test]
fn the_spec_task_list_matches() {
    let WorkerMessage::Hello(hello) = example_worker("### `hello`") else {
        panic!("hello")
    };
    let names: Vec<&str> = hello.tasks.iter().map(|t| t.as_str()).collect();
    for task in Task::ALL {
        assert!(
            SPEC.contains(&format!("| `{}` |", task.as_str())),
            "{task} not in the task table"
        );
        assert!(names.contains(&task.as_str()));
        assert_eq!(serde_json::to_value(task).unwrap(), json!(task.as_str()));
    }
}

#[test]
fn every_error_code_is_in_the_spec() {
    for code in CODES {
        let name = serde_json::to_value(code).unwrap();
        let name = name.as_str().unwrap();
        assert!(
            SPEC.contains(&format!("`{name}`")),
            "{name} not in the spec"
        );
    }
    assert!(ErrorCode::DesignInvalid.sent_by_worker());
    assert!(ErrorCode::Cancelled.sent_by_worker());
    assert!(!ErrorCode::ProtocolError.sent_by_worker());
    assert!(!ErrorCode::Busy.sent_by_worker());
}

// ------------------------------------------------------- unknown and invalid

#[test]
fn unknown_fields_are_ignored() {
    let mut example = spec_example("### `progress`");
    example["eta_s"] = json!(12);
    example["future"] = json!({"nested": true});
    assert!(matches!(
        serde_json::from_value::<WorkerMessage>(example).unwrap(),
        WorkerMessage::Progress(_)
    ));
    let mut example = spec_example("### `run`");
    example["priority"] = json!("low");
    example["limits"]["gpu_mb"] = json!(1024);
    assert!(serde_json::from_value::<HostMessage>(example).is_ok());
}

#[test]
fn unknown_types_versions_and_bad_fields_are_refused() {
    let refused = |value: Value| serde_json::from_value::<WorkerMessage>(value).is_err();
    let mut hello = spec_example("### `hello`");
    hello["v"] = json!(2);
    assert!(refused(hello));
    let mut hello = spec_example("### `hello`");
    hello.as_object_mut().unwrap().remove("v");
    assert!(refused(hello));
    let mut hello = spec_example("### `hello`");
    hello["tasks"] = json!(["noop.echo", "shell.exec"]);
    assert!(refused(hello));
    assert!(refused(
        json!({"type": "goodbye", "run_id": "wrk_01JEZ3Q6V8C0000000000000W1"})
    ));
    assert!(refused(json!({"run_id": "wrk_01JEZ3Q6V8C0000000000000W1"})));
    // The worker does not send a run.
    assert!(refused(spec_example("### `run`")));
    let mut progress = spec_example("### `progress`");
    progress["fraction"] = json!(1.5);
    assert!(refused(progress));
    let mut progress = spec_example("### `progress`");
    progress["stage_index"] = json!(0);
    assert!(refused(progress));
    let mut result = spec_example("### `result`");
    result["outputs"][0]["path"] = json!("../../secrets/key");
    assert!(refused(result));
    let mut result = spec_example("### `result`");
    result["outputs"][0]["path"] = json!("C:\\Users\\x\\part.stl");
    assert!(refused(result));
    let mut result = spec_example("### `result`");
    result["outputs"][0]["sha256"] = json!("<64 hex>");
    assert!(refused(result));
    let mut result = spec_example("### `result`");
    result["run_id"] = json!("job_01JEZ3Q6V8C0000000000000W1");
    assert!(refused(result));

    let mut run = spec_example("### `run`");
    run["attempt"] = json!(0);
    assert!(serde_json::from_value::<HostMessage>(run).is_err());
    let mut run = spec_example("### `run`");
    run["inputs"]["document"] = json!("/etc/passwd");
    assert!(serde_json::from_value::<HostMessage>(run).is_err());
    let mut run = spec_example("### `run`");
    run["deadline"] = json!("2026-12-03T10:05:00.5Z");
    assert!(serde_json::from_value::<HostMessage>(run).is_err());
}

// ------------------------------------------------------------------ framing

#[test]
fn lines_are_at_most_64_kib() {
    let mut message = RunError {
        run_id: RunId::parse("wrk_01JEZ3Q6V8C0000000000000W1").unwrap(),
        code: ErrorCode::Internal,
        message: String::new(),
        retryable: true,
        retry_on_cpu: false,
        detail: None,
    };
    let overhead = encode_line(&WorkerMessage::Error(message.clone()))
        .unwrap()
        .len();
    message.message = "x".repeat(MAX_LINE_BYTES - overhead);
    let line = encode_line(&WorkerMessage::Error(message.clone())).unwrap();
    assert_eq!(line.len(), MAX_LINE_BYTES);
    assert!(decode_line::<WorkerMessage>(&line).is_ok());
    message.message.push('x');
    assert!(matches!(
        encode_line(&WorkerMessage::Error(message.clone())),
        Err(FrameError::TooLong)
    ));
    let mut long = serde_json::to_vec(&WorkerMessage::Error(message)).unwrap();
    long.push(b'\n');
    assert!(matches!(
        decode_line::<WorkerMessage>(&long),
        Err(FrameError::TooLong)
    ));
}

#[test]
fn a_line_holds_one_object() {
    let line = encode_line(&WorkerMessage::Hello(Hello {
        v: Version,
        worker_version: "0.1.0\nline two".into(),
        tasks: vec![],
    }))
    .unwrap();
    assert_eq!(line.iter().filter(|b| **b == b'\n').count(), 1);
    assert!(decode_line::<WorkerMessage>(b"{\"type\":\"hello\"} {}").is_err());
    assert!(decode_line::<WorkerMessage>(b"not json\n").is_err());
    assert!(decode_line::<WorkerMessage>(b"").is_err());
    let mut crlf = encode_line(&cancel_message()).unwrap();
    crlf.pop();
    crlf.extend_from_slice(b"\r\n");
    assert!(decode_line::<HostMessage>(&crlf).is_ok());
}

fn cancel_message() -> HostMessage {
    HostMessage::Cancel(Cancel {
        run_id: RunId::parse("wrk_01JEZ3Q6V8C0000000000000W1").unwrap(),
        reason: CancelReason::Shutdown,
    })
}

// ------------------------------------------------------------ tasks' types

fn size() -> Size {
    Size {
        x: 60.0,
        y: 40.0,
        z: 40.0,
    }
}

/// One value of every task's params and data.
fn task_samples() -> Vec<(TaskParams, TaskData)> {
    let render = RenderParams {
        renders: vec![View::Iso, View::Front, View::Top, View::Right],
        render_px: RenderPx::DEFAULT,
    };
    let inspect = InspectData {
        bounding_box_mm: size(),
        volume_mm3: 1234.5,
        faces: Some(20_000),
        solids: None,
        watertight: true,
        units_suspect: false,
    };
    let echo = EchoParams {
        sleep_s: Some(0.5),
        progress_steps: Some(3),
        fail: Some(ErrorCode::EngineFailed),
        allocate_mb: Some(64),
        write_bytes: Some(1024),
        ignore_cancel: Some(false),
        connect: Some("127.0.0.1:8080".into()),
    };
    vec![
        (TaskParams::NoopEcho(echo.clone()), TaskData::NoopEcho(echo)),
        (
            TaskParams::PhotogrammetryReconstruct(ReconstructParams {
                pipeline: Pipeline::Full,
                max_image_px: 3200,
                scale_card: ScaleCard::V1,
                scale_bar_mm: 100.2,
            }),
            TaskData::PhotogrammetryReconstruct(ReconstructData {
                photos_total: 40,
                photos_registered: 38,
                photos_with_card: 30,
                pipeline: Pipeline::Full,
                mm_per_unit: 1.002,
                vertices: 250_000,
                faces: 500_000,
                stage_seconds: [("sfm".to_owned(), 12.5), ("depth_maps".to_owned(), 300.0)].into(),
            }),
        ),
        (
            TaskParams::MeshCleanScale(CleanScaleParams {
                scale_card: ScaleCard::V1,
                target_faces: 500_000,
                cad_faces: 20_000,
                renders: render.renders.clone(),
                render_px: RenderPx::new(512).unwrap(),
            }),
            TaskData::MeshCleanScale(CleanScaleData {
                scale: ScaleCheck {
                    mm_per_unit: 1.0,
                    markers_used: 6,
                    pair_spread_pct: 0.4,
                    plane_rms_mm: 0.1,
                    confidence: Confidence::High,
                },
                bounding_box_mm: size(),
                volume_mm3: 21534.2,
                faces: 500_000,
                watertight: true,
                repaired: Repairs {
                    holes_filled: 2,
                    components_removed: 1,
                },
            }),
        ),
        (
            TaskParams::MeshPrepare(render.clone()),
            TaskData::MeshPrepare(inspect.clone()),
        ),
        (
            TaskParams::MeshMeasure(MeasureParams {
                measurements: List::new(vec![
                    Measurement::BoundingBox,
                    Measurement::Volume,
                    Measurement::Section {
                        axis: crate::design::Axis::Z,
                        offset: 2.5,
                    },
                    Measurement::Thickness {
                        point: [0.0, -50.0, 2.0],
                        direction: crate::design::Direction::PlusY,
                    },
                ])
                .unwrap(),
            }),
            TaskData::MeshMeasure(MeasureData {
                results: vec![
                    MeasurementResult::BoundingBox {
                        min: [0.0; 3],
                        max: [60.0, 40.0, 40.0],
                        size: [60.0, 40.0, 40.0],
                    },
                    MeasurementResult::Volume {
                        volume_mm3: 21534.2,
                        area_mm2: 9000.0,
                    },
                    MeasurementResult::Section {
                        axis: crate::design::Axis::Z,
                        offset: 2.5,
                        area_mm2: 2400.0,
                        loops: vec![SectionLoop {
                            shape: LoopShape::Circle,
                            center: [12.0, 22.5, 2.5],
                            diameter: Some(5.5),
                            size: [5.5, 5.5, 0.0],
                            perimeter_mm: 17.28,
                        }],
                    },
                    MeasurementResult::Thickness {
                        point: [0.0, -50.0, 2.0],
                        direction: crate::design::Direction::PlusY,
                        thickness_mm: None,
                    },
                ],
            }),
        ),
        (
            TaskParams::CadInspect(render),
            TaskData::CadInspect(InspectData {
                faces: None,
                solids: Some(1),
                ..inspect
            }),
        ),
        (
            TaskParams::CadBuild(BuildParams {
                exports: vec![Export::Step, Export::Stl, Export::ThreeMf, Export::Glb],
                renders: vec![View::Iso],
                render_px: RenderPx::DEFAULT,
                target: Some(Target {
                    printer_id: PrinterId::parse("prn_01JEZ3Q6V8C0000000000000W1").unwrap(),
                    build_volume_mm: Size {
                        x: 220.0,
                        y: 220.0,
                        z: 250.0,
                    },
                    nozzle_diameter_mm: Some(0.4),
                    hole_clearance_mm: 0.2,
                    chosen: TargetChosen::Intake,
                }),
            }),
            TaskData::CadBuild(BuildData {
                bounding_box_mm: size(),
                volume_mm3: 21534.2,
                solids: 1,
                mesh_only: false,
                fits_target: Some(true),
                key_dimensions: vec![KeyDimension {
                    name: Name::parse("width").unwrap(),
                    value: 60.0,
                    unit: Unit::Mm,
                }],
                pieces: vec![Piece {
                    index: 1,
                    kind: PieceKind::Part,
                    bounding_box_mm: size(),
                    fits_target: Some(true),
                }],
            }),
        ),
    ]
}

#[test]
fn every_task_has_typed_params_and_data_that_round_trip() {
    let samples = task_samples();
    let tasks: Vec<Task> = samples.iter().map(|(p, _)| p.task()).collect();
    assert_eq!(tasks, Task::ALL);
    for (params, data) in samples {
        let task = params.task();
        let object = params.to_object();
        assert_eq!(TaskParams::parse(task, &object).unwrap(), params, "{task}");
        let object = data.to_object();
        assert_eq!(TaskData::parse(task, &object).unwrap(), data, "{task}");
        // Through the messages and back.
        let line = encode_line(&WorkerMessage::Result(RunResult {
            run_id: RunId::parse("wrk_01JEZ3Q6V8C0000000000000W1").unwrap(),
            outputs: vec![],
            data: object,
            warnings: vec![],
        }))
        .unwrap();
        let WorkerMessage::Result(result) = decode_line(&line).unwrap() else {
            panic!("result")
        };
        assert_eq!(TaskData::parse(task, &result.data).unwrap(), data, "{task}");
    }
}

#[test]
fn data_of_another_task_is_refused() {
    let samples = task_samples();
    let build = samples[6].1.to_object();
    assert!(TaskData::parse(Task::MeshCleanScale, &build).is_err());
    assert!(TaskData::parse(Task::MeshMeasure, &build).is_err());
    let mut params = samples[6].0.to_object();
    params["render_px"] = json!(4096);
    assert!(TaskParams::parse(Task::CadBuild, &params).is_err());
    let measure = json!({"measurements": []});
    assert!(TaskParams::parse(Task::MeshMeasure, measure.as_object().unwrap()).is_err());
    let measure = json!({"measurements": [{"kind": "curvature"}]});
    assert!(TaskParams::parse(Task::MeshMeasure, measure.as_object().unwrap()).is_err());
}

#[test]
fn design_invalid_detail_carries_design_errors() {
    let invalid = DesignInvalid {
        errors: vec![DesignError {
            code: DesignErrorCode::SelectionEmpty,
            path: "/features/2/edges".into(),
            feature_id: Name::parse("inner_round"),
            message: "The edge selector matches nothing.".into(),
        }],
    };
    let detail = match serde_json::to_value(&invalid).unwrap() {
        Value::Object(o) => o,
        _ => unreachable!(),
    };
    let error = WorkerMessage::Error(RunError {
        run_id: RunId::parse("wrk_01JEZ3Q6V8C0000000000000W1").unwrap(),
        code: ErrorCode::DesignInvalid,
        message: "The design document failed its checks.".into(),
        retryable: false,
        retry_on_cpu: false,
        detail: Some(detail),
    });
    let line = encode_line(&error).unwrap();
    let WorkerMessage::Error(back) = decode_line(&line).unwrap() else {
        panic!("error")
    };
    let back: DesignInvalid = serde_json::from_value(Value::Object(back.detail.unwrap())).unwrap();
    assert_eq!(back, invalid);
}
