"""``noop.echo``: the test task (``docs/specs/worker-protocol.md``, "Tasks").

Each param proves one part of the protocol, in this order: it prints to
standard output as a library would (the runtime sends that to standard
error), allocates ``allocate_mb``, tries ``connect`` (the audit hook refuses
it: ``error`` ``internal``, not retryable, ``detail.connect`` "refused"),
writes ``write_bytes`` to ``out/echo.bin`` (output ``echo``), sends
``progress_steps`` progress messages over ``sleep_s``, then ends with
``error`` ``fail`` or with ``result``, whose ``data`` echoes the params.
With ``ignore_cancel`` it neither stops nor answers on ``cancel``.
"""

from __future__ import annotations

import json
import os
import socket

from .protocol.models import WorkerEchoParams
from .runtime import Output, RunContext, TaskError, TaskResult

ECHO_PATH = "out/echo.bin"


def echo(ctx: RunContext) -> TaskResult:
    params: WorkerEchoParams = ctx.params  # type: ignore[assignment]
    if params.ignore_cancel:
        ctx.ignores_cancel = True

    print("noop.echo: a line on standard output, as a chatty library would print")
    os.write(1, b"noop.echo: a line written to descriptor 1\n")

    held = bytearray(params.allocate_mb * 1024 * 1024) if params.allocate_mb else None
    if held is not None:
        held[:: 4096] = b"\x01" * len(held[:: 4096])  # touch every page

    if params.connect:
        host, _, port = params.connect.rpartition(":")
        try:
            with socket.create_connection((host.strip("[]"), int(port)), timeout=5):
                pass
        except (OSError, ValueError, PermissionError):
            raise TaskError(
                "internal", "The network is blocked for workers.", retryable=False, detail={"connect": "refused"}
            ) from None

    outputs = []
    if params.write_bytes is not None:
        with open(ctx.run_dir / ECHO_PATH, "wb") as f:
            remaining = params.write_bytes
            block = b"\0" * (1 << 20)
            while remaining:
                f.write(block[: min(remaining, len(block))])
                remaining -= min(remaining, len(block))
        outputs.append(Output("echo", ECHO_PATH, "application/octet-stream"))

    steps = params.progress_steps or 0
    sleep_s = params.sleep_s or 0.0
    pause = sleep_s / steps if steps else sleep_s
    for i in range(1, steps + 1):
        ctx.check_cancelled()
        ctx.progress("echo", 1, 1, i / steps, f"Step {i} of {steps}")
        if pause:
            ctx.wait(pause)
    if not steps and sleep_s:
        ctx.wait(sleep_s)
    ctx.check_cancelled()

    if params.fail is not None:
        raise TaskError(params.fail, f"noop.echo failed with {params.fail.value} on request.")
    del held
    data = json.loads(params.model_dump_json(exclude_none=True))
    return TaskResult(data=data, outputs=outputs)
