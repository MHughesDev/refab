"""The protocol loop with the no-op worker (P1-05; ``worker-protocol.md``, "Tests").

Each test runs the real worker process (``python -I -B -X utf8 -m
refab_workers``) in a run folder and speaks the protocol on its pipes:
``hello``, ``run``, progress, ``result``, ``error``, ``cancel``, a closed
standard input, a bad ``run``; standard output carries only protocol lines
even when a library prints; the audit hook refuses the network.
"""

from __future__ import annotations

import hashlib
import json
import queue
import time
from pathlib import Path

import pytest
from worker_process import RUN_ID, Worker, make_run_folder, run_message

from refab_workers import __version__
from refab_workers.protocol import models
from refab_workers.tasks import available_tasks


@pytest.fixture
def run_dir(tmp_path: Path) -> Path:
    return make_run_folder(tmp_path)


@pytest.fixture
def started(run_dir: Path):
    worker = Worker(run_dir)
    hello = worker.read()
    yield worker, hello
    worker.kill()


def test_protocol_loop_with_a_noop_worker(run_dir: Path, started) -> None:
    worker, hello = started
    assert hello.type == "hello"
    assert hello.v == 1
    assert hello.worker_version == __version__
    assert hello.tasks == available_tasks()  # the tasks whose modules this build holds, in the spec's order
    assert hello.tasks[0] == models.WorkerTask.noop_echo

    params = {"progress_steps": 3, "sleep_s": 0.9, "write_bytes": 5000}
    worker.send(run_message(params=params))
    progress, last = worker.read_until_last()

    assert last.type == "result", last
    assert last.run_id.root == RUN_ID
    assert last.data == params
    [output] = last.outputs
    content = (run_dir / "out/echo.bin").read_bytes()
    assert (output.name.root, output.path.root, output.media_type) == ("echo", "out/echo.bin", "application/octet-stream")
    assert (output.bytes, output.sha256.root) == (5000, hashlib.sha256(content).hexdigest())
    assert [p.fraction for p in progress] == pytest.approx([1 / 3, 2 / 3, 1.0])
    assert {(p.stage.root, p.stage_index, p.stage_count) for p in progress} == {("echo", 1, 1)}
    assert worker.read() is None  # nothing after the last message
    assert worker.wait() == 0


def test_stdout_carries_only_protocol_lines_when_a_library_prints(started) -> None:
    worker, _ = started
    worker.send(run_message(params={"progress_steps": 2}))
    worker.read_until_last()
    worker.wait()
    for line in worker.raw:
        json.loads(line)  # every line is a protocol message
    time.sleep(0.2)
    assert b"as a chatty library would print" in worker.stderr
    assert b"written to descriptor 1" in worker.stderr


@pytest.mark.parametrize(
    ("code", "retryable", "retry_on_cpu"),
    [("design_invalid", False, False), ("engine_failed", True, False), ("gpu_failed", False, True),
     ("internal", True, False), ("input_invalid", False, False)],
)
def test_fail_ends_with_error_and_the_retry_table(started, code: str, retryable: bool, retry_on_cpu: bool) -> None:
    worker, _ = started
    worker.send(run_message(params={"fail": code}))
    _, last = worker.read_until_last()
    assert last.type == "error"
    assert (last.code.value, last.retryable, last.retry_on_cpu) == (code, retryable, retry_on_cpu)
    assert worker.wait() == 0


def test_cancel_stops_the_run_with_cancelled(started) -> None:
    worker, _ = started
    worker.send(run_message(params={"sleep_s": 60}))
    time.sleep(0.3)
    begun = time.monotonic()
    worker.send({"type": "cancel", "run_id": RUN_ID, "reason": "person"})
    _, last = worker.read_until_last()
    assert (last.type, last.code.value, last.retryable) == ("error", "cancelled", False)
    assert worker.wait() == 0
    assert time.monotonic() - begun < 10


