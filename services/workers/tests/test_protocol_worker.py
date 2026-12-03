"""The worker protocol in Python: the generated models and the framing.

``docs/specs/worker-protocol.md``. Every message type and every task's params
and data round-trip through the models; the spec's examples parse.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest
from pydantic import BaseModel, ValidationError

from refab_workers.protocol import models
from refab_workers.protocol.worker import (
    MAX_LINE_BYTES,
    FrameError,
    decode_host_line,
    decode_worker_line,
    encode_line,
)

ROOT = Path(__file__).resolve().parents[3]
SPEC = (ROOT / "docs/specs/worker-protocol.md").read_text("utf-8")
RUN_ID = "wrk_01JEZ3Q6V8C0000000000000W1"
SHA = "9f2c4e1b7a6d3c5e8f0a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60"


def spec_example(heading: str) -> dict[str, Any]:
    rest = SPEC[SPEC.index(heading) :]
    start = rest.index("```json\n") + len("```json\n")
    return json.loads(rest[start : rest.index("\n```", start)])


def same_json(model: BaseModel) -> Any:
    return json.loads(model.model_dump_json(exclude_none=True, by_alias=True))


FREE_OBJECTS = {"params", "data", "detail"}
"""Fields that hold any JSON object: written back as given, nulls included."""


def drop_nulls(value: Any) -> Any:
    """``value`` as the models write it: unset optional fields left out."""
    if isinstance(value, dict):
        return {k: v if k in FREE_OBJECTS else drop_nulls(v) for k, v in value.items() if v is not None}
    if isinstance(value, list):
        return [drop_nulls(v) for v in value]
    return value


# ------------------------------------------------------------ every message

WORKER_MESSAGES = {
    "hello": spec_example("### `hello`"),
    "progress": spec_example("### `progress`"),
    "result": spec_example("### `result`"),
    "progress without a message": {
        "type": "progress", "run_id": RUN_ID, "stage": "load", "stage_index": 1, "stage_count": 1, "fraction": 0,
    },
    "error": {
        "type": "error", "run_id": RUN_ID, "code": "design_invalid", "message": "The design was refused.",
        "retryable": False, "retry_on_cpu": False,
        "detail": {"errors": [{"code": "schema_invalid", "path": "/features/0", "feature_id": "base",
                               "message": "This field is not allowed here."}]},
    },
    "error without detail": {
        "type": "error", "run_id": RUN_ID, "code": "gpu_failed", "message": "The GPU stage failed.",
        "retryable": True, "retry_on_cpu": True,
    },
}

HOST_MESSAGES = {
    "run": spec_example("### `run`"),
    "run on a GPU": {
        "type": "run", "v": 1, "run_id": RUN_ID, "attempt": 2, "task": "photogrammetry.reconstruct",
        "tier": "cuda",
        "gpu": {"vendor": "nvidia", "name": "RTX 4070", "pci_bus_id": "0000:01:00.0", "vram_mb": 12282,
                "cuda_compute_capability": "8.9", "driver_cuda_version": "12.4"},
        "engine": {"name": "colmap", "version": "3.11.1", "root": "C:\\Refab\\engines\\colmap",
                   "programs_dir": "bin"},
        "limits": {"time_s": 3600, "memory_mb": 16384, "output_mb": 4096, "disk_mb": 20480},
        "deadline": "2026-12-03T11:00:00Z",
        "inputs": {"photos": ["in/photos/001.jpg", "in/photos/002.jpg"]},
        "params": {"pipeline": "standard"},
    },
    "cancel": {"type": "cancel", "run_id": RUN_ID, "reason": "person"},
}


@pytest.mark.parametrize("name", WORKER_MESSAGES)
def test_each_worker_message_round_trips(name: str) -> None:
    sent = WORKER_MESSAGES[name]
    line = json.dumps(sent).encode() + b"\n"
    message = decode_worker_line(line)
    assert message.root.type == sent["type"]
    assert same_json(message) == drop_nulls(sent)
    assert decode_worker_line(encode_line(message)) == message


@pytest.mark.parametrize("name", HOST_MESSAGES)
def test_each_host_message_round_trips(name: str) -> None:
    sent = HOST_MESSAGES[name]
    message = decode_host_line(json.dumps(sent).encode() + b"\n")
    assert message.root.type == sent["type"]
    assert same_json(message) == drop_nulls(sent)
    assert decode_host_line(encode_line(message)) == message


def test_every_message_type_is_covered() -> None:
    assert {m["type"] for m in WORKER_MESSAGES.values()} == {"hello", "progress", "result", "error"}
    assert {m["type"] for m in HOST_MESSAGES.values()} == {"run", "cancel"}


def test_every_task_and_error_code_is_in_the_spec() -> None:
    for task in models.WorkerTask:
        assert f"| `{task.value}` |" in SPEC, task
    for code in models.WorkerErrorCode:
        assert f"`{code.value}`" in SPEC, code


# ------------------------------------------------------------ refusals


def test_unknown_fields_are_ignored() -> None:
    sent = {**WORKER_MESSAGES["progress"], "eta_s": 12}
    message = decode_worker_line(json.dumps(sent).encode())
    assert same_json(message) == WORKER_MESSAGES["progress"]


@pytest.mark.parametrize(
    "change",
    [
        {"type": "goodbye"},
        {"v": 2},
        {"tasks": ["cad.unknown"]},
    ],
)
def test_a_bad_hello_is_refused(change: dict[str, Any]) -> None:
    with pytest.raises(FrameError):
        decode_worker_line(json.dumps({**WORKER_MESSAGES["hello"], **change}).encode())


@pytest.mark.parametrize(
    "change",
    [
        {"run_id": "wrk_01JEXAMPLE0000000000000000"},
        {"run_id": "run_01JEZ3Q6V8C0000000000000W1"},
        {"attempt": 0},
        {"tier": "tpu"},
        {"inputs": {"document": "../secrets.json"}},
        {"inputs": {"document": "C:\\in\\document.json"}},
        {"inputs": {"document": "/in/document.json"}},
    ],
)
def test_a_bad_run_is_refused(change: dict[str, Any]) -> None:
    with pytest.raises(FrameError):
        decode_host_line(json.dumps({**HOST_MESSAGES["run"], **change}).encode())


def test_a_fraction_outside_0_to_1_is_refused() -> None:
    with pytest.raises(FrameError):
        decode_worker_line(json.dumps({**WORKER_MESSAGES["progress"], "fraction": 1.5}).encode())


# ------------------------------------------------------------ framing


def test_a_line_of_64_kib_is_read_and_a_longer_one_refused() -> None:
    sent = dict(WORKER_MESSAGES["progress"])
    base = len(json.dumps({**sent, "message": ""}).encode()) + 1
    sent["message"] = "x" * (MAX_LINE_BYTES - base)
    line = json.dumps(sent).encode() + b"\n"
    assert len(line) == MAX_LINE_BYTES
    message = decode_worker_line(line)
    assert len(encode_line(message)) <= MAX_LINE_BYTES
    sent["message"] += "x"
    with pytest.raises(FrameError):
        decode_worker_line(json.dumps(sent).encode() + b"\n")


def test_a_line_ending_in_crlf_is_read() -> None:
    line = json.dumps(WORKER_MESSAGES["hello"]).encode() + b"\r\n"
    assert decode_worker_line(line).root.type == "hello"


def test_one_line_holds_one_object() -> None:
    line = json.dumps(WORKER_MESSAGES["hello"]).encode()
    with pytest.raises(FrameError):
        decode_worker_line(line + b" " + line)
    assert encode_line(decode_worker_line(line)).count(b"\n") == 1


# ------------------------------------------------------------ task params and data

TASK_PARAMS: dict[str, tuple[type[BaseModel], dict[str, Any]]] = {
    "noop.echo": (models.WorkerEchoParams, {"echo": {"anything": [1, 2]}}),
    "photogrammetry.reconstruct": (
        models.WorkerReconstructParams,
        {"pipeline": "full", "max_image_px": 3200, "scale_card": "v1", "scale_bar_mm": 100},
    ),
    "mesh.clean_scale": (
        models.WorkerCleanScaleParams,
        {"scale_card": "v1", "target_faces": 500000, "cad_faces": 20000, "render_px": 1024,
         "renders": ["iso", "front"]},
    ),
    "mesh.prepare": (models.WorkerRenderParams, {"renders": ["iso"], "render_px": 512}),
    "cad.inspect": (models.WorkerRenderParams, {"renders": ["top", "right"], "render_px": 2048}),
    "mesh.measure": (
        models.WorkerMeasureParams,
        {"measurements": [
            {"kind": "bounding_box"},
            {"kind": "volume"},
            {"kind": "section", "axis": "Z", "offset": 2.5},
            {"kind": "thickness", "point": [0, 0, 50], "direction": "-Z"},
        ]},
    ),
    "cad.build": (models.WorkerBuildParams, {
        **spec_example("### `run`")["params"],
        "target": {"printer_id": "prn_01JEZ3Q6V8C0000000000000W1", "build_volume_mm": {"x": 256, "y": 256, "z": 256},
                   "nozzle_diameter_mm": None, "hole_clearance_mm": 0.2, "chosen": "intake"},
    }),
}


@pytest.mark.parametrize("task", TASK_PARAMS)
def test_each_tasks_params_round_trip(task: str) -> None:
    model, params = TASK_PARAMS[task]
    try:
        parsed = model.model_validate(params)
    except ValidationError as e:  # pragma: no cover - the message says which field
        pytest.fail(f"{task}: {e}")
    assert model.model_validate(same_json(parsed)) == parsed


def test_every_task_has_params() -> None:
    assert set(TASK_PARAMS) == {t.value for t in models.WorkerTask}


def test_the_result_example_is_cad_build_data() -> None:
    data = spec_example("### `result`")["data"]
    parsed = models.WorkerBuildData.model_validate(data)
    assert same_json(parsed) == drop_nulls(data)


def test_the_design_invalid_detail_is_a_design_refusal() -> None:
    detail = WORKER_MESSAGES["error"]["detail"]
    parsed = models.DesignInvalid.model_validate(detail)
    assert same_json(parsed) == detail
