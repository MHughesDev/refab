"""The command for each task: which module runs it, with which params and data.

``docs/specs/worker-protocol.md``, "Tasks". Each task names the module and
function that runs it, the model its ``params`` must match and the model its
``data`` must match (``None``: any object). A worker build lists in ``hello``
only the tasks whose module it holds; the module is found without being
imported (``hello`` goes out before any engine or kernel is loaded) and is
imported only once ``run`` asks for its task.

The modules of the photogrammetry, mesh and CAD workers are P1-06's, P1-07's
and P1-08's. A task's function takes a ``RunContext`` and returns a
``TaskResult`` or raises ``TaskError`` (``refab_workers.runtime``).
"""

from __future__ import annotations

import importlib
import importlib.util
from collections.abc import Callable
from dataclasses import dataclass
from typing import Any

from pydantic import BaseModel

from .protocol import models


@dataclass(frozen=True)
class Command:
    module: str
    function: str
    params: type[BaseModel]
    data: type[BaseModel] | None

    def available(self) -> bool:
        """Whether this build holds the module (found, not imported)."""
        try:
            return importlib.util.find_spec(self.module) is not None
        except ModuleNotFoundError:
            return False

    def load(self) -> Callable[[Any], Any]:
        return getattr(importlib.import_module(self.module), self.function)


T = models.WorkerTask

COMMANDS: dict[models.WorkerTask, Command] = {
    T.noop_echo: Command("refab_workers.noop", "echo", models.WorkerEchoParams, None),
    T.photogrammetry_reconstruct: Command(
        "refab_workers.photogrammetry", "reconstruct", models.WorkerReconstructParams, models.WorkerReconstructData
    ),
    T.mesh_clean_scale: Command(
        "refab_workers.mesh", "clean_scale", models.WorkerCleanScaleParams, models.WorkerCleanScaleData
    ),
    T.mesh_prepare: Command("refab_workers.mesh", "prepare", models.WorkerRenderParams, models.WorkerInspectData),
    T.mesh_measure: Command("refab_workers.mesh", "measure", models.WorkerMeasureParams, models.WorkerMeasureData),
    T.cad_inspect: Command("refab_workers.cad", "inspect", models.WorkerRenderParams, models.WorkerInspectData),
    T.cad_build: Command("refab_workers.cad", "build", models.WorkerBuildParams, models.WorkerBuildData),
}


def available_tasks() -> list[models.WorkerTask]:
    """The tasks this build can run, in the spec's order."""
    return [task for task, command in COMMANDS.items() if command.available()]


# Whether an error code is worth another attempt, as "Errors" gives it.
RETRYABLE = frozenset({models.WorkerErrorCode.engine_failed, models.WorkerErrorCode.internal})
RETRY_ON_CPU = frozenset({models.WorkerErrorCode.gpu_failed})