def test_closing_stdin_means_cancel(started) -> None:
    worker, _ = started
    worker.send(run_message(params={"progress_steps": 100, "sleep_s": 60}))
    worker.read()  # the first progress
    worker.close_stdin()
    _, last = worker.read_until_last()
    assert last.code.value == "cancelled"


def test_a_cancel_for_another_run_is_ignored(started) -> None:
    worker, _ = started
    worker.send(run_message(params={"sleep_s": 1.0}))
    worker.send({"type": "cancel", "run_id": "wrk_01JEZ3Q6V8C0000000000000W2", "reason": "person"})
    _, last = worker.read_until_last()
    assert last.type == "result"


def test_ignore_cancel_neither_stops_nor_answers(started) -> None:
    worker, _ = started
    worker.send(run_message(params={"sleep_s": 60, "ignore_cancel": True}))
    time.sleep(0.3)
    worker.send({"type": "cancel", "run_id": RUN_ID, "reason": "person"})
    with pytest.raises(queue.Empty):  # nothing answers
        worker.read(timeout=2)
    assert worker.proc.poll() is None  # the host has to end it


@pytest.mark.parametrize("target", ["127.0.0.1:9", "192.0.2.10:80", "localhost:80"])
def test_the_audit_hook_refuses_the_network(started, target: str) -> None:
    worker, _ = started
    worker.send(run_message(params={"connect": target}))
    _, last = worker.read_until_last()
    assert (last.type, last.code.value, last.retryable, last.detail) == ("error", "internal", False, {"connect": "refused"})
    assert worker.wait() == 0


def test_a_missing_input_is_input_missing(started) -> None:
    worker, _ = started
    worker.send(run_message(inputs={"document": "in/document.json"}))
    _, last = worker.read_until_last()
    assert (last.code.value, last.retryable) == ("input_missing", False)


def test_an_input_outside_in_is_bad_request(run_dir: Path, started) -> None:
    worker, _ = started
    (run_dir / "tmp/x.json").write_text("{}")
    worker.send(run_message(inputs={"document": "tmp/x.json"}))
    _, last = worker.read_until_last()
    assert last.code.value == "bad_request"


def test_a_linked_input_is_bad_request(run_dir: Path, tmp_path: Path, started) -> None:
    worker, _ = started
    secret = tmp_path / "secret.json"
    secret.write_text("{}")
    (run_dir / "in/document.json").symlink_to(secret)
    worker.send(run_message(inputs={"document": "in/document.json"}))
    _, last = worker.read_until_last()
    assert last.code.value == "bad_request"


def test_an_input_that_exists_reaches_the_task(run_dir: Path, started) -> None:
    worker, _ = started
    (run_dir / "in/photos").mkdir()
    for name in ("001.jpg", "002.jpg"):
        (run_dir / "in/photos" / name).write_bytes(b"\xff\xd8")
    worker.send(run_message(inputs={"photos": ["in/photos/001.jpg", "in/photos/002.jpg"]}))
    _, last = worker.read_until_last()
    assert last.type == "result"


@pytest.mark.parametrize(
    "change",
    [
        {"params": {"progress_steps": -1}},
        {"task": "cad.build", "params": {"exports": ["stl"], "renders": [], "render_px": 1024, "target": None}},
        {"inputs": {"document": "../secrets.json"}},
        {"v": 2},
    ],
)
def test_a_bad_run_is_bad_request(started, change: dict) -> None:
    worker, _ = started
    worker.send({**run_message(), **change})
    _, last = worker.read_until_last()
    assert (last.type, last.code.value, last.retryable) == ("error", "bad_request", False)
    assert worker.wait() == 0


def test_a_run_without_a_run_id_exits_without_a_message(started) -> None:
    worker, _ = started
    worker.send({"type": "run", "v": 1})
    assert worker.read() is None
    assert worker.wait() == 2


def test_stdin_closed_before_run_exits(started) -> None:
    worker, _ = started
    worker.close_stdin()
    assert worker.read() is None
    assert worker.wait() == 0
