"""The worker's protocol loop: one run per process.

``docs/specs/worker-protocol.md``. The server starts ``python -I -B -X utf8
-m refab_workers`` in the attempt's run folder. This module:

1. installs the audit hook (``sandbox``) for the run folder;
2. sends ``hello`` with the tasks this build holds (``tasks``);
3. reads the one ``run``, checks it (the task, its params, its inputs under
   ``in/``, the engine pack's programs folder) and makes ``out/`` and
   ``tmp/``; a bad ``run`` ends with ``bad_request``, a missing input with
   ``input_missing``;
4. runs the task's command in a thread while reading standard input for
   ``cancel`` (a closed standard input means the same), passing ``progress``
   on at most 4 a second and repeating the last one at least every 30 s;
5. ends with exactly one ``result`` (each output checked and hashed) or
   ``error``, and writes nothing more.

A task's command gets a ``RunContext`` and returns a ``TaskResult`` or
raises ``TaskError``. Anything else it raises is ``internal``: the message
stays general and the details go to standard error, the worker's log.
"""

from __future__ import annotations

import hashlib
import json
import logging
import os
import tempfile
import threading
import time
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path
from typing import IO, Any

from pydantic import BaseModel, ValidationError

from . import __version__, sandbox
from .protocol import models
from .protocol.worker import (
    HEARTBEAT_S,
    MAX_LINE_BYTES,
    MAX_PROGRESS_PER_S,
    PROTOCOL_VERSION,
    FrameError,
    decode_host_line,
    encode_line,
)
from .tasks import COMMANDS, RETRY_ON_CPU, RETRYABLE, available_tasks

log = logging.getLogger("refab_workers")

HEARTBEAT_EVERY_S = HEARTBEAT_S - 5
"""The last progress is repeated after this long without one (under 30 s)."""

PROGRESS_GAP_S = 1 / MAX_PROGRESS_PER_S
"""At least this long between two progress messages."""

CANCEL_GRACE_S = 8.0
"""After a cancel, the command has this long to stop before the worker
answers ``cancelled`` and exits anyway (the host ends it after 10 s)."""

TICK_S = 0.05

ErrorCode = models.WorkerErrorCode


# ------------------------------------------------------------ what a command returns


class TaskError(Exception):
    """A run that ends with ``error``. ``retryable`` and ``retry_on_cpu``
    default to what "Errors" gives the code."""

    def __init__(
        self,
        code: ErrorCode,
        message: str,
        *,
        retryable: bool | None = None,
        retry_on_cpu: bool | None = None,
        detail: dict[str, Any] | None = None,
    ) -> None:
        super().__init__(message)
        self.code = ErrorCode(code)
        self.message = message
        self.retryable = self.code in RETRYABLE if retryable is None else retryable
        self.retry_on_cpu = self.code in RETRY_ON_CPU if retry_on_cpu is None else retry_on_cpu
        self.detail = detail


class Cancelled(Exception):
    """Raised by ``RunContext.check_cancelled`` once the run is cancelled."""


@dataclass
class Output:
    """A file the command wrote: ``path`` relative to the run folder, under ``out/``."""

    name: str
    path: str
    media_type: str


@dataclass
class TaskResult:
    data: BaseModel | dict[str, Any]
    outputs: list[Output] = field(default_factory=list)
    warnings: list[models.WorkerWarning] = field(default_factory=list)


# ------------------------------------------------------------ writing lines


