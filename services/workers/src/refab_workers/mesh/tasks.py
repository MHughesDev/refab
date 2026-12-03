"""The mesh worker's task functions (``worker-protocol.md``, "Tasks").

Stages of ``mesh.clean_scale``: ``read``, ``scale``, ``ground``, ``repair``,
``simplify``, ``export``, ``render``. Of ``mesh.prepare``: ``read``,
``repair``, ``simplify``, ``export``, ``render``. Of ``mesh.measure``:
``read``, ``measure``.
"""

from __future__ import annotations

import logging
from pathlib import Path

from pydantic import ValidationError

from ..protocol import models
from ..runtime import Output, RunContext, TaskError, TaskResult
from . import measuring, meshio, render, repair
from .meshio import Mesh, MeshReadError
from .scale import ScaleError, check_scale

log = logging.getLogger("refab_workers.mesh")

E = models.WorkerErrorCode

PREVIEW_FACES = 100_000
"""The GLB preview's most triangles (``photos-to-cad.md``, "Ground, repair and outputs")."""

RENDER_FACES = 60_000
"""Renders are drawn from a mesh of at most this many triangles."""

DEFAULT_CLEAN_FACES = 500_000
DEFAULT_CAD_FACES = 20_000
MIN_FACES = 4

UNITS_SMALL_MM = 2.0
UNITS_LARGE_MM = 1000.0

CLEAN_STAGES = ("read", "scale", "ground", "repair", "simplify", "export", "render")
PREPARE_STAGES = ("read", "repair", "simplify", "export", "render")


class _Stages:
    def __init__(self, ctx: RunContext, names: tuple[str, ...]) -> None:
        self.ctx = ctx
        self.names = names

    def start(self, name: str, message: str) -> None:
        self.ctx.check_cancelled()
        i = self.names.index(name)
        self.ctx.progress(name, i + 1, len(self.names), i / len(self.names), message)


def _read(path: Path, what: str) -> Mesh:
    try:
        mesh = meshio.read(path)
    except MeshReadError as e:
        log.info("%s: %s", what, e)
        raise TaskError(E.input_invalid, f"The {what} is not a mesh this worker can read.") from None
    if len(mesh.faces) == 0:
        raise TaskError(E.mesh_empty, f"The {what} has no surface.")
    return mesh


def _size(mesh: Mesh) -> models.WorkerSize:
    lo, hi = mesh.vertices.min(axis=0), mesh.vertices.max(axis=0)
    x, y, z = (round(float(s), 4) for s in hi - lo)
    return models.WorkerSize(x=x, y=y, z=z)


def _outputs(ctx: RunContext, stages: _Stages, full: Mesh, cad: Mesh, preview: Mesh, for_render: Mesh) -> list[Output]:
    params = ctx.params
    stages.start("export", "Writing the meshes")
    out = ctx.out_dir
    meshio.write_stl(full, out / "clean.stl")
    meshio.write_stl(cad, out / "cad_mesh.stl")
    meshio.write_glb(preview, out / "preview.glb")
    outputs = [
        Output("clean", "out/clean.stl", "model/stl"),
        Output("cad_mesh", "out/cad_mesh.stl", "model/stl"),
        Output("preview", "out/preview.glb", "model/gltf-binary"),
    ]
    stages.start("render", "Drawing the views")
    for view in dict.fromkeys(params.renders):
        image, _ = render.render(for_render, view, params.render_px, ctx.check_cancelled)
        name = f"render_{view.value}"
        render.write_png(image, out / f"{name}.png")
        outputs.append(Output(name, f"out/{name}.png", "image/png"))
    return outputs


def _check_faces(*counts: int) -> None:
    if any(c < MIN_FACES for c in counts):
        raise TaskError(E.bad_request, "A face limit is too small.")


def _repair_error(e: repair.RepairError) -> TaskError:
    return TaskError(E(e.code), e.message)


# ------------------------------------------------------------ mesh.clean_scale


