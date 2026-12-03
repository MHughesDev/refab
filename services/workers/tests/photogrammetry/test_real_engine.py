"""The one optional slow test: a real reconstruction with the P1-15 engine pack.

Skipped unless both are set:

- ``REFAB_ENGINE_PACK``: the engine pack's folder (with ``engine.json``);
- ``REFAB_TEST_SCAN``: a folder of 20-200 JPEGs of an object on the printed
  scale card (``photos-to-cad.md``, "Taking the photos").

Optional: ``REFAB_TEST_TIER`` (``cuda`` or ``cpu``, default ``cpu``) and
``REFAB_TEST_SCALE_BAR_MM`` (default 100). The run's stage times are printed
(``pytest -s``) so they can be recorded in the spec (P1-06: the ``cpu`` times
are to measure). On Windows the worker host's job object is not used here.
"""

from __future__ import annotations

import json
import os
import shutil
import sys
from pathlib import Path

import pytest
from pg_support import Worker, make_run_folder, run_message

from refab_workers.mesh.scale import check_scale
from refab_workers.protocol import models

PACK = os.environ.get("REFAB_ENGINE_PACK")
SCAN = os.environ.get("REFAB_TEST_SCAN")


@pytest.mark.skipif(not (PACK and SCAN), reason="set REFAB_ENGINE_PACK and REFAB_TEST_SCAN to run a real scan")
def test_real_engine_pack_reconstructs_the_test_scan(tmp_path: Path) -> None:
    pack = Path(PACK or "").resolve()
    manifest = json.loads((pack / "engine.json").read_text(encoding="utf-8"))
    tier = os.environ.get("REFAB_TEST_TIER", "cpu")
    run = make_run_folder(tmp_path)
    (run / "in" / "photos").mkdir()
    names = []
    photos = sorted(p for p in Path(SCAN or "").iterdir() if p.suffix.lower() in (".jpg", ".jpeg"))
    for i, photo in enumerate(photos, 1):
        shutil.copyfile(photo, run / "in" / "photos" / f"{i:04d}.jpg")
        names.append(f"in/photos/{i:04d}.jpg")
    gpu = None
    if tier == "cuda":
        gpu = {"vendor": "nvidia", "name": "test GPU", "pci_bus_id": "0000:01:00.0", "vram_mb": 0}
    message = run_message(
        "photogrammetry.reconstruct",
        {"pipeline": "full" if tier == "cuda" else "draft", "max_image_px": 3200 if tier == "cuda" else 2000,
         "scale_card": "v1", "scale_bar_mm": float(os.environ.get("REFAB_TEST_SCALE_BAR_MM", "100"))},
        inputs={"photos": names}, tier=tier, gpu=gpu,
        engine={"name": manifest["name"], "version": manifest["version"], "root": str(pack),
                "programs_dir": manifest["programs_dir"]},
        limits={"time_s": 4 * 3600, "memory_mb": 16384, "output_mb": 2048, "disk_mb": 30720},
    )
    worker = Worker(run)
    try:
        worker.read(60)
        worker.send(message)
        _, last = worker.read_until_last(4 * 3600)
    finally:
        worker.kill()
    print(worker.stderr.decode(errors="replace"), file=sys.stderr)
    assert last.type == "result", last
    print(json.dumps(last.data, indent=2))
    markers = models.WorkerMarkers.model_validate_json((run / "out" / "markers.json").read_text())
    report = check_scale(markers)
    print(f"scale check: {report}")
    assert report.markers_used >= 4