class Emitter:
    """Writes protocol lines: one at a time, nothing after the last one,
    progress at most 4 a second and at least every ``HEARTBEAT_EVERY_S``."""

    def __init__(self, out: IO[bytes], clock: Callable[[], float] = time.monotonic) -> None:
        self._out = out
        self._clock = clock
        self._lock = threading.Lock()
        self._closed = False
        self._run_id: str | None = None
        self._last: dict[str, Any] | None = None
        self._pending: dict[str, Any] | None = None
        self._last_sent = clock()

    def _write(self, message: BaseModel) -> None:
        line = encode_line(message)
        self._out.write(line)
        self._out.flush()
        self._last_sent = self._clock()

    def send(self, message: BaseModel) -> None:
        with self._lock:
            if self._closed:
                raise RuntimeError("the run already ended")
            self._write(message)

    def begin(self, run_id: str) -> None:
        """From now on ``tick`` sends heartbeats for this run."""
        with self._lock:
            self._run_id = run_id
            self._last_sent = self._clock()

    def progress(self, stage: str, stage_index: int, stage_count: int, fraction: float, message: str | None) -> None:
        with self._lock:
            if self._closed or self._run_id is None:
                return
            floor = self._last["fraction"] if self._last else 0.0
            if self._pending:
                floor = max(floor, self._pending["fraction"])
            values = {
                "type": "progress",
                "run_id": self._run_id,
                "stage": stage,
                "stage_index": stage_index,
                "stage_count": stage_count,
                "fraction": min(1.0, max(floor, float(fraction))),
                "message": message,
            }
            models.WorkerMessageProgress.model_validate(values)  # a bad stage name fails in the command
            self._pending = values
            self._flush_locked(self._clock())

    def tick(self) -> None:
        with self._lock:
            if self._closed or self._run_id is None:
                return
            now = self._clock()
            if self._pending is not None:
                self._flush_locked(now)
            elif now - self._last_sent >= HEARTBEAT_EVERY_S:
                values = self._last or {
                    "type": "progress",
                    "run_id": self._run_id,
                    "stage": "start",
                    "stage_index": 1,
                    "stage_count": 1,
                    "fraction": 0.0,
                }
                self._write(models.WorkerMessageProgress.model_validate(values))

    def _flush_locked(self, now: float) -> None:
        if self._pending is None or (self._last is not None and now - self._last_sent < PROGRESS_GAP_S):
            return
        self._write(models.WorkerMessageProgress.model_validate(self._pending))
        self._last, self._pending = self._pending, None

    def finish(self, message: BaseModel) -> None:
        """The last message (``result`` or ``error``); nothing is written after it."""
        with self._lock:
            if self._closed:
                return
            self._closed = True
            self._write(message)

    @property
    def closed(self) -> bool:
        return self._closed


# ------------------------------------------------------------ the run


class RunContext:
    """What a task's command sees of its run."""

    def __init__(self, run: models.WorkerRun, params: BaseModel, run_dir: Path, emitter: Emitter) -> None:
        self.run = run
        self.params = params
        self.run_dir = run_dir
        self.in_dir = run_dir / "in"
        self.out_dir = run_dir / "out"
        self.tmp_dir = run_dir / "tmp"
        self.engine_programs: Path | None = None
        self._emitter = emitter
        self._cancel = threading.Event()
        self.cancel_reason: str | None = None
        self.ignores_cancel = False

    def input(self, name: str) -> Path | list[Path] | dict[str, Path]:
        """An input by name: one path, a list, or paths by ID (absolute)."""
        value = self.run.inputs[name].root
        if isinstance(value, list):
            return [self.run_dir / p.root for p in value]
        if isinstance(value, dict):
            return {k: self.run_dir / p.root for k, p in value.items()}
        return self.run_dir / value.root

    def progress(self, stage: str, stage_index: int, stage_count: int, fraction: float, message: str | None = None) -> None:
        self._emitter.progress(stage, stage_index, stage_count, fraction, message)

    @property
    def cancelled(self) -> bool:
        return self._cancel.is_set()

    def check_cancelled(self) -> None:
        if self._cancel.is_set() and not self.ignores_cancel:
            raise Cancelled

    def wait(self, seconds: float) -> bool:
        """Sleeps up to ``seconds``; returns early, True, on a cancel (unless ignored)."""
        if self.ignores_cancel:
            time.sleep(seconds)
            return False
        return self._cancel.wait(seconds)

    def request_cancel(self, reason: str) -> None:
        if not self._cancel.is_set():
            self.cancel_reason = reason
            self._cancel.set()


def _error(run_id: str, code: ErrorCode, message: str, *, retryable: bool | None = None,
           retry_on_cpu: bool | None = None, detail: dict[str, Any] | None = None) -> models.WorkerMessageError:
    e = TaskError(code, message, retryable=retryable, retry_on_cpu=retry_on_cpu, detail=detail)
    return models.WorkerMessageError(
        type="error", run_id=models.WorkerRunId(run_id), code=e.code, message=e.message,
        retryable=e.retryable, retry_on_cpu=e.retry_on_cpu, detail=e.detail,
    )