def clean_scale(ctx: RunContext) -> TaskResult:
    params: models.WorkerCleanScaleParams = ctx.params  # type: ignore[assignment]
    _check_faces(params.target_faces, params.cad_faces)
    stages = _Stages(ctx, CLEAN_STAGES)

    stages.start("read", "Reading the scan")
    try:
        markers = models.WorkerMarkers.model_validate_json(Path(ctx.input("markers")).read_bytes())  # type: ignore[arg-type]
    except (ValidationError, ValueError):
        raise TaskError(E.input_invalid, "The markers file is not valid.") from None
    if markers.card != params.scale_card:
        raise TaskError(E.input_invalid, "The markers are from another scale card.")
    mesh = _read(Path(ctx.input("mesh")), "scan")  # type: ignore[arg-type]

    stages.start("scale", "Checking the scale")
    try:
        report = check_scale(markers)
    except ScaleError as e:
        raise TaskError(e.code, e.message, detail=e.detail) from None
    log.info("scale: %s", report)

    stages.start("ground", "Removing the card and the table")
    ys = [m.card[1] for m in markers.markers]
    mesh, turned = repair.turn_over_if_upside_down(repair.tidy(mesh), (min(ys) + max(ys)) / 2)
    if turned:
        log.info("the scan was upside down: turned over")
    try:
        mesh, removed = repair.remove_ground(mesh)
        stages.start("repair", "Closing the mesh")
        solid, repairs = repair.repair(mesh, bottom=True)
        stages.start("simplify", "Simplifying")
        clean = repair.simplify(solid, params.target_faces, ctx.check_cancelled)
        cad = repair.simplify(clean, params.cad_faces, ctx.check_cancelled)
        preview = repair.simplify(clean, PREVIEW_FACES, ctx.check_cancelled)
        drawn = repair.simplify(preview, RENDER_FACES, ctx.check_cancelled)
    except repair.RepairError as e:
        raise _repair_error(e) from None

    full = repair.from_manifold(clean)
    outputs = _outputs(ctx, stages, full, repair.from_manifold(cad), repair.from_manifold(preview),
                       repair.from_manifold(drawn))
    warnings = []
    if report.confidence == models.WorkerConfidence.low:
        warnings.append(models.WorkerWarning(
            code=models.WorkerWarningCode("low_scale_confidence"),
            message="The scale is less certain than usual: please measure one dimension to check it.",
        ))
    data = models.WorkerCleanScaleData(
        scale=report.check(),
        bounding_box_mm=_size(full),
        volume_mm3=round(float(clean.volume()), 4),
        faces=int(clean.num_tri()),
        watertight=repair.is_watertight(full),
        repaired=models.WorkerRepairs(holes_filled=repairs.holes_filled, components_removed=removed),
    )
    return TaskResult(data=data, outputs=outputs, warnings=warnings)


# ------------------------------------------------------------ mesh.prepare


def prepare(ctx: RunContext) -> TaskResult:
    params: models.WorkerRenderParams = ctx.params  # type: ignore[assignment]
    stages = _Stages(ctx, PREPARE_STAGES)

    stages.start("read", "Reading the model")
    mesh = _read(Path(ctx.input("model")), "model")  # type: ignore[arg-type]

    stages.start("repair", "Repairing the model")
    warnings = []
    try:
        solid, _ = repair.repair(mesh, bottom=False)
    except repair.RepairError as e:
        if e.code == "mesh_empty":
            raise _repair_error(e) from None
        solid = None
        log.info("the model could not be made watertight: kept as it is")
        warnings.append(models.WorkerWarning(
            code=models.WorkerWarningCode("not_watertight"),
            message="The model has gaps that could not be closed; its volume is approximate.",
        ))

    stages.start("simplify", "Simplifying")
    try:
        if solid is not None:
            clean = repair.simplify(solid, DEFAULT_CLEAN_FACES, ctx.check_cancelled)
            full = repair.from_manifold(clean)
            cad = repair.from_manifold(repair.simplify(clean, DEFAULT_CAD_FACES, ctx.check_cancelled))
            preview_m = repair.simplify(clean, PREVIEW_FACES, ctx.check_cancelled)
            preview = repair.from_manifold(preview_m)
            drawn = repair.from_manifold(repair.simplify(preview_m, RENDER_FACES, ctx.check_cancelled))
            volume = float(clean.volume())
        else:
            tidy = repair.tidy(mesh)
            full = repair.cluster(tidy, DEFAULT_CLEAN_FACES, ctx.check_cancelled)
            cad = repair.cluster(full, DEFAULT_CAD_FACES, ctx.check_cancelled)
            preview = repair.cluster(full, PREVIEW_FACES, ctx.check_cancelled)
            drawn = repair.cluster(preview, RENDER_FACES, ctx.check_cancelled)
            volume = abs(repair.signed_volume(full))
    except repair.RepairError as e:
        raise _repair_error(e) from None

    outputs = _outputs(ctx, stages, full, cad, preview, drawn)
    size = _size(full)
    extents = (size.x, size.y, size.z)
    data = models.WorkerInspectData(
        bounding_box_mm=size,
        volume_mm3=round(volume, 4),
        faces=len(full.faces),
        watertight=repair.is_watertight(full),
        units_suspect=all(s < UNITS_SMALL_MM for s in extents) or all(s > UNITS_LARGE_MM for s in extents),
    )
    return TaskResult(data=data, outputs=outputs, warnings=warnings)


# ------------------------------------------------------------ mesh.measure


def measure(ctx: RunContext) -> TaskResult:
    params: models.WorkerMeasureParams = ctx.params  # type: ignore[assignment]
    ctx.progress("read", 1, 2, 0.0, "Reading the mesh")
    mesh = _read(Path(ctx.input("mesh")), "mesh")  # type: ignore[arg-type]
    ctx.check_cancelled()
    ctx.progress("measure", 2, 2, 0.5, "Measuring")
    results = measuring.measure(mesh, params.measurements)
    data = models.WorkerMeasureData.model_validate({"results": results})
    return TaskResult(data=data)

