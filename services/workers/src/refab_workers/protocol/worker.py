"""Worker protocol framing: one JSON object per line on the pipes.

``docs/specs/worker-protocol.md``, "Framing". The message models
(``WorkerMessage`` from the worker, ``WorkerHostMessage`` from the server, and
each task's params and data) are generated from the Rust types in
``models.py``. They ignore fields they do not know; an unknown ``type`` or a
``v`` other than 1 is refused. The protocol loop is ``refab_workers.runtime``.
"""

from __future__ import annotations

from pydantic import BaseModel

from .models import WorkerHostMessage, WorkerMessage

PROTOCOL_VERSION = 1
"""``v`` in ``hello`` and ``run``."""

MAX_LINE_BYTES = 64 * 1024
"""The longest line, its newline included."""

HELLO_TIMEOUT_S = 30
"""A worker sends ``hello`` within this many seconds of starting."""

HEARTBEAT_S = 30
"""A worker sends ``progress`` at least this often."""

MAX_PROGRESS_PER_S = 4
"""A worker sends at most this many ``progress`` messages a second."""


class FrameError(ValueError):
    """A line that is too long or not one protocol message: a protocol error."""


def encode_line(message: WorkerMessage | WorkerHostMessage | BaseModel) -> bytes:
    """One message as one line, ``\\n`` included. Optional fields that are
    unset are left out, as the Rust side writes them."""
    line = message.model_dump_json(exclude_none=True, by_alias=True).encode("utf-8") + b"\n"
    if len(line) > MAX_LINE_BYTES:
        raise FrameError(f"line longer than {MAX_LINE_BYTES} bytes")
    return line


def _strip(line: bytes) -> bytes:
    if len(line) > MAX_LINE_BYTES:
        raise FrameError(f"line longer than {MAX_LINE_BYTES} bytes")
    if line.endswith(b"\n"):
        line = line[:-1]
    if line.endswith(b"\r"):
        line = line[:-1]
    return line


def decode_worker_line(line: bytes) -> WorkerMessage:
    """A line the worker wrote (the server's side; tests)."""
    try:
        return WorkerMessage.model_validate_json(_strip(line))
    except ValueError as e:
        raise FrameError(f"not a worker message: {e}") from None


def decode_host_line(line: bytes) -> WorkerHostMessage:
    """A line the server wrote (the worker's side)."""
    try:
        return WorkerHostMessage.model_validate_json(_strip(line))
    except ValueError as e:
        raise FrameError(f"not a host message: {e}") from None