def _run_id_of(line: bytes) -> str | None:
    """The run ID of a ``run`` line that failed its checks, if it has a valid one."""
    try:
        value = json.loads(line)
        return models.WorkerRunId.model_validate(value.get("run_id")).root if isinstance(value, dict) else None
    except (ValueError, ValidationError):
        return None


def _inside(path: Path, root: Path) -> bool:
    try:
        return os.path.commonpath([os.path.realpath(path), os.path.realpath(root)]) == os.path.realpath(root)
    except ValueError:
        return False


def _check_inputs(run: models.WorkerRun, run_dir: Path) -> None:
    """Every input is under ``in/``, a regular file, not a link."""
    for name, value in run.inputs.items():
        root = value.root
        paths = root if isinstance(root, list) else list(root.values()) if isinstance(root, dict) else [root]
        for p in paths:
            text = p.root
            if not text.startswith("in/"):
                raise TaskError(ErrorCode.bad_request, f"The input {name} is not under in/.")
            full = run_dir / text
            if full.is_symlink() or not _inside(full, run_dir / "in"):
                raise TaskError(ErrorCode.bad_request, f"The input {name} is a link.")
            if not full.is_file():
                raise TaskError(ErrorCode.input_missing, f"The input {name} is missing.")


def _engine_programs(run: models.WorkerRun) -> Path | None:
    if run.engine is None:
        return None
    root = Path(run.engine.root)
    programs = root / run.engine.programs_dir
    if not root.is_absolute() or not _inside(programs, root):
        raise TaskError(ErrorCode.bad_request, "The engine pack's programs folder is not inside the pack.")
    return programs


def _outputs(result: TaskResult, run_dir: Path) -> list[models.WorkerOutput]:
    out_dir = run_dir / "out"
    checked = []
    for output in result.outputs:
        path = models.WorkerRunPath.model_validate(output.path).root
        full = run_dir / path
        if not path.startswith("out/") or full.is_symlink() or not full.is_file() or not _inside(full, out_dir):
            raise ValueError(f"output {output.name} is not a regular file under out/")
        digest = hashlib.sha256()
        with open(full, "rb") as f:
            for chunk in iter(lambda: f.read(1 << 20), b""):
                digest.update(chunk)
        checked.append(
            models.WorkerOutput(
                name=models.WorkerOutputName(output.name), path=models.WorkerRunPath(path),
                media_type=output.media_type, sha256=digest.hexdigest(), bytes=full.stat().st_size,
            )
        )
    return checked


def _data(result: TaskResult, data_model: type[BaseModel] | None) -> dict[str, Any]:
    data = result.data
    if isinstance(data, BaseModel):
        data = json.loads(data.model_dump_json(exclude_none=True, by_alias=True))
    if data_model is not None:
        data_model.model_validate(data)
    return data


class _Reader(threading.Thread):
    """Reads standard input after ``run``: a ``cancel`` for this run, or the
    end of input, cancels it. Anything else is logged and ignored."""

    def __init__(self, stdin: IO[bytes], ctx: RunContext) -> None:
        super().__init__(name="refab-stdin", daemon=True)
        self._stdin = stdin
        self._ctx = ctx

    def run(self) -> None:
        while True:
            try:
                line = self._stdin.readline(MAX_LINE_BYTES + 1)
            except (OSError, ValueError):
                line = b""
            if not line:
                log.info("standard input closed: cancelling")
                self._ctx.request_cancel("closed")
                return
            try:
                message = decode_host_line(line).root
            except FrameError as e:
                log.warning("ignored a line from the server: %s", e)
                continue
            if isinstance(message, models.WorkerCancel) and message.run_id.root == self._ctx.run.run_id.root:
                log.info("cancel (%s)", message.reason.value)
                self._ctx.request_cancel(message.reason.value)
            else:
                log.warning("ignored a %s message during the run", message.type)


