"""Shared helpers for the mesh worker's tests (P1-07)."""

from __future__ import annotations

import shutil
import sys
from pathlib import Path
from typing import Any

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))  # worker_process

from worker_process import Worker, make_run_folder, run_message  # noqa: E402

FIXTURES = Path(__file__).resolve().parent.parent / "fixtures" / "mesh"


@pytest.fixture
def fixtures() -> Path:
    return FIXTURES


def run_task(tmp_path: Path, task: str, params: dict[str, Any], inputs: dict[str, Path],
             timeout: float = 120) -> tuple[Path, list[Any], Any]:
    """Runs ``task`` in the real worker process with ``inputs`` copied into ``in/``."""
    run = make_run_folder(tmp_path)
    names = {}
    for name, source in inputs.items():
        target = run / "in" / f"{name}{source.suffix}"
        shutil.copyfile(source, target)
        names[name] = f"in/{target.name}"
    worker = Worker(run)
    try:
        hello = worker.read(timeout)
        assert task in [t.value for t in hello.tasks]
        worker.send(run_message(task, params, inputs=names))
        progress, last = worker.read_until_last(timeout)
        assert worker.read(timeout) is None
        assert worker.wait(timeout) == 0
    finally:
        worker.kill()
    if last.type == "error":
        print(worker.stderr.decode(errors="replace"), file=sys.stderr)
    return run, progress, last
