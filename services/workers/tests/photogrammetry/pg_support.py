"""Helpers for the photogrammetry worker's tests (P1-06).

``fake_pack`` builds a fake engine pack: ``engine.json`` as the server reads
it, ``bin/`` with one small script per AliceVision program (each runs
``fixtures/photogrammetry/fake_alicevision.py`` under this Python), and the
camera sensor database. ``reconstruct`` runs the real worker process on it,
as the server would, and returns its messages and the programs' recorded
calls.
"""

from __future__ import annotations

import json
import struct
import sys
from dataclasses import dataclass
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))  # worker_process

from worker_process import Worker, make_run_folder, run_message  # noqa: E402

FIXTURES = Path(__file__).resolve().parent.parent / "fixtures" / "photogrammetry"

ALL_PROGRAMS = [
    "aliceVision_cameraInit", "aliceVision_featureExtraction", "aliceVision_imageMatching",
    "aliceVision_featureMatching", "aliceVision_incrementalSfM", "aliceVision_sfmTransform",
    "aliceVision_prepareDenseScene", "aliceVision_depthMapEstimation", "aliceVision_depthMapFiltering",
    "aliceVision_meshing", "aliceVision_meshFiltering",
]

GPU = {"vendor": "nvidia", "name": "Fake RTX", "pci_bus_id": "0000:01:00.0", "vram_mb": 8192,
       "cuda_compute_capability": "8.6", "driver_cuda_version": "12.4"}


def jpeg_bytes(width: int = 4000, height: int = 3000) -> bytes:
    """The smallest file ``jpeg_size`` reads: SOI, an APP0, a baseline SOF0, EOI."""
    app0 = b"\xff\xe0" + struct.pack(">H", 16) + b"JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00"
    sof0 = b"\xff\xc0" + struct.pack(">HBHHB", 11, 8, height, width, 1) + b"\x01\x11\x00"
    return b"\xff\xd8" + app0 + sof0 + b"\xff\xd9"


def make_pack(root: Path, *, build: str = "refab", full_tiers: tuple[str, ...] = ("cuda",),
              programs: list[str] | None = None, fake: dict[str, Any] | None = None) -> Path:
    (root / "bin").mkdir(parents=True)
    (root / "share" / "aliceVision").mkdir(parents=True)
    (root / "share" / "aliceVision" / "cameraSensors.db").write_text("Fake;Phone;6.17;fake\n")
    manifest = {"name": "alicevision", "version": "3.3.7", "build": build, "build_id": "test",
                "programs_dir": "bin",
                "pipelines": {"full": {"tiers": list(full_tiers)}, "draft": {"tiers": ["cpu"]}},
                "cuda": {"min_compute_capability": "5.0", "min_driver_cuda": "11.0"},
                "licences_dir": "licences"}
    (root / "engine.json").write_text(json.dumps(manifest))
    for name in ALL_PROGRAMS if programs is None else programs:
        script = root / "bin" / name
        script.write_text(
            f"#!{sys.executable}\n"
            "import sys\n"
            f"sys.path.insert(0, {str(FIXTURES)!r})\n"
            "import fake_alicevision\n"
            f"fake_alicevision.main({str(root)!r}, {name!r}, sys.argv[1:])\n"
        )
        script.chmod(0o755)
    if fake:
        (root / "fake.json").write_text(json.dumps(fake))
    return root


@dataclass
class Outcome:
    run: Path
    pack: Path
    progress: list[Any]
    last: Any
    stderr: str
    calls: list[dict[str, Any]]
    """The programs this run called, with their arguments (the pack's log holds every run's)."""

    @property
    def programs(self) -> list[str]:
        """The programs run, in order, with repeats (blocks) folded."""
        out: list[str] = []
        for call in self.calls:
            if not out or out[-1] != call["program"]:
                out.append(call["program"])
        return out

    def args_of(self, program: str) -> list[list[str]]:
        return [c["args"] for c in self.calls if c["program"] == program]

    def json(self, name: str) -> Any:
        return json.loads((self.run / "out" / name).read_text())


def _calls(pack: Path) -> list[dict[str, Any]]:
    path = pack / "calls.jsonl"
    return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []


def reconstruct(base: Path, pack: Path | None, *, tier: str = "cuda", pipeline: str = "full",
                photos: int = 24, scale_bar_mm: float = 100.0, max_image_px: int = 3200,
                photo_size: tuple[int, int] = (4000, 3000), engine: dict[str, Any] | None = None,
                timeout: float = 120) -> Outcome:
    """One attempt of ``photogrammetry.reconstruct`` in the real worker process."""
    base.mkdir(parents=True, exist_ok=True)
    run = make_run_folder(base)
    (run / "in" / "photos").mkdir()
    names = []
    for i in range(1, photos + 1):
        (run / "in" / "photos" / f"{i:04d}.jpg").write_bytes(jpeg_bytes(*photo_size))
        names.append(f"in/photos/{i:04d}.jpg")
    if engine is None and pack is not None:
        engine = {"name": "alicevision", "version": "3.3.7", "root": str(pack), "programs_dir": "bin"}
    message = run_message(
        "photogrammetry.reconstruct",
        {"pipeline": pipeline, "max_image_px": max_image_px, "scale_card": "v1", "scale_bar_mm": scale_bar_mm},
        inputs={"photos": names}, tier=tier, gpu=GPU if tier != "cpu" else None, engine=engine,
    )
    before = len(_calls(pack)) if pack is not None else 0
    worker = Worker(run)
    try:
        hello = worker.read(timeout)
        assert "photogrammetry.reconstruct" in [t.value for t in hello.tasks]
        worker.send(message)
        progress, last = worker.read_until_last(timeout)
        assert worker.read(timeout) is None
        assert worker.wait(timeout) == 0
    finally:
        worker.kill()
    stderr = worker.stderr.decode(errors="replace")
    if last.type == "error":
        print(stderr, file=sys.stderr)
    return Outcome(run=run, pack=pack or base, progress=progress, last=last, stderr=stderr,
                   calls=_calls(pack)[before:] if pack is not None else [])
