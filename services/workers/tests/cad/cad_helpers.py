"""Shared helpers for the CAD worker's tests (P1-08), imported as `cad_helpers`."""

from __future__ import annotations

import copy
import json
import re
import shutil
import sys
from pathlib import Path
from typing import Any

import pytest

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))  # worker_process

from worker_process import Worker, make_run_folder, run_message  # noqa: E402

ROOT = Path(__file__).resolve().parents[4]
SPEC = (ROOT / "docs/specs/design-document.md").read_text("utf-8")

TARGET = {
    "printer_id": "prn_01JEZ3Q6V8C0000000000000P1",
    "build_volume_mm": {"x": 220, "y": 220, "z": 250},
    "nozzle_diameter_mm": 0.4,
    "hole_clearance_mm": 0.2,
    "chosen": "intake",
}


def spec_example(heading: str) -> dict[str, Any]:
    start = SPEC.index(heading)
    match = re.search(r"```json\n(.*?)```", SPEC[start:], re.S)
    assert match is not None
    return json.loads(match.group(1))


def l_bracket() -> dict[str, Any]:
    return spec_example("### L-bracket")


def knob() -> dict[str, Any]:
    return spec_example("### Knob")


def doc(*features: dict[str, Any], **extra: Any) -> dict[str, Any]:
    """A minimal document around some features."""
    return {"schema_version": 1, "units": "mm", "name": "Test part", "features": list(features), **extra}


def box(fid: str = "base", size=(20, 20, 20), at=(0, 0, 0), **extra: Any) -> dict[str, Any]:
    return {"id": fid, "type": "box", "size": list(size), "at": list(at), **extra}


def target(x: float = 220, y: float = 220, z: float = 250, clearance: float = 0.2):
    from refab_workers.protocol import models

    t = copy.deepcopy(TARGET)
    t["build_volume_mm"] = {"x": x, "y": y, "z": z}
    t["hole_clearance_mm"] = clearance
    return models.WorkerTarget.model_validate(t)


def build(document: dict[str, Any], references: dict[str, Path] | None = None):
    """Checks and builds in this process; returns the kernel's ``Built``."""
    from refab_workers.cad.check import check
    from refab_workers.cad.kernel import Builder

    return Builder(check(json.dumps(document)), references or {}).build()


def refusal(document: dict[str, Any] | str | bytes) -> list[Any]:
    """The errors stages 1 to 3 refuse a document with (fails if it is accepted)."""
    from refab_workers.cad.check import check
    from refab_workers.protocol.design import DesignDocumentInvalid

    data = document if isinstance(document, (str, bytes)) else json.dumps(document)
    with pytest.raises(DesignDocumentInvalid) as e:
        check(data)
    return e.value.errors


def kernel_refusal(document: dict[str, Any], references: dict[str, Path] | None = None):
    """The error the kernel stage refuses a document with."""
    from refab_workers.cad.errors import KernelError

    with pytest.raises(KernelError) as e:
        build(document, references)
    return e.value.error


def run_build(tmp_path: Path, document: dict[str, Any] | bytes, params: dict[str, Any] | None = None,
              references: dict[str, Path] | None = None, task: str = "cad.build",
              inputs: dict[str, Path] | None = None, timeout: float = 300) -> tuple[Path, list[Any], Any]:
    """Runs a CAD task in the real worker process, as the server would."""
    run = make_run_folder(tmp_path)
    names: dict[str, Any] = {}
    if task == "cad.build":
        data = document if isinstance(document, bytes) else json.dumps(document).encode()
        (run / "in" / "document.json").write_bytes(data)
        refs = {}
        if references:
            (run / "in" / "refs").mkdir()
            for rid, source in references.items():
                shutil.copyfile(source, run / "in" / "refs" / f"{rid}{source.suffix}")
                refs[rid] = f"in/refs/{rid}{source.suffix}"
        names = {"document": "in/document.json", "references": refs}
        params = {"exports": ["step", "stl", "3mf", "glb"], "renders": ["iso"], "render_px": 512,
                  "target": None, **(params or {})}
    for name, source in (inputs or {}).items():
        shutil.copyfile(source, run / "in" / f"{name}{source.suffix}")
        names[name] = f"in/{name}{source.suffix}"
    worker = Worker(run)
    try:
        hello = worker.read(timeout)
        assert task in [t.value for t in hello.tasks]
        worker.send(run_message(task, params, inputs=names,
                                limits={"time_s": 600, "memory_mb": 4096, "output_mb": 512, "disk_mb": 2048}))
        progress, last = worker.read_until_last(timeout)
        assert worker.read(timeout) is None
        assert worker.wait(timeout) == 0
    finally:
        worker.kill()
    if last.type == "error":
        print(worker.stderr.decode(errors="replace"), file=sys.stderr)
    return run, progress, last