def main(proto_out: IO[bytes], stdin: IO[bytes], run_dir: Path, *, install_hook: bool = True) -> int:
    """One run, start to end. Returns the process's exit code."""
    run_dir = Path(os.path.realpath(run_dir))
    fence = sandbox.install(run_dir) if install_hook else None
    emitter = Emitter(proto_out)
    tasks = available_tasks()
    emitter.send(models.WorkerMessageHello(type="hello", v=PROTOCOL_VERSION, worker_version=__version__, tasks=tasks))

    line = stdin.readline(MAX_LINE_BYTES + 1)
    if not line:
        log.info("standard input closed before run")
        return 0
    try:
        message = decode_host_line(line).root
    except FrameError as e:
        run_id = _run_id_of(line)
        log.error("refused the run message: %s", e)
        if run_id is None:
            return 2
        emitter.finish(_error(run_id, ErrorCode.bad_request, "The run message is malformed."))
        return 0
    if not isinstance(message, models.WorkerRun):
        log.info("cancelled before the run started")
        return 0

    run = message
    run_id = run.run_id.root
    log.info("run %s attempt %d: %s on %s", run_id, run.attempt, run.task.value, run.tier.value)
    command = COMMANDS[run.task]
    try:
        if run.task not in tasks:
            raise TaskError(ErrorCode.bad_request, "This worker cannot run that task.")
        try:
            params = command.params.model_validate(run.params)
        except ValidationError:
            raise TaskError(ErrorCode.bad_request, "The task's parameters are not valid.") from None
        _check_inputs(run, run_dir)
        programs = _engine_programs(run)
        for sub in ("out", "tmp"):
            (run_dir / sub).mkdir(exist_ok=True)
    except TaskError as e:
        emitter.finish(_error(run_id, e.code, e.message, retryable=e.retryable, detail=e.detail))
        return 0
    if programs is not None and fence is not None:
        fence.allow_programs_under(programs)
    tempfile.tempdir = str(run_dir / "tmp")

    ctx = RunContext(run, params, run_dir, emitter)
    ctx.engine_programs = programs
    emitter.begin(run_id)
    outcome: dict[str, Any] = {}

    def work() -> None:
        try:
            outcome["result"] = command.load()(ctx)
        except BaseException as e:  # noqa: BLE001 - every outcome is reported
            outcome["error"] = e

    worker = threading.Thread(target=work, name="refab-task", daemon=True)
    worker.start()
    _Reader(stdin, ctx).start()

    cancelled_at: float | None = None
    while worker.is_alive():
        worker.join(TICK_S)
        emitter.tick()
        if ctx.cancelled and not ctx.ignores_cancel:
            cancelled_at = cancelled_at or time.monotonic()
            if time.monotonic() - cancelled_at > CANCEL_GRACE_S:
                log.warning("the task did not stop within %.0f s of the cancel", CANCEL_GRACE_S)
                break

    emitter.finish(_finish(ctx, command.data, outcome, worker.is_alive()))
    return 0


def _finish(ctx: RunContext, data_model: type[BaseModel] | None, outcome: dict[str, Any], still_running: bool) -> BaseModel:
    run_id = ctx.run.run_id.root
    error = outcome.get("error")
    if still_running or isinstance(error, Cancelled) or (ctx.cancelled and not ctx.ignores_cancel):
        return _error(run_id, ErrorCode.cancelled, "The run was cancelled.", retryable=False)
    if isinstance(error, TaskError):
        return _error(run_id, error.code, error.message, retryable=error.retryable,
                      retry_on_cpu=error.retry_on_cpu, detail=error.detail)
    if error is not None:
        log.error("the task failed", exc_info=error)
        return _error(run_id, ErrorCode.internal, "The worker failed unexpectedly.")
    result = outcome.get("result")
    try:
        if not isinstance(result, TaskResult):
            raise TypeError(f"the task returned {type(result).__name__}, not a TaskResult")
        message = models.WorkerMessageResult(
            type="result", run_id=models.WorkerRunId(run_id), outputs=_outputs(result, ctx.run_dir),
            data=_data(result, data_model), warnings=result.warnings,
        )
        encode_line(message)  # a result too long for one line is the worker's fault
        return message
    except (TypeError, ValueError, OSError, FrameError) as e:
        log.error("the task's result is not valid: %s", e)
        return _error(run_id, ErrorCode.internal, "The worker produced an invalid result.")
