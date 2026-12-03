"""Runs the real worker as the server would: a process in a run folder.

``python -I -B -X utf8 -m refab_workers`` with the working folder set to the
run folder and an environment built from nothing (``worker-protocol.md``,
"The worker process"). Lines are read on a thread so a test can wait with a
timeout.
"""

from __future__ import annotations

import json
import os
import queue
import subprocess
import sys
import threading
from pathlib import Path
from typing import Any

from refab_workers.protocol.worker import decode_worker_line

RUN_ID = "wrk_01JEZ3Q6V8C0000000000000W1"


def run_message(task: str = "noop.echo", params: dict[str, Any] | None = None, **extra: Any) -> dict[str, Any]:
    return {
        "type": "run", "v": 1, "run_id": RUN_ID, "attempt": 1, "task": task, "tier": "cpu",
        "gpu": None, "engine": None,
        "limits": {"time_s": 60, "memory_mb": 1024, "output_mb": 64, "disk_mb": 64},
        "deadline": "2026-12-03T10:05:00Z", "inputs": {}, "params": params or {}, **extra,
    }


def make_run_folder(base: Path) -> Path:
    run = base / f"{RUN_ID}.1"
    (run / "in").mkdir(parents=True)
    (run / "out").mkdir()
    (run / "tmp").mkdir()
    return run


def worker_env(run: Path) -> dict[str, str]:
    env = {
        "PATH": os.path.dirname(sys.executable),
        "TEMP": str(run / "tmp"),
        "TMP": str(run / "tmp"),
        "PYTHONUTF8": "1",
        "REFAB_WORKER_RUN": RUN_ID,
    }
    if "SystemRoot" in os.environ:
        env["SystemRoot"] = os.environ["SystemRoot"]
    return env


class Worker:
    def __init__(self, run: Path, python: str | None = None) -> None:
        self.run = run
        self.proc = subprocess.Popen(
            [python or sys.executable, "-I", "-B", "-X", "utf8", "-m", "refab_workers"],
            cwd=run, env=worker_env(run),
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        )
        self.lines: queue.Queue[bytes] = queue.Queue()
        self.raw: list[bytes] = []
        self.stderr = b""
        threading.Thread(target=self._read_stdout, daemon=True).start()
        threading.Thread(target=self._read_stderr, daemon=True).start()

    def _read_stdout(self) -> None:
        assert self.proc.stdout is not None
        for line in self.proc.stdout:
            self.raw.append(line)
            self.lines.put(line)
        self.lines.put(b"")

    def _read_stderr(self) -> None:
        assert self.proc.stderr is not None
        self.stderr = self.proc.stderr.read()

    def send(self, message: dict[str, Any]) -> None:
        assert self.proc.stdin is not None
        self.proc.stdin.write(json.dumps(message).encode() + b"\n")
        self.proc.stdin.flush()

    def close_stdin(self) -> None:
        assert self.proc.stdin is not None
        self.proc.stdin.close()

    def read(self, timeout: float = 20) -> Any:
        """The next message, decoded; ``None`` at the end of output."""
        line = self.lines.get(timeout=timeout)
        return decode_worker_line(line).root if line else None

    def read_until_last(self, timeout: float = 20) -> tuple[list[Any], Any]:
        """Progress messages, then the last message (``result`` or ``error``)."""
        progress = []
        while True:
            message = self.read(timeout)
            assert message is not None, self.stderr.decode(errors="replace")
            if message.type == "progress":
                progress.append(message)
                continue
            return progress, message

    def wait(self, timeout: float = 20) -> int:
        code = self.proc.wait(timeout)
        return code

    def kill(self) -> None:
        if self.proc.poll() is None:
            self.proc.kill()
            self.proc.wait(10)
