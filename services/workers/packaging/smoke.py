#!/usr/bin/env python3
"""Smoke run of the no-op worker on a Python runtime (P1-05).

    python smoke.py --python target/workers/python/python.exe
    python smoke.py                      # this interpreter (development)

Starts the worker as the server does (``-I -B -X utf8 -m refab_workers`` in a
fresh run folder, with an environment built from nothing), and checks:
``hello`` lists ``noop.echo``; a ``noop.echo`` run with progress and an
output ends with a ``result`` whose output hash is right; a second run that
tries the network ends with ``internal`` / ``detail.connect: refused``; and
every line on standard output is one protocol message. Standard library
only, so it checks the packaged runtime without importing it.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

RUN_ID = "wrk_01JEZ3Q6V8C0000000000000W1"


class SmokeError(Exception):
    pass


def run_message(params: dict) -> dict:
    return {
        "type": "run", "v": 1, "run_id": RUN_ID, "attempt": 1, "task": "noop.echo", "tier": "cpu",
        "gpu": None, "engine": None,
        "limits": {"time_s": 60, "memory_mb": 512, "output_mb": 16, "disk_mb": 16},
        "deadline": "2026-12-03T10:05:00Z", "inputs": {}, "params": params,
    }


def environment(python: Path, run: Path) -> dict[str, str]:
    """As the server builds it: from nothing (worker-protocol.md)."""
    path = [str(python.parent)]
    env = {"TEMP": str(run / "tmp"), "TMP": str(run / "tmp"), "PYTHONUTF8": "1", "REFAB_WORKER_RUN": RUN_ID}
    if "SystemRoot" in os.environ:
        env["SystemRoot"] = os.environ["SystemRoot"]
        path.append(os.path.join(os.environ["SystemRoot"], "System32"))
    env["PATH"] = os.pathsep.join(path)
    return env


def one_run(python: Path, base: Path, params: dict) -> tuple[list[dict], Path]:
    run = base / f"{RUN_ID}.{len(list(base.iterdir())) + 1}"
    for sub in ("in", "out", "tmp"):
        (run / sub).mkdir(parents=True)
    log = base / f"{run.name}.log"
    with open(log, "wb") as err:
        proc = subprocess.Popen(
            [str(python), "-I", "-B", "-X", "utf8", "-m", "refab_workers"],
            cwd=run, env=environment(python, run), stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=err,
        )
        assert proc.stdin is not None and proc.stdout is not None
        proc.stdin.write(json.dumps(run_message(params)).encode() + b"\n")
        proc.stdin.flush()  # standard input stays open: closing it would cancel the run
        messages = []
        for line in proc.stdout:
            try:
                message = json.loads(line)
            except ValueError:
                proc.kill()
                raise SmokeError(f"standard output holds a line that is not a protocol message: {line[:80]!r}") from None
            if not isinstance(message, dict) or "type" not in message:
                proc.kill()
                raise SmokeError(f"standard output holds a line without a type: {line[:80]!r}")
            messages.append(message)
            if message["type"] in ("result", "error"):
                break
        proc.stdin.close()
        rest = proc.stdout.read()
        code = proc.wait(timeout=30)
    stderr = log.read_bytes()
    sys.stderr.write(stderr.decode("utf-8", "replace"))
    if rest.strip():
        raise SmokeError(f"the worker wrote after its last message: {rest[:80]!r}")
    if code != 0:
        raise SmokeError(f"the worker exited with {code}")
    if b"as a chatty library would print" not in stderr:
        raise SmokeError("noop.echo's print did not reach standard error")
    return messages, run


def smoke(python: Path) -> None:
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        messages, run = one_run(python, base, {"progress_steps": 2, "sleep_s": 0.6, "write_bytes": 4096})
        hello, *progress, last = messages
        if hello.get("type") != "hello" or hello.get("v") != 1 or "noop.echo" not in hello.get("tasks", []):
            raise SmokeError(f"bad hello: {hello}")
        if not progress or any(m.get("type") != "progress" for m in progress):
            raise SmokeError(f"expected progress messages, got {progress}")
        if last.get("type") != "result" or last.get("data") != {"progress_steps": 2, "sleep_s": 0.6, "write_bytes": 4096}:
            raise SmokeError(f"bad result: {last}")
        [output] = last["outputs"]
        content = (run / output["path"]).read_bytes()
        if output["sha256"] != hashlib.sha256(content).hexdigest() or output["bytes"] != 4096:
            raise SmokeError(f"bad output: {output}")
        print(f"smoke: hello from refab_workers {hello['worker_version']}, tasks {', '.join(hello['tasks'])}")
        print(f"smoke: noop.echo result OK ({len(progress)} progress, 1 output, hash checked)")

        messages, _ = one_run(python, base, {"connect": "127.0.0.1:9"})
        last = messages[-1]
        if (last.get("type"), last.get("code"), last.get("detail")) != ("error", "internal", {"connect": "refused"}):
            raise SmokeError(f"the network was not refused: {last}")
        print("smoke: the network is refused")


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--python", default=sys.executable, help="the runtime's python.exe (default: this one)")
    args = ap.parse_args(argv)
    python = Path(args.python).absolute()  # not resolved: a venv's python is a link
    if not python.is_file():
        print(f"smoke: {python} does not exist", file=sys.stderr)
        return 1
    try:
        smoke(python)
    except (SmokeError, subprocess.TimeoutExpired, KeyError, ValueError) as e:
        print(f"smoke: FAILED: {e}", file=sys.stderr)
        return 1
    print(f"smoke: OK ({python})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
