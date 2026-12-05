"""Finding and checking the engine pack (``worker-protocol.md``, "The engine
pack and compute tier inputs"; ADR-0032, ADR-0034).

The server reads the pack's manifest, ``engine.json``, and names the pack in
the ``run`` message (``engine``: ``root`` and ``programs_dir``). The worker
checks it again before it starts anything: no ``engine``, an unreadable
manifest, a ``build`` other than ``refab``, a program the pipeline runs or
the camera sensor database missing all mean no engine pack
(``engine_missing``), with one message the Assistant can pass on as it is.
"""

from __future__ import annotations

import json
import os
from dataclasses import dataclass
from pathlib import Path

from ..protocol import models

MISSING_MESSAGE = (
    "The scan engine is not installed on this PC. Add it from the Refab tray (Add the scan engine), "
    "or design from measurements or a model file."
)
"""``photos-to-cad.md``, "No engine pack": what the person is told."""

SENSOR_DB = Path("share") / "aliceVision" / "cameraSensors.db"
"""The camera sensor database, relative to the pack (P1-15's ``pack.toml``)."""


class EngineMissing(Exception):
    """No usable engine pack; ``reason`` is for the log and ``detail``, never a path."""

    def __init__(self, reason: str) -> None:
        super().__init__(reason)
        self.reason = reason


@dataclass(frozen=True)
class EnginePack:
    name: str
    version: str
    root: Path
    programs: Path
    full_tiers: frozenset[models.WorkerTier]

    @property
    def sensor_db(self) -> Path:
        return self.root / SENSOR_DB

    def program(self, name: str) -> Path:
        """The absolute path of one of the pack's programs."""
        return self.programs / (f"{name}.exe" if os.name == "nt" else name)

    def runs_full_on(self, tier: models.WorkerTier) -> bool:
        return tier != models.WorkerTier.cpu and tier in self.full_tiers

    def check_programs(self, names: list[str]) -> None:
        missing = [n for n in names if not self.program(n).is_file()]
        if missing:
            raise EngineMissing(f"the engine pack lacks {', '.join(sorted(missing))}")
        if not self.sensor_db.is_file():
            raise EngineMissing("the engine pack lacks its camera sensor database")


def locate(engine: models.WorkerEngine | None, programs: Path | None) -> EnginePack:
    """The engine pack the ``run`` message names, checked; or ``EngineMissing``.
    ``programs`` is the programs folder the runtime already checked."""
    if engine is None or programs is None:
        raise EngineMissing("the run names no engine pack")
    root = Path(engine.root)
    try:
        manifest = json.loads((root / "engine.json").read_text(encoding="utf-8"))
    except (OSError, ValueError):
        raise EngineMissing("the engine pack's manifest is missing or unreadable") from None
    if not isinstance(manifest, dict) or manifest.get("build") != "refab":
        raise EngineMissing("the engine pack is not Refab's own build")
    if manifest.get("programs_dir") != engine.programs_dir:
        raise EngineMissing("the engine pack's manifest names another programs folder")
    if not programs.is_dir():
        raise EngineMissing("the engine pack's programs folder is missing")
    tiers = set()
    pipelines = manifest.get("pipelines")
    full = pipelines.get("full") if isinstance(pipelines, dict) else None
    for tier in full.get("tiers", []) if isinstance(full, dict) else []:
        try:
            tiers.add(models.WorkerTier(tier))
        except ValueError:
            continue
    return EnginePack(
        name=engine.name, version=engine.version, root=root, programs=programs, full_tiers=frozenset(tiers)
    )
